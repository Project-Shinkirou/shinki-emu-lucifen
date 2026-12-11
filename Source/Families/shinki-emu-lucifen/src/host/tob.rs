use super::{Host, packed_rgb};
use crate::effects::{
    BackgroundTransformPath, HazeTiming, NoiseSettings, ParticleKind, ParticleSettings,
    QuakeSettings, ZoomSettings,
};
use crate::graphics::{SceneEffect, TransitionQuake, TransitionTransform};
use shinki_emu_lucifen_formats::{TobOperand, TobProgram, TobQualifier, TobRecord, TobRecordKind};
use std::{collections::BTreeSet, io};

mod actors;
mod backdrop;
mod checkpoint;
mod choice;
mod message;
pub(super) use actors::Actor;
pub(super) use backdrop::Backdrop;
pub(super) use checkpoint::{TobHistory, TobRestore};
pub(super) use message::MessageWindow;

const FIRST_SCENARIO_EFFECT_CHANNEL: i32 = 7;

pub(super) enum Progress {
    Continue,
    Wait,
    End,
}

enum WaitFor {
    Transition(i32),
    SkippableTransition(i32),
    Motion(i32),
    ActorMotions([Option<i32>; 5]),
    Time { start: u32, duration: u32 },
    MusicFade,
    SoundEffect(i32),
    MessageFade { start: u32, duration: u32 },
}

pub(super) struct TobExecution {
    name: String,
    stream: Box<[u8]>,
    boundaries: BTreeSet<usize>,
    offset: usize,
    prepared_scene: Option<actors::PreparedScene>,
    backdrop_scopes: Vec<backdrop::Scope>,
    wait: Option<WaitFor>,
    line: message::Draft,
    line_stage: Option<message::LineStage>,
    choice: Option<choice::Draft>,
    caller: Option<Box<Self>>,
}

impl TobExecution {
    pub(super) fn new(name: String, stream: &[u8], mut boundaries: BTreeSet<usize>) -> Self {
        boundaries.insert(stream.len() - 1);
        Self {
            name,
            stream: stream.into(),
            boundaries,
            offset: 0,
            prepared_scene: None,
            backdrop_scopes: Vec::new(),
            wait: None,
            line: message::Draft::default(),
            line_stage: None,
            choice: None,
            caller: None,
        }
    }

    pub(super) fn advance(&mut self, host: &mut Host) -> io::Result<Progress> {
        if let Some(replay) = &mut host.tob_restore {
            replay.advance_step()?;
        }
        if self.poll_line(host)? {
            return Ok(Progress::Wait);
        }
        if let Some(wait) = &self.wait {
            let replaying = host.tob_restore.is_some();
            let skip = replaying || host.skip_key(false);
            let active = match *wait {
                WaitFor::Transition(target) => {
                    if replaying {
                        host.graphics.finish_transition(target);
                    }
                    host.graphics.transition_active(target)
                }
                WaitFor::SkippableTransition(target) => {
                    if skip {
                        host.graphics.finish_transition(target);
                    }
                    host.graphics.transition_active(target)
                }
                WaitFor::Motion(handle) => {
                    if skip {
                        host.effects.stop(handle, &mut host.graphics);
                    }
                    host.effects.playing(handle)
                }
                WaitFor::ActorMotions(handles) => {
                    if skip {
                        for handle in handles.into_iter().flatten() {
                            host.effects.stop(handle, &mut host.graphics);
                        }
                    }
                    handles
                        .into_iter()
                        .flatten()
                        .any(|handle| host.effects.playing(handle))
                }
                WaitFor::Time { start, duration } => {
                    !skip && host.timers.now().wrapping_sub(start) < duration
                }
                WaitFor::MusicFade => {
                    let mut channels = host.channels.lock().unwrap();
                    if skip {
                        channels.stop_music();
                        false
                    } else {
                        channels.music_status(true) != 0
                    }
                }
                WaitFor::SoundEffect(channel) => {
                    let mut channels = host.channels.lock().unwrap();
                    if skip {
                        channels.stop(channel);
                        false
                    } else {
                        channels.playing(channel)
                    }
                }
                WaitFor::MessageFade { start, duration } => {
                    let elapsed = host.timers.now().wrapping_sub(start);
                    if elapsed >= duration || skip {
                        host.hide_tob_message();
                        host.set_tob_message_opacity(255);
                        false
                    } else {
                        let fade = u64::from(elapsed) * 255 / u64::from(duration);
                        host.set_tob_message_opacity(255 - fade as u8);
                        true
                    }
                }
            };
            if active {
                return Ok(Progress::Wait);
            }
            self.wait = None;
        }
        let position = self.offset;
        let Some((record, next)) = TobRecord::read(&self.stream, position)? else {
            return self.finish_scene(host);
        };
        self.offset = next;
        let command = match record.kind {
            TobRecordKind::Command(command) => command,
            TobRecordKind::Statement { metadata, program } => {
                host.game
                    .vm_mut()
                    .start_tob_statement(TobProgram::statement(metadata, program))?;
                return Ok(Progress::Continue);
            }
            TobRecordKind::Text(text) => {
                if self.line.text.replace(text.to_vec()).is_some() {
                    return Err(self.unsupported(position, "consecutive dialogue text records"));
                }
                return Ok(Progress::Continue);
            }
        };
        let operands = command.operands()?;
        let qualified = !matches!(&command.qualifier, TobQualifier::None);
        let condition = match command.qualifier {
            TobQualifier::None => true,
            TobQualifier::Words([variable, expected]) => {
                host.game.vm().tob_variable(variable)? == expected as i32
            }
            TobQualifier::Embedded { first, second } => host
                .game
                .vm_mut()
                .execute_tob_expression(TobProgram::expression(first, second))?,
        };
        let condition = if qualified {
            self.checkpoint_predicate(host, position, condition)?
        } else {
            condition
        };
        if !condition {
            return Ok(Progress::Continue);
        }
        let opcode = command.opcode;
        match (opcode, operands.as_slice()) {
            (0 | 3, [TobOperand::Integer(target)])
            | (
                8,
                [
                    TobOperand::TaggedInteger {
                        tag: 255,
                        value: target,
                    },
                    TobOperand::Omitted,
                ],
            ) => {
                self.jump(position, *target)?;
            }
            (7 | 8, [TobOperand::Omitted, TobOperand::Bytes(name)]) => {
                let name = name.strip_suffix(&[0]).unwrap_or(name);
                let name = encoding_rs::SHIFT_JIS
                    .decode_without_bom_handling_and_without_replacement(name)
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "invalid Lucifen TOB scenario name",
                        )
                    })?;
                let mut scene = host.load_tob_scene(&name)?;
                self.discard_prepared_scene(host);
                if opcode == 7 {
                    std::mem::swap(self, &mut scene);
                    self.caller = Some(Box::new(scene));
                } else {
                    scene.caller = self.caller.take();
                    *self = scene;
                }
            }
            (9, [TobOperand::Omitted, TobOperand::Omitted]) => {
                return self.finish_scene(host);
            }
            (12, [TobOperand::Integer(id)]) => {
                let id = u32::try_from(*id)
                    .map_err(|_| self.unsupported(position, "negative line number"))?;
                if self.line.text.is_none() {
                    return Err(self.unsupported(position, "line number without dialogue text"));
                }
                if let Some(choice) = &mut self.choice {
                    choice.number(id)?;
                } else {
                    self.line_stage = Some(message::LineStage::Numbered(id));
                }
            }
            (13, [TobOperand::Integer(0), entries @ .., TobOperand::Integer(0)])
                if entries.len() == 8 && self.choice.is_some() =>
            {
                self.choice.as_mut().unwrap().set_options(entries)?;
            }
            (14, []) if self.line.text.is_some() && self.choice.is_none() => {
                self.choice = Some(choice::Draft::default());
            }
            (16 | 17, []) => {
                let id = if opcode == 16 {
                    let Some(message::LineStage::Numbered(id)) = self.line_stage else {
                        return Err(
                            self.unsupported(position, "dialogue wait without a line number")
                        );
                    };
                    id
                } else {
                    let Some(id) = self.choice.as_ref().and_then(choice::Draft::ready) else {
                        return Err(self.unsupported(position, "incomplete choice"));
                    };
                    id
                };
                self.checkpoint_line(host, id)?;
                if host.tob_restore.is_some() {
                    if self.choice.is_some() {
                        self.replay_choice(host)?;
                    }
                    self.line = message::Draft::default();
                    self.line_stage = None;
                } else {
                    self.line_stage = Some(message::LineStage::Starting(id));
                    return Ok(Progress::Wait);
                }
            }
            (4, [TobOperand::Embedded { first, second }])
                if matches!(command.qualifier, TobQualifier::None) =>
            {
                host.game
                    .vm_mut()
                    .execute_tob_expression(TobProgram::expression(first, second))?;
            }
            (18, [TobOperand::Bytes(caption)])
                if matches!(command.qualifier, TobQualifier::None) =>
            {
                let caption = caption.split(|&byte| byte == 0).next().unwrap_or_default();
                let limit = host.encoded_prefix_length(caption, host.slot_chapter.len() - 1);
                host.slot_chapter.fill(0);
                host.slot_chapter[..limit].copy_from_slice(&caption[..limit]);
            }
            (20, [TobOperand::Integer(ms)]) => {
                let duration = u32::try_from(*ms)
                    .map_err(|_| self.unsupported(position, "negative wait duration"))?;
                self.wait = Some(WaitFor::Time {
                    start: host.timers.now(),
                    duration,
                });
                return Ok(Progress::Wait);
            }
            (24, [speaker, voice]) => {
                self.line.speaker = message::optional_string(speaker)
                    .ok_or_else(|| self.unsupported(position, "invalid speaker operand"))?;
                self.line.voice = message::optional_string(voice)
                    .ok_or_else(|| self.unsupported(position, "invalid voice operand"))?;
            }
            (
                27,
                [
                    TobOperand::Integer(size),
                    TobOperand::Omitted,
                    TobOperand::Omitted,
                    TobOperand::Omitted,
                ],
            ) => {
                let size = u16::try_from(*size)
                    .map_err(|_| self.unsupported(position, "invalid dialogue font size"))?;
                self.line.font_size = (size != 0).then_some(size);
            }
            (
                34,
                [
                    TobOperand::Bytes(path),
                    TobOperand::TaggedInteger { tag: 2, value: 1 },
                ],
            ) => {
                self.load_background(host, position, path)?;
            }
            (
                35,
                [
                    TobOperand::Integer(color),
                    TobOperand::TaggedInteger { tag: 2, value: 1 },
                ],
            ) => {
                let [red, green, blue] = packed_rgb(*color as u32);
                let display = host.graphics.display();
                host.stop_tob_background_motion();
                if !host
                    .graphics
                    .set_background_color(display, [red, green, blue, 255], 0)?
                {
                    return Err(self.unsupported(position, "invalid background target"));
                }
                host.reset_tob_backdrop(None);
            }
            (
                37,
                [
                    TobOperand::Integer(tone @ (0..=4)),
                    horizontal,
                    vertical,
                    letterbox,
                    TobOperand::TaggedInteger { tag: 2, value: 1 },
                ],
            ) => {
                let [Some(horizontal), Some(vertical), Some(letterbox)] =
                    [horizontal, vertical, letterbox].map(backdrop::boolean_operand)
                else {
                    return Err(self.unsupported(position, "invalid background filter flags"));
                };
                host.set_tob_backdrop_appearance(*tone, horizontal, vertical, letterbox)?;
            }
            (
                38,
                [
                    TobOperand::Integer(radius),
                    TobOperand::Integer(1) | TobOperand::TaggedInteger { tag: 2, value: 1 },
                ],
            ) => {
                let radius = u32::try_from(*radius)
                    .map_err(|_| self.unsupported(position, "negative background blur radius"))?;
                host.set_tob_backdrop_blur(radius)?;
            }
            (
                39,
                [
                    TobOperand::Integer(x),
                    TobOperand::Integer(y),
                    TobOperand::TaggedInteger { tag: 2, value: 1 },
                ],
            ) => {
                let display = host.graphics.display();
                host.stop_tob_background_motion();
                if !host.graphics.shift_background(display, [*x, *y]) {
                    return Err(self.unsupported(position, "background crop without a background"));
                }
            }
            (
                40,
                [
                    next_scene @ (TobOperand::Omitted | TobOperand::Integer(0 | 1)),
                    TobOperand::Omitted,
                ],
            ) => {
                self.begin_backdrop_scope(host, matches!(next_scene, TobOperand::Integer(1)))?;
            }
            (41, [commit @ (TobOperand::Omitted | TobOperand::Integer(0 | 1))]) => {
                self.finish_backdrop_scope(
                    host,
                    position,
                    matches!(commit, TobOperand::Integer(1)),
                )?;
            }
            (
                42,
                [
                    TobOperand::Integer(x),
                    TobOperand::Integer(y),
                    TobOperand::Integer(scale_x),
                    TobOperand::Integer(scale_y),
                    TobOperand::TaggedInteger { tag: 2, value: 1 },
                ],
            ) if scale_x == scale_y && *scale_x > 0 => {
                self.set_tob_static_zoom(host, position, [*x, *y], f64::from(*scale_x))?;
            }
            (
                43,
                [
                    TobOperand::Bytes(scale),
                    TobOperand::Integer(x),
                    TobOperand::Integer(y),
                    TobOperand::TaggedInteger { tag: 2, value: 1 },
                ],
            ) => {
                let scale = effect_decimal(scale)
                    .filter(|scale| *scale > 0.0)
                    .ok_or_else(|| self.unsupported(position, "invalid background zoom scale"))?;
                self.set_tob_static_zoom(host, position, [*x, *y], scale)?;
            }
            (
                45,
                [
                    TobOperand::Bytes(scale),
                    TobOperand::Integer(x),
                    TobOperand::Integer(y),
                    TobOperand::Integer(ms),
                    ease @ (TobOperand::Omitted | TobOperand::Bytes(_)),
                    TobOperand::Omitted | TobOperand::Integer(1),
                ],
            ) => {
                let scale = effect_decimal(scale)
                    .filter(|scale| *scale > 0.0)
                    .ok_or_else(|| self.unsupported(position, "invalid background zoom scale"))?;
                let ease = if let TobOperand::Bytes(value) = ease {
                    effect_decimal(value).ok_or_else(|| {
                        self.unsupported(position, "invalid background zoom easing")
                    })?
                } else {
                    0.0
                };
                let duration = u32::try_from(*ms)
                    .map_err(|_| self.unsupported(position, "negative background zoom duration"))?;
                host.stop_tob_background_motion();
                let motion = host.effects.start_zoom(
                    host.graphics.display(),
                    ZoomSettings {
                        center: [*x, *y],
                        scale,
                        ease,
                        duration,
                    },
                    host.timers.now(),
                    &mut host.graphics,
                )?;
                host.tob_background_motion = (motion != 0).then_some(motion);
            }
            (
                47,
                [
                    TobOperand::Bytes(path),
                    TobOperand::Integer(ms),
                    TobOperand::Omitted,
                    TobOperand::Omitted,
                    TobOperand::Omitted,
                    TobOperand::Omitted | TobOperand::Integer(1),
                    TobOperand::Omitted,
                ],
            ) => {
                let path = motion_path(path)
                    .map_err(|_| self.unsupported(position, "background motion path"))?;
                let duration = u32::try_from(*ms).map_err(|_| {
                    self.unsupported(position, "negative background motion duration")
                })?;
                // Sequences that mark the pan for a dissolve use the same
                // motion. The transition renders the destination live.
                host.stop_tob_background_motion();
                let motion = host.effects.start_background(
                    host.graphics.display(),
                    path,
                    duration,
                    host.timers.now(),
                    &mut host.graphics,
                )?;
                host.tob_background_motion = (motion != 0).then_some(motion);
            }
            (
                49,
                [
                    TobOperand::Integer(x),
                    TobOperand::Integer(y),
                    from_scale,
                    from_rotation,
                    to_scale,
                    to_rotation,
                    TobOperand::Integer(duration),
                    TobOperand::Integer(opacity),
                    ease,
                    TobOperand::Omitted | TobOperand::Integer(0),
                    TobOperand::Omitted | TobOperand::Integer(0),
                ],
            ) => {
                let [Some(from_scale), Some(to_scale)] =
                    [from_scale, to_scale].map(|value| decimal_operand(value, 1.0))
                else {
                    return Err(self.unsupported(position, "invalid centered motion blur scale"));
                };
                let [Some(from_turns), Some(to_turns)] = [from_rotation, to_rotation]
                    .map(|value| decimal_operand(value, 0.0).map(|value| (value * -512.0).trunc()))
                else {
                    return Err(self.unsupported(position, "invalid centered motion blur rotation"));
                };
                let path = BackgroundTransformPath::Centered {
                    center: [*x, *y],
                    scale: [from_scale, to_scale],
                    turns: [from_turns, to_turns],
                };
                self.start_tob_blur_motion(host, position, path, *duration, *opacity, ease)?;
            }
            (
                50,
                [
                    TobOperand::Bytes(path),
                    smooth,
                    TobOperand::Integer(duration),
                    TobOperand::Integer(opacity)
                    | TobOperand::TaggedInteger {
                        tag: 2,
                        value: opacity,
                    },
                    ease,
                    TobOperand::Omitted | TobOperand::Integer(0),
                    TobOperand::Omitted | TobOperand::Integer(0),
                ],
            ) => {
                let path = motion_path(path)
                    .map_err(|_| self.unsupported(position, "invalid motion blur path"))?;
                let smooth = plane_flag(smooth).ok_or_else(|| {
                    self.unsupported(position, "invalid motion blur interpolation")
                })?;
                let path = BackgroundTransformPath::parse(path, smooth)?;
                self.start_tob_blur_motion(host, position, path, *duration, *opacity, ease)?;
            }
            (
                48,
                [
                    TobOperand::Bytes(path),
                    TobOperand::Integer(1) | TobOperand::TaggedInteger { tag: 2, value: 1 },
                ],
            ) => {
                let path = motion_path(path)
                    .map_err(|_| self.unsupported(position, "invalid background placement path"))?;
                host.stop_tob_background_motion();
                crate::effects::Effects::position_background(
                    host.graphics.display(),
                    path,
                    &mut host.graphics,
                )?;
            }
            (
                56,
                [
                    TobOperand::Omitted | TobOperand::Integer(0 | 1),
                    TobOperand::TaggedInteger { tag: 2, value: 1 },
                ],
            ) => {
                if let Some(motion) = host.tob_background_motion.take()
                    && host.effects.playing(motion)
                {
                    self.wait = Some(WaitFor::Motion(motion));
                    return Ok(Progress::Wait);
                }
            }
            (57, [TobOperand::Integer(0 | 1)]) => {
                host.stop_tob_background_motion();
                host.stop_tob_background_wave();
                host.stop_tob_noise();
            }
            (
                58,
                [
                    TobOperand::Integer(opacity),
                    TobOperand::Integer(0),
                    primary,
                    overlay,
                ],
            ) => {
                let opacity = u8::try_from(*opacity)
                    .map_err(|_| self.unsupported(position, "invalid noise opacity"))?;
                let [Some(primary), Some(overlay)] = [primary, overlay].map(plane_flag) else {
                    return Err(self.unsupported(position, "invalid noise plane flags"));
                };
                host.stop_tob_noise();
                let noise = host.start_scene_noise(
                    host.graphics.display(),
                    NoiseSettings {
                        opacity,
                        priority: 1993,
                        visible: [primary, overlay],
                    },
                )?;
                host.tob_noise = (noise != 0).then_some(noise);
            }
            (
                59,
                [
                    TobOperand::Integer(kind @ (0..=2)),
                    TobOperand::Integer(amplitude),
                    TobOperand::Integer(samples),
                    TobOperand::Integer(period),
                    TobOperand::Integer(fill_edges @ (0 | 1)),
                    sustain,
                    TobOperand::Integer(attack)
                    | TobOperand::TaggedInteger {
                        tag: 2,
                        value: attack,
                    },
                    TobOperand::Integer(decay)
                    | TobOperand::TaggedInteger {
                        tag: 2,
                        value: decay,
                    },
                    TobOperand::Omitted,
                ],
            ) => {
                let sustain = match sustain {
                    TobOperand::Omitted => 0,
                    TobOperand::Integer(value) => *value,
                    _ => return Err(self.unsupported(position, "invalid background haze sustain")),
                };
                let [Ok(samples), Ok(period), Ok(sustain), Ok(attack), Ok(decay)] =
                    [*samples, *period, sustain, *attack, *decay].map(u32::try_from)
                else {
                    return Err(self.unsupported(position, "negative background haze parameter"));
                };
                host.start_tob_background_wave(
                    *kind,
                    *amplitude,
                    samples,
                    HazeTiming {
                        period,
                        sustain,
                        attack,
                        decay,
                        fill_edges: *fill_edges != 0,
                    },
                )?;
            }
            (
                60,
                [
                    TobOperand::Integer(ms),
                    TobOperand::Integer(3),
                    TobOperand::Integer(0),
                    TobOperand::Omitted,
                ],
            ) => {
                let duration = u32::try_from(*ms).map_err(|_| {
                    self.unsupported(position, "invalid synchronous dissolve duration")
                })?;
                // The sibling eye catch requests this four-operand dissolve
                // on the current scene and polls until completion.
                self.transition(host, position, SceneEffect::crossfade(duration))?;
                self.wait = Some(WaitFor::SkippableTransition(host.graphics.display()));
                return Ok(Progress::Wait);
            }
            (
                61,
                [
                    TobOperand::Integer(kind @ (0..=2)),
                    TobOperand::Integer(count)
                    | TobOperand::TaggedInteger {
                        tag: 2,
                        value: count,
                    },
                    primary @ (TobOperand::Omitted | TobOperand::Integer(0 | 1)),
                    TobOperand::Integer(prefill @ (0 | 1))
                    | TobOperand::TaggedInteger {
                        tag: 2,
                        value: prefill @ (0 | 1),
                    },
                    overlay,
                    TobOperand::Omitted | TobOperand::Integer(1),
                ],
            ) => {
                let kind = match kind {
                    0 => ParticleKind::Paper,
                    1 => ParticleKind::Light,
                    _ => ParticleKind::Snow,
                };
                let count = usize::try_from(*count)
                    .map_err(|_| self.unsupported(position, "negative particle count"))?;
                let overlay = match overlay {
                    TobOperand::Omitted | TobOperand::Integer(0) => false,
                    TobOperand::Integer(1) => true,
                    _ => return Err(self.unsupported(position, "particle overlay operand")),
                };
                let effect = if count == 0 {
                    None
                } else {
                    Some(host.start_scene_particles(
                        host.graphics.display(),
                        ParticleSettings {
                            kind,
                            count,
                            priority: 100,
                            priority_step: 1993,
                            prefill: *prefill != 0,
                            visible: [matches!(primary, TobOperand::Integer(1)), overlay],
                        },
                    )?)
                };
                if let Some(old) = std::mem::replace(&mut host.tob_particle_effect, effect) {
                    host.effects.stop(old, &mut host.graphics);
                }
            }
            (
                63,
                [
                    TobOperand::Omitted | TobOperand::Integer(0 | 1),
                    TobOperand::TaggedInteger { tag: 2, value: 1 },
                    TobOperand::Omitted,
                ],
            ) => {
                // The matching sibling scene invokes native 208 to clear
                // its retained task handle after the background transition.
                host.stop_tob_background_wave();
                host.stop_tob_noise();
                if let Some(handle) = host.tob_particle_effect.take() {
                    host.effects.stop(handle, &mut host.graphics);
                }
            }
            (
                64,
                [
                    TobOperand::Omitted,
                    TobOperand::TaggedInteger { tag: 2, value: 1 },
                ],
            ) => {
                let target = host.graphics.display();
                if host.graphics.transition_active(target) {
                    self.wait = Some(WaitFor::Transition(target));
                    return Ok(Progress::Wait);
                }
            }
            (71, [TobOperand::Integer(visible @ (0 | 1))]) => {
                host.set_tob_message_visible(*visible != 0);
            }
            (
                73,
                [
                    TobOperand::Integer(slot @ (0..=4)),
                    pose @ (TobOperand::Bytes(_) | TobOperand::Omitted),
                    TobOperand::Integer(anchor @ (-1..=2))
                    | TobOperand::TaggedInteger {
                        tag: 2,
                        value: anchor @ (-1..=2),
                    },
                    TobOperand::Integer(0) | TobOperand::TaggedInteger { tag: 2, value: 0 },
                    TobOperand::Omitted,
                ],
            ) => {
                self.load_live_pose(host, position, *slot as usize, pose, *anchor)?;
            }
            (
                73,
                [
                    TobOperand::Integer(slot @ (0..=4)),
                    pose @ (TobOperand::Bytes(_) | TobOperand::Omitted),
                    TobOperand::Integer(anchor @ (-1..=2))
                    | TobOperand::TaggedInteger {
                        tag: 2,
                        value: anchor @ (-1..=2),
                    },
                    TobOperand::Integer(1) | TobOperand::TaggedInteger { tag: 2, value: 1 },
                    TobOperand::Omitted,
                ],
            ) => {
                let slot = *slot as usize;
                let edit = self.read_pose_edit(host, position, pose, *anchor)?;
                self.prepare_pose(host, slot, edit);
            }
            (
                74,
                [
                    TobOperand::Integer(slot @ (0..=4)),
                    TobOperand::Integer(tone @ (1..=3)),
                    TobOperand::Omitted,
                    TobOperand::Omitted,
                    prepared,
                    TobOperand::Omitted,
                ],
            ) => {
                let prepared = plane_flag(prepared)
                    .ok_or_else(|| self.unsupported(position, "invalid actor tone target"))?;
                self.filter_actor_bitmap(
                    host,
                    position,
                    *slot as usize,
                    prepared,
                    |graphics, bitmap| {
                        backdrop::apply_bitmap_tone(graphics, bitmap, *tone);
                    },
                )?;
            }
            (
                75,
                [
                    TobOperand::Integer(slot @ (0..=4)),
                    TobOperand::Integer(radius),
                    prepared,
                    TobOperand::Omitted,
                ],
            ) => {
                let radius = u32::try_from(*radius)
                    .map_err(|_| self.unsupported(position, "invalid actor blur radius"))?;
                let prepared = plane_flag(prepared)
                    .ok_or_else(|| self.unsupported(position, "invalid actor blur target"))?;
                self.filter_actor_bitmap(
                    host,
                    position,
                    *slot as usize,
                    prepared,
                    |graphics, bitmap| {
                        graphics.blur_bitmap(bitmap, [radius; 2], None, false);
                    },
                )?;
            }
            (
                76,
                [
                    TobOperand::Integer(slot @ (0..=4)),
                    TobOperand::Integer(edge @ (0..=2)),
                    TobOperand::Integer(outside @ (0 | 1)),
                    prepared @ (TobOperand::Integer(0 | 1)
                    | TobOperand::TaggedInteger {
                        tag: 2,
                        value: 0 | 1,
                    }),
                    TobOperand::Omitted,
                ],
            ) => {
                let slot = *slot as usize;
                let outside = *outside != 0;
                if plane_flag(prepared) == Some(true) {
                    self.prepare_actor_anchor(slot, *edge, outside);
                } else if !host.place_tob_actor_on_edge(slot, *edge, outside) {
                    return Err(self.unsupported(position, "character positioning without a pose"));
                }
            }
            (
                78 | 79,
                [
                    TobOperand::Integer(slot @ (0..=4)),
                    TobOperand::Integer(1) | TobOperand::TaggedInteger { tag: 2, value: 1 },
                    TobOperand::Omitted,
                ],
            ) => {
                self.prepare_actor_order(*slot as usize, command.opcode == 79);
            }
            (
                80,
                [
                    TobOperand::Integer(1) | TobOperand::TaggedInteger { tag: 2, value: 1 },
                    TobOperand::TaggedInteger { tag: 2, value: -1 },
                ],
            ) => {
                self.prepare_hide_all_actors(host);
            }
            (
                81,
                [
                    TobOperand::Integer(slot @ (0..=4)),
                    TobOperand::Bytes(path),
                    duration,
                    prepared @ (TobOperand::Omitted | TobOperand::Integer(0 | 1)),
                    TobOperand::Omitted | TobOperand::Integer(0),
                    repeat @ (TobOperand::Omitted | TobOperand::Integer(1)),
                ],
            ) => {
                let path = motion_path(path)
                    .map_err(|_| self.unsupported(position, "non-ASCII character movement"))?;
                let duration = match duration {
                    TobOperand::Integer(ms) => u32::try_from(*ms).map_err(|_| {
                        self.unsupported(position, "negative character movement duration")
                    })?,
                    TobOperand::Omitted if matches!(path.trim(), "F" | "B" | "f" | "b") => 0,
                    // For an omitted duration the timing is in the motion string.
                    TobOperand::Omitted => 1,
                    _ => {
                        return Err(
                            self.unsupported(position, "invalid character movement duration")
                        );
                    }
                };
                let path = if matches!(repeat, TobOperand::Integer(1)) {
                    std::borrow::Cow::Owned(format!("{path} L"))
                } else {
                    std::borrow::Cow::Borrowed(path)
                };
                if matches!(prepared, TobOperand::Integer(1)) {
                    self.prepare_actor_motion(
                        position,
                        *slot as usize,
                        path.into_owned(),
                        duration,
                    );
                } else {
                    self.move_actor(host, position, *slot as usize, &path, duration)?;
                }
            }
            (
                82,
                [
                    TobOperand::Integer(slot @ (0..=4)),
                    TobOperand::Bytes(path),
                    TobOperand::Integer(0) | TobOperand::TaggedInteger { tag: 2, value: 0 },
                    TobOperand::Omitted,
                ],
            ) => {
                let path = motion_path(path)
                    .map_err(|_| self.unsupported(position, "invalid character placement path"))?;
                self.move_actor(host, position, *slot as usize, path, 0)?;
            }
            (
                82,
                [
                    TobOperand::Integer(slot @ (0..=4)),
                    TobOperand::Bytes(path),
                    TobOperand::Integer(1) | TobOperand::TaggedInteger { tag: 2, value: 1 },
                    TobOperand::Omitted,
                ],
            ) => {
                let path = motion_path(path)
                    .map_err(|_| {
                        self.unsupported(position, "invalid prepared character placement path")
                    })?
                    .to_owned();
                self.prepare_actor_position(*slot as usize, path);
            }
            (
                85,
                [
                    slot @ (TobOperand::Omitted | TobOperand::Integer(0..=4)),
                    TobOperand::Omitted,
                    TobOperand::Omitted,
                    TobOperand::TaggedInteger { tag: 2, value: 1 },
                ],
            ) => {
                let handles = host.take_tob_actor_motions(slot);
                for handle in handles.into_iter().flatten() {
                    host.effects.finish_sprite_cycle(handle, host.timers.now());
                }
                if handles
                    .into_iter()
                    .flatten()
                    .any(|handle| host.effects.playing(handle))
                {
                    self.wait = Some(WaitFor::ActorMotions(handles));
                    return Ok(Progress::Wait);
                }
            }
            (
                86,
                [
                    slot @ (TobOperand::Omitted | TobOperand::Integer(0..=4)),
                    TobOperand::Omitted,
                    TobOperand::Omitted,
                ],
            ) => {
                for handle in host.take_tob_actor_motions(slot).into_iter().flatten() {
                    host.effects.stop(handle, &mut host.graphics);
                }
            }
            (90, []) => {
                self.discard_prepared_scene(host);
                self.prepared_scene = Some(actors::PreparedScene::default());
            }
            (93, [TobOperand::Integer(ms)]) => {
                let duration = u32::try_from(*ms)
                    .map_err(|_| self.unsupported(position, "negative background fade duration"))?;
                self.transition(host, position, SceneEffect::crossfade(duration))?;
            }
            (93, [TobOperand::Omitted]) => {
                self.transition(host, position, SceneEffect::crossfade(1000))?;
            }
            (91, [TobOperand::TaggedInteger { tag: 2, value: 1 }]) => {
                let target = host.graphics.display();
                if host.graphics.transition_active(target) {
                    self.wait = Some(WaitFor::Transition(target));
                } else {
                    self.apply_prepared_scene(host)?;
                    host.graphics.present_display()?;
                }
                return Ok(Progress::Wait);
            }
            (92, []) => {
                host.graphics.finish_transition(host.graphics.display());
            }
            (
                94,
                [
                    TobOperand::Integer(index),
                    milliseconds,
                    TobOperand::Integer(softness)
                    | TobOperand::TaggedInteger {
                        tag: 2,
                        value: softness,
                    },
                ],
            ) => {
                let index = u16::try_from(*index)
                    .map_err(|_| self.unsupported(position, "invalid transition rule number"))?;
                let duration = effect_parameter(milliseconds)
                    .and_then(|ms| u32::try_from(ms).ok())
                    .ok_or_else(|| {
                        self.unsupported(position, "invalid rule transition duration")
                    })?;
                self.transition_rule(host, position, index, duration, *softness)?;
            }
            (
                95,
                [
                    TobOperand::Integer(operation @ (29 | 86)),
                    TobOperand::Integer(ms),
                    TobOperand::Integer(reverse @ (0 | 1)),
                ],
            ) => {
                let duration = u32::try_from(*ms)
                    .map_err(|_| self.unsupported(position, "negative wipe transition duration"))?;
                self.transition(
                    host,
                    position,
                    SceneEffect {
                        transform: TransitionTransform::native_wipe(
                            *operation as u8,
                            *reverse != 0,
                        ),
                        ..SceneEffect::crossfade(duration)
                    },
                )?;
            }
            (
                96,
                [
                    TobOperand::Integer(effect),
                    TobOperand::Integer(ms),
                    a,
                    b,
                    c,
                ],
            ) => {
                let [Some(a), Some(b), Some(c)] = [a, b, c].map(effect_parameter) else {
                    return Err(self.unsupported(position, "invalid scene transition parameters"));
                };
                let transform = scene_transform(*effect, a, b, c)
                    .ok_or_else(|| self.unsupported(position, "scene transition effect"))?;
                let duration = match ms {
                    0 => 1000,
                    _ => u32::try_from(*ms).map_err(|_| {
                        self.unsupported(position, "negative scene transition duration")
                    })?,
                };
                let duration = if matches!(transform, TransitionTransform::Wave { .. }) {
                    duration.max(2)
                } else {
                    duration
                };
                self.transition(
                    host,
                    position,
                    SceneEffect {
                        transform: Some(transform),
                        ..SceneEffect::crossfade(duration)
                    },
                )?;
            }
            (
                99,
                [
                    TobOperand::Bytes(path),
                    TobOperand::Integer(ms),
                    TobOperand::Omitted,
                    TobOperand::Omitted,
                    TobOperand::Omitted,
                    TobOperand::Omitted,
                ],
            ) => {
                let duration = u32::try_from(*ms).map_err(|_| {
                    self.unsupported(position, "invalid backdrop dissolve duration")
                })?;
                self.load_background(host, position, path)?;
                self.transition(host, position, SceneEffect::crossfade(duration))?;
            }
            (
                100,
                [
                    TobOperand::Bytes(path),
                    TobOperand::Integer(index),
                    TobOperand::Integer(ms),
                    TobOperand::Integer(softness),
                    TobOperand::Omitted,
                    TobOperand::Omitted,
                    TobOperand::Omitted,
                    TobOperand::Omitted,
                ],
            ) => {
                let index = u16::try_from(*index)
                    .map_err(|_| self.unsupported(position, "invalid backdrop rule index"))?;
                let duration = u32::try_from(*ms)
                    .map_err(|_| self.unsupported(position, "invalid backdrop rule duration"))?;
                self.load_background(host, position, path)?;
                self.transition_rule(host, position, index, duration, *softness)?;
            }
            (
                101,
                [
                    TobOperand::Bytes(path),
                    TobOperand::Integer(86),
                    TobOperand::Integer(ms),
                    TobOperand::Integer(reverse @ (0 | 1)),
                    TobOperand::Omitted,
                    TobOperand::Omitted,
                    TobOperand::Omitted,
                    TobOperand::Omitted,
                ],
            ) => {
                let duration = u32::try_from(*ms)
                    .map_err(|_| self.unsupported(position, "negative transform duration"))?;
                self.load_background(host, position, path)?;
                self.transition(
                    host,
                    position,
                    SceneEffect {
                        transform: Some(TransitionTransform::VerticalSplit {
                            reverse: *reverse != 0,
                        }),
                        ..SceneEffect::crossfade(duration)
                    },
                )?;
            }
            (97, [TobOperand::Integer(ms)]) => {
                let duration = u32::try_from(*ms)
                    .map_err(|_| self.unsupported(position, "negative fade to black duration"))?;
                let duration = if duration == 0 { 1000 } else { duration };
                let target = host.graphics.display();
                self.discard_prepared_scene(host);
                host.stop_tob_background_motion();
                host.hide_tob_message();
                if !host
                    .graphics
                    .set_background_color(target, [0, 0, 0, 255], 0)?
                {
                    return Err(self.unsupported(position, "invalid fade to black target"));
                }
                host.reset_tob_backdrop(None);
                self.prepare_hide_all_actors(host);
                self.transition(host, position, SceneEffect::crossfade(duration))?;
            }
            (
                111,
                [
                    duration,
                    TobOperand::Integer(color)
                    | TobOperand::TaggedInteger {
                        tag: 2,
                        value: color,
                    },
                ],
            ) => {
                let duration = match duration {
                    TobOperand::Omitted => 600,
                    TobOperand::Integer(ms) if *ms >= 0 => {
                        // The sibling scripts split the duration into four parts in
                        // and two out, using 600 ms if the input is below six.
                        if *ms < 6 { 600 } else { *ms as u32 }
                    }
                    _ => return Err(self.unsupported(position, "flash duration")),
                };
                let unit = duration / 6;
                let [red, green, blue] = packed_rgb(*color as u32);
                self.transition(
                    host,
                    position,
                    SceneEffect {
                        transform: Some(TransitionTransform::ColorFlash {
                            color: [red, green, blue, 255],
                            rise_ms: unit * 4,
                        }),
                        ..SceneEffect::crossfade(unit * 6)
                    },
                )?;
                self.wait = Some(WaitFor::Transition(host.graphics.display()));
                return Ok(Progress::Wait);
            }
            (
                102,
                [
                    TobOperand::Integer(slot @ (0..=4)),
                    pose @ (TobOperand::Bytes(_) | TobOperand::Omitted),
                    anchor @ (TobOperand::Integer(-1..=2 | 600)
                    | TobOperand::TaggedInteger {
                        tag: 2,
                        value: -1..=2,
                    }),
                    milliseconds,
                    TobOperand::Omitted,
                ],
            ) => {
                let (anchor, duration) = match (anchor, milliseconds) {
                    (TobOperand::Integer(600), TobOperand::Omitted) => (-1, 600),
                    (
                        TobOperand::Integer(anchor @ (-1..=2))
                        | TobOperand::TaggedInteger {
                            tag: 2,
                            value: anchor @ (-1..=2),
                        },
                        duration @ (TobOperand::Omitted | TobOperand::Integer(_)),
                    ) => {
                        let ms = match duration {
                            TobOperand::Integer(ms) if *ms != 0 => {
                                u32::try_from(*ms).map_err(|_| {
                                    self.unsupported(
                                        position,
                                        "negative character dissolve duration",
                                    )
                                })?
                            }
                            _ => 300,
                        };
                        (*anchor, ms)
                    }
                    _ => {
                        return Err(
                            self.unsupported(position, "invalid character dissolve parameters")
                        );
                    }
                };
                let slot = *slot as usize;
                let edit = self.read_pose_edit(host, position, pose, anchor)?;
                self.discard_prepared_scene(host);
                self.prepare_pose(host, slot, edit);
                self.transition(host, position, SceneEffect::crossfade(duration))?;
            }
            (
                104,
                [
                    duration,
                    TobOperand::TaggedInteger { tag: 2, value: -1 },
                    TobOperand::TaggedInteger { tag: 2, value: 32 },
                    TobOperand::TaggedInteger { tag: 2, value: -1 },
                ],
            ) => {
                let duration = match duration {
                    TobOperand::Omitted | TobOperand::Integer(0) => 300,
                    TobOperand::Integer(ms) if *ms > 0 => *ms as u32,
                    _ => {
                        return Err(self.unsupported(position, "character clear dissolve duration"));
                    }
                };
                // The sibling's clear-and-dissolve routine keeps the
                // backdrop and runs asynchronously, with -1 selecting crossfade.
                self.discard_prepared_scene(host);
                self.prepare_hide_all_actors(host);
                self.transition(host, position, SceneEffect::crossfade(duration))?;
            }
            (105 | 106, [TobOperand::Integer(x), TobOperand::Integer(y), timing @ ..]) => {
                let (frequency, duration, end_gain) = match (opcode, timing) {
                    (
                        105,
                        [
                            duration,
                            TobOperand::Omitted,
                            gain @ (TobOperand::Omitted | TobOperand::Integer(0..)),
                            TobOperand::TaggedInteger { tag: 2, value: 1 },
                        ],
                    ) => {
                        let end_gain = match gain {
                            TobOperand::Integer(percent) => f64::from(*percent) / 100.0,
                            _ => 0.0,
                        };
                        (0, duration, end_gain)
                    }
                    (
                        106,
                        [
                            TobOperand::Integer(cycles),
                            duration,
                            TobOperand::Omitted,
                            TobOperand::Omitted,
                            TobOperand::TaggedInteger { tag: 2, value: 1 },
                        ],
                    ) => (*cycles, duration, 0.0),
                    _ => {
                        return Err(self.unsupported(position, "invalid quake transition operands"));
                    }
                };
                let (TobOperand::Integer(ms) | TobOperand::TaggedInteger { tag: 2, value: ms }) =
                    duration
                else {
                    return Err(self.unsupported(position, "invalid quake transition duration"));
                };
                let duration = u32::try_from(*ms)
                    .map_err(|_| self.unsupported(position, "negative quake duration"))?;
                let duration = if duration == 0 { 500 } else { duration };
                self.transition(
                    host,
                    position,
                    SceneEffect {
                        quake: Some(TransitionQuake {
                            amplitude: [*x, *y],
                            frequency,
                            end_gain,
                            fill_edges: false,
                        }),
                        ..SceneEffect::crossfade(duration)
                    },
                )?;
            }
            (
                107,
                [
                    TobOperand::Integer(x),
                    TobOperand::Integer(y),
                    TobOperand::Integer(ms),
                    TobOperand::Omitted,
                    TobOperand::Omitted,
                    primary,
                    overlay,
                    TobOperand::Omitted,
                ],
            )
            | (
                108,
                [
                    TobOperand::Integer(x),
                    TobOperand::Integer(y),
                    TobOperand::Integer(_),
                    TobOperand::Integer(ms),
                    TobOperand::Omitted,
                    TobOperand::Omitted,
                    primary,
                    overlay,
                    TobOperand::Omitted,
                ],
            ) => {
                let [Some(primary), Some(overlay)] = [primary, overlay].map(plane_flag) else {
                    return Err(self.unsupported(position, "invalid quake plane flags"));
                };
                let duration = match ms {
                    -1 => u32::MAX,
                    0 => 500,
                    1.. => *ms as u32,
                    _ => {
                        return Err(self.unsupported(position, "invalid continuous quake duration"));
                    }
                };
                let frequency = if opcode == 108 {
                    let TobOperand::Integer(cycles) = &operands[2] else {
                        unreachable!("periodic quake has an integer cycle count");
                    };
                    *cycles
                } else {
                    0
                };
                host.stop_tob_quake();
                let quake = host.effects.start_quake(
                    host.graphics.display(),
                    QuakeSettings {
                        duration,
                        frequency,
                        amplitude: [*x, *y],
                        end_gain: 0.0,
                        fill_edges: false,
                        primary,
                        overlay,
                    },
                    host.timers.now(),
                    &mut host.graphics,
                )?;
                host.tob_quake = (quake != 0).then_some(quake);
            }
            (
                109,
                [
                    TobOperand::Omitted,
                    TobOperand::TaggedInteger { tag: 2, value: 1 },
                ],
            ) => {
                if let Some(quake) = host.tob_quake.take()
                    && host.effects.playing(quake)
                {
                    self.wait = Some(WaitFor::Motion(quake));
                    return Ok(Progress::Wait);
                }
            }
            (110, [TobOperand::Omitted | TobOperand::Integer(0 | 1)]) => {
                host.stop_tob_quake();
            }
            (
                113,
                [
                    TobOperand::Integer(0),
                    TobOperand::Integer(ms),
                    TobOperand::TaggedInteger { tag: 2, value: 1 },
                ],
            ) => {
                let duration = u32::try_from(*ms)
                    .map_err(|_| self.unsupported(position, "invalid message fade duration"))?;
                self.wait = Some(WaitFor::MessageFade {
                    start: host.timers.now(),
                    duration,
                });
                return Ok(Progress::Wait);
            }
            (114, [TobOperand::Integer(0)]) => {
                host.channels
                    .lock()
                    .unwrap()
                    .stop(FIRST_SCENARIO_EFFECT_CHANNEL);
            }
            (
                115,
                [
                    track @ (TobOperand::Integer(_) | TobOperand::Omitted),
                    fade,
                    TobOperand::Integer(repeat),
                ],
            ) => {
                let duration = match fade {
                    TobOperand::Omitted => 0,
                    TobOperand::Integer(value) => u32::try_from(*value)
                        .map_err(|_| self.unsupported(position, "negative music fade"))?,
                    _ => return Err(self.unsupported(position, "music fade operand")),
                };
                play_cue_music(
                    host,
                    effect_parameter(track).unwrap_or(0),
                    duration,
                    *repeat != 0,
                )?;
            }
            (116, [TobOperand::TaggedInteger { tag: 2, value: 1 }]) => {
                self.wait = Some(WaitFor::MusicFade);
                return Ok(Progress::Wait);
            }
            (118, [TobOperand::Bytes(path), slot, TobOperand::Omitted, repeat]) => {
                let slot = match slot {
                    TobOperand::Omitted => 0,
                    TobOperand::Integer(-1) => {
                        let channels = host.channels.lock().unwrap();
                        (1..=3)
                            .find(|slot| !channels.playing(FIRST_SCENARIO_EFFECT_CHANNEL + slot))
                            .unwrap_or(1)
                    }
                    TobOperand::Integer(value) if (0..=3).contains(value) => *value,
                    _ => return Err(self.unsupported(position, "sound effect slot")),
                };
                let repeat = match repeat {
                    TobOperand::Omitted => false,
                    TobOperand::Integer(value) => *value != 0,
                    _ => return Err(self.unsupported(position, "sound effect repeat operand")),
                };
                self.play_cue_effect(host, position, path, slot, repeat, 0)?;
            }
            (
                119,
                [
                    TobOperand::Bytes(path),
                    TobOperand::Integer(ms),
                    TobOperand::Integer(slot @ (0..=3)),
                    TobOperand::Omitted,
                ],
            ) => {
                let duration = u32::try_from(*ms).map_err(|_| {
                    self.unsupported(position, "negative sound effect fade duration")
                })?;
                // The sibling fade-in routine starts the cue as a loop.
                self.play_cue_effect(host, position, path, *slot, true, duration)?;
            }
            (
                120,
                [
                    TobOperand::Integer(ms) | TobOperand::TaggedInteger { tag: 2, value: ms },
                    TobOperand::Integer(slot @ (0..=3))
                    | TobOperand::TaggedInteger {
                        tag: 2,
                        value: slot @ (0..=3),
                    },
                ],
            ) => {
                let duration = u32::try_from(*ms).map_err(|_| {
                    self.unsupported(position, "negative sound effect fade duration")
                })?;
                host.channels
                    .lock()
                    .unwrap()
                    .fade_channel_out(FIRST_SCENARIO_EFFECT_CHANNEL + slot, duration);
            }
            (121, [TobOperand::Omitted]) => {
                host.channels
                    .lock()
                    .unwrap()
                    .stop(FIRST_SCENARIO_EFFECT_CHANNEL);
            }
            (121, [TobOperand::Integer(slot @ (0..=3))]) => {
                host.channels
                    .lock()
                    .unwrap()
                    .stop(FIRST_SCENARIO_EFFECT_CHANNEL + slot);
            }
            (121, [TobOperand::Integer(-1)]) => {
                let mut channels = host.channels.lock().unwrap();
                for slot in 1..=3 {
                    channels.stop(FIRST_SCENARIO_EFFECT_CHANNEL + slot);
                }
            }
            (
                124,
                [
                    TobOperand::Omitted,
                    TobOperand::TaggedInteger { tag: 2, value: 0 },
                    TobOperand::TaggedInteger { tag: 2, value: 1 },
                ],
            ) => {
                if host
                    .channels
                    .lock()
                    .unwrap()
                    .playing(FIRST_SCENARIO_EFFECT_CHANNEL)
                {
                    self.wait = Some(WaitFor::SoundEffect(FIRST_SCENARIO_EFFECT_CHANNEL));
                    return Ok(Progress::Wait);
                }
            }
            (125, [TobOperand::Bytes(voice), TobOperand::Omitted]) => {
                let voice = voice.strip_suffix(&[0]).unwrap_or(voice);
                host.tob_play_voice(Some(voice))?;
            }
            (opcode, _) => return Err(self.unsupported(position, &format!("command {opcode}"))),
        }
        Ok(Progress::Continue)
    }

    fn finish_scene(&mut self, host: &mut Host) -> io::Result<Progress> {
        self.discard_prepared_scene(host);
        if let Some(caller) = self.caller.take() {
            *self = *caller;
            Ok(Progress::Continue)
        } else if host.tob_restore.is_some() {
            Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Lucifen TOB scene ended before the saved line",
            ))
        } else {
            Ok(Progress::End)
        }
    }

    fn load_background(&self, host: &mut Host, position: usize, path: &[u8]) -> io::Result<()> {
        let path = path.strip_suffix(&[0]).unwrap_or(path);
        let path = encoding_rs::SHIFT_JIS
            .decode_without_bom_handling_and_without_replacement(path)
            .ok_or_else(|| self.unsupported(position, "invalid background resource name"))?;
        let image = host.game.assets_mut().read(&path, 64 * 1024 * 1024)?;
        let display = host.graphics.display();
        let bitmap = host.graphics.load(&image)?;
        host.stop_tob_background_motion();
        match host
            .graphics
            .set_background_image(display, bitmap, [0, 0], false)
        {
            Ok(true) => host.reset_tob_backdrop(Some(bitmap)),
            result => {
                host.graphics.free(bitmap);
                result?;
                return Err(self.unsupported(position, "invalid background target"));
            }
        }
        Ok(())
    }

    fn play_cue_effect(
        &self,
        host: &mut Host,
        position: usize,
        path: &[u8],
        slot: i32,
        repeat: bool,
        fade_ms: u32,
    ) -> io::Result<()> {
        if host.tob_restore.is_some() && !repeat {
            return Ok(());
        }
        let path = path.strip_suffix(&[0]).unwrap_or(path);
        let path = encoding_rs::SHIFT_JIS
            .decode_without_bom_handling_and_without_replacement(path)
            .ok_or_else(|| self.unsupported(position, "invalid sound effect resource name"))?;
        let bytes = host.game.assets_mut().read(&path, 64 * 1024 * 1024)?;
        let clip = crate::sound::decode_clip(&bytes, &host.audio_control.stop);
        let mut channels = host.channels.lock().unwrap();
        let channel = FIRST_SCENARIO_EFFECT_CHANNEL + slot;
        if channels.load(channel, clip) != 0 || channels.start_fade(channel, repeat, fade_ms) != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "Lucifen TOB0 sound effect {path} could not be played on channel {channel}"
                ),
            ));
        }
        Ok(())
    }

    fn move_actor(
        &self,
        host: &mut Host,
        position: usize,
        slot: usize,
        path: &str,
        duration: u32,
    ) -> io::Result<()> {
        let actor = &mut host.tob_actors[slot];
        let texture = actor
            .staged
            .or(actor.visible)
            .ok_or_else(|| self.unsupported(position, "character movement without a pose"))?;
        let target = host.graphics.display();
        // The sibling GAMEINIT reserves 2000 and 2006 for the foreground
        // and background positions relative to the five character slots.
        let front = host
            .graphics
            .sprite_move_priorities
            .get_or_insert([2000, 2006])[0];
        let priority = front.saturating_add(1 + slot as i32) as u32;
        if actor.staged.is_some()
            && host
                .graphics
                .attach_layer(target, texture, priority, 0, false, false)
                != 0
        {
            return Err(self.unsupported(position, "invalid character layer"));
        }
        if let Some(motion) = actor.motion.take() {
            host.effects.stop(motion, &mut host.graphics);
        }
        let motion = host.effects.start_sprite(
            texture,
            path,
            duration,
            host.timers.now(),
            &mut host.graphics,
        );
        if motion.is_err() && actor.staged.is_some() {
            host.graphics.remove_layer(target, texture);
        }
        let motion = motion.map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "Lucifen TOB0 scene {} character motion at {position}: {error}",
                    self.name
                ),
            )
        })?;
        actor.motion = (motion != 0).then_some(motion);
        if actor.staged.take().is_some()
            && let Some(old) = actor.visible.replace(texture)
        {
            host.graphics.free_texture(old);
        }
        Ok(())
    }

    fn transition(
        &mut self,
        host: &mut Host,
        position: usize,
        effect: SceneEffect,
    ) -> io::Result<()> {
        self.apply_prepared_scene(host)?;
        if effect.duration == 0 {
            return host.graphics.present_display();
        }
        let display = host.graphics.display();
        let status =
            host.graphics
                .transition_to_current_scene(display, effect, host.timers.now())?;
        if status != 0 {
            return Err(self.unsupported(position, "invalid transition target"));
        }
        Ok(())
    }

    fn transition_rule(
        &mut self,
        host: &mut Host,
        position: usize,
        index: u16,
        duration: u32,
        softness: i32,
    ) -> io::Result<()> {
        let bytes = host
            .game
            .assets_mut()
            .read(&format!("sys/rule{index:03}.elg"), 64 * 1024 * 1024)?;
        let mask = host.graphics.load(&bytes)?;
        let duration = if duration == 0 { 1000 } else { duration };
        let softness = if softness == 0 { 32 } else { softness };
        let result = self.transition(
            host,
            position,
            SceneEffect {
                rule: Some((mask, softness)),
                ..SceneEffect::crossfade(duration)
            },
        );
        host.graphics.free(mask);
        result
    }

    fn jump(&mut self, position: usize, target: i32) -> io::Result<()> {
        self.offset = usize::try_from(target)
            .ok()
            .filter(|offset| self.boundaries.contains(offset))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "Lucifen TOB0 scene {} has an invalid branch at {position}",
                        self.name
                    ),
                )
            })?;
        Ok(())
    }

    fn unsupported(&self, offset: usize, detail: &str) -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "unsupported Lucifen TOB0 {detail} in {} at offset {offset}",
                self.name
            ),
        )
    }
}

impl Host {
    pub(super) fn discard_tob_presentation(&mut self) -> io::Result<()> {
        let Some(scene) = self.tob_execution.take() else {
            return Ok(());
        };
        let mut scene = Some(scene);
        while let Some(mut current) = scene {
            current.discard_prepared_scene(self);
            current.discard_choice(self);
            scene = current.caller.take().map(|caller| *caller);
        }
        self.tob_history = None;
        self.tob_restore = None;
        self.stop_tob_background_motion();
        self.stop_tob_quake();
        self.stop_tob_noise();
        if let Some(particles) = self.tob_particle_effect.take() {
            self.effects.stop(particles, &mut self.graphics);
        }
        for actor in std::mem::take(&mut self.tob_actors) {
            if let Some(motion) = actor.motion {
                self.effects.stop(motion, &mut self.graphics);
            }
            for texture in [actor.visible, actor.staged].into_iter().flatten() {
                self.graphics.free_texture(texture);
            }
        }
        self.discard_tob_message();
        self.tob_play_voice(None)?;
        {
            let mut channels = self.channels.lock().unwrap();
            for channel in FIRST_SCENARIO_EFFECT_CHANNEL..=FIRST_SCENARIO_EFFECT_CHANNEL + 3 {
                channels.unload(channel);
            }
        }
        let display = self.graphics.display();
        self.graphics.finish_transition(display);
        self.discard_tob_backdrop(display)
    }

    fn take_tob_actor_motions(&mut self, slot: &TobOperand<'_>) -> [Option<i32>; 5] {
        std::array::from_fn(|index| {
            if matches!(slot, TobOperand::Integer(selected) if *selected as usize != index) {
                None
            } else {
                self.tob_actors[index].motion.take()
            }
        })
    }

    fn stop_tob_noise(&mut self) {
        if let Some(noise) = self.tob_noise.take() {
            self.effects.stop(noise, &mut self.graphics);
        }
    }

    fn stop_tob_quake(&mut self) {
        if let Some(quake) = self.tob_quake.take() {
            self.effects.stop(quake, &mut self.graphics);
        }
    }

    fn stop_tob_background_motion(&mut self) {
        if let Some(handle) = self.tob_background_motion.take() {
            self.effects.stop(handle, &mut self.graphics);
        }
    }
}

fn plane_flag(operand: &TobOperand<'_>) -> Option<bool> {
    match operand {
        TobOperand::TaggedInteger {
            tag: 2,
            value: flag @ (0 | 1),
        } => Some(*flag != 0),
        _ => backdrop::boolean_operand(operand),
    }
}

fn motion_path(path: &[u8]) -> Result<&str, std::str::Utf8Error> {
    std::str::from_utf8(path.strip_suffix(&[0]).unwrap_or(path))
}

fn effect_decimal(value: &[u8]) -> Option<f64> {
    motion_path(value)
        .ok()?
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())
}

fn decimal_operand(operand: &TobOperand<'_>, default: f64) -> Option<f64> {
    match operand {
        TobOperand::Omitted => Some(default),
        TobOperand::Bytes(value) => effect_decimal(value),
        _ => None,
    }
}

fn effect_parameter(operand: &TobOperand<'_>) -> Option<i32> {
    match operand {
        TobOperand::Integer(value) => Some(*value),
        TobOperand::Omitted => Some(0),
        _ => None,
    }
}

fn scene_transform(effect: i32, a: i32, b: i32, c: i32) -> Option<TransitionTransform> {
    // The sibling function library uses these indices in its effect jump table.
    Some(match effect {
        0 => TransitionTransform::ZoomFlip {
            mode: (a as u8).min(6),
            sampling: b as u8,
        },
        1 => TransitionTransform::Wave {
            mode: a,
            amplitude: b,
            frequency: c,
            border: [[0; 3]; 2],
        },
        2 => TransitionTransform::Mosaic {
            alignment: if (1..=4).contains(&a) { a as u8 } else { 0 },
            size: b.max(1) as u32,
            fit_aspect: c != 0,
        },
        3 => TransitionTransform::RotateAxis { direction: a as u8 },
        4 => TransitionTransform::RotateCenter {
            style: a as u8,
            sampling: b as u8,
        },
        5 => TransitionTransform::AddSubtract { flags: a as u8 },
        6 => TransitionTransform::HorizontalBlur {
            cross: a != 0,
            radius: (b as u8).clamp(1, 127),
        },
        40 if (a, b, c) == (0, 64, 0) => TransitionTransform::HorizontalBlur {
            cross: false,
            radius: 64,
        },
        7 if (0..=3).contains(&a) && (0..=2).contains(&b) => TransitionTransform::Scroll {
            direction: a as u8,
            style: b as u8,
        },
        _ => return None,
    })
}

fn actor_position(
    [width, height]: [i32; 2],
    [x, y]: [i32; 2],
    sprite_width: i32,
    edge: i32,
    outside: bool,
) -> [i32; 2] {
    match (edge, outside) {
        (0, true) => [x, height],
        (1, true) => [-sprite_width, y],
        (2, true) => [width, y],
        (1, false) => [x - width / 4, y],
        (2, false) => [x + width / 4, y],
        _ => [x, y],
    }
}

#[cfg(test)]
#[test]
fn actor_position_uses_bitmap_origin_or_places_the_sprite_outside_the_edge() {
    let viewport = [800, 600];
    let origin = [172, 59];
    let width = 456;
    for (edge, outside, expected) in [
        (0, false, origin),
        (1, false, [-28, 59]),
        (2, false, [372, 59]),
        (0, true, [172, 600]),
        (1, true, [-456, 59]),
        (2, true, [800, 59]),
    ] {
        assert_eq!(
            actor_position(viewport, origin, width, edge, outside),
            expected
        );
    }
}

fn play_cue_music(host: &mut Host, track: i32, fade_ms: u32, repeat: bool) -> io::Result<()> {
    if track == 0 {
        let mut channels = host.channels.lock().unwrap();
        if fade_ms == 0 {
            channels.stop_music();
        } else {
            channels.fade_out_music(fade_ms);
        }
        return Ok(());
    }
    let name = format!("bgm/bgm{track:02}");
    if host.play_music(format!("{name}.ogg"), None, repeat, fade_ms, None)? == 2
        && host.play_music(
            format!("{name}b.ogg"),
            Some(format!("{name}a.ogg")),
            repeat,
            fade_ms,
            None,
        )? == 2
    {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Lucifen TOB0 music cue {track} has no playable track"),
        ));
    }
    Ok(())
}

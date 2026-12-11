use super::TobExecution;
use crate::{
    dialogue::Packet,
    host::{Font, Host, packed_rgb},
    menu::{ScrollSetup, ScrollSkin},
};
use shinki_emu_lucifen_formats::TobOperand;
use std::io;

const SCENARIO_VOICE_CHANNEL: i32 = 6;

#[derive(Default)]
pub(super) struct Draft {
    pub(super) speaker: Option<Vec<u8>>,
    pub(super) voice: Option<Vec<u8>>,
    pub(super) text: Option<Vec<u8>>,
    pub(super) font_size: Option<u16>,
}

#[derive(Clone, Copy)]
pub(super) enum LineStage {
    Numbered(u32),
    Starting(u32),
    Revealing(u32),
}

#[derive(Clone, Copy)]
pub(in crate::host) struct MessageWindow {
    font: i32,
    body: i32,
    name: i32,
}

pub(super) fn optional_string(operand: &TobOperand<'_>) -> Option<Option<Vec<u8>>> {
    match operand {
        TobOperand::Omitted => Some(None),
        TobOperand::Bytes(bytes) => {
            let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
            Some((!bytes.is_empty()).then(|| bytes.to_vec()))
        }
        _ => None,
    }
}

impl TobExecution {
    pub(super) fn poll_line(&mut self, host: &mut Host) -> io::Result<bool> {
        match self.line_stage {
            Some(LineStage::Starting(id)) => {
                let handle = host.tob_text_window()?;
                if let Some(body) = self.line.text.take() {
                    host.menu
                        .set_scroll_font_size(handle, self.line.font_size.take());
                    let seen = host
                        .tob_read_lines
                        .get(&self.name)
                        .is_some_and(|lines| lines.contains(&id));
                    let mut speaker = self.line.speaker.take();
                    if let Some(voice) = &self.line.voice {
                        let speaker = speaker.get_or_insert_with(Vec::new);
                        speaker.push(b'\\');
                        speaker.extend_from_slice(voice);
                    }
                    let mut packet = Packet::from_history([0; 3], speaker, body);
                    packet.previously_seen = seen;
                    let limit = host.application_options.get(1, 5).unwrap_or(0) as usize;
                    host.slot_history.push(&packet, limit)?;
                    host.dialogue.packet = Some(packet);
                }
                if host.display_message_window(handle, true, false)?.is_some() {
                    host.graphics.show_texture(handle, true);
                    let voice = self.line.voice.take();
                    let audible = !host.skip_tob_message();
                    host.tob_play_voice(voice.as_deref().filter(|_| audible))?;
                    self.line_stage = Some(LineStage::Revealing(id));
                }
                Ok(true)
            }
            Some(LineStage::Revealing(id)) => {
                let handle = host.tob_text_window()?;
                let state = host.menu.message_state(handle);
                // The Confirm edge used to reveal text in a presentation tick is
                // consumed in that tick. A new edge is required to turn the page.
                if self.choice.is_some() {
                    if !matches!(state, 3 | 4) || self.poll_choice(host, handle)? {
                        return Ok(true);
                    }
                } else if state != 4
                    && (state != 3 || !(host.message_confirm() || host.skip_tob_message()))
                {
                    return Ok(true);
                }
                host.input.next_tick();
                host.tob_read_lines
                    .entry(self.name.clone())
                    .or_default()
                    .insert(id);
                self.line_stage = None;
                Self::finish_checkpoint_line(host);
                Ok(false)
            }
            _ => Ok(false),
        }
    }
}

impl Host {
    pub(super) fn discard_tob_message(&mut self) {
        if let Some(window) = self.tob_message.take() {
            self.menu.free(window.body, &mut self.graphics);
            self.menu.free(window.name, &mut self.graphics);
            self.fonts.remove(&window.font);
        }
        self.dialogue.clear_message();
    }

    pub(super) fn hide_tob_message(&mut self) {
        self.set_tob_message_visible(false);
    }

    pub(super) fn set_tob_message_visible(&mut self, visible: bool) {
        if let Some(window) = self.tob_message {
            let show_speaker = visible
                && self
                    .dialogue
                    .packet
                    .as_ref()
                    .is_some_and(|packet| packet.speaker_part(1, self.text_encoding).is_some());
            self.graphics.show_texture(window.body, visible);
            self.graphics.show_texture(window.name, show_speaker);
        }
    }

    pub(super) fn set_tob_message_opacity(&mut self, opacity: u8) {
        if let Some(window) = self.tob_message {
            self.graphics.texture_opacity(window.body, opacity);
            self.graphics.texture_opacity(window.name, opacity);
        }
    }

    fn skip_tob_message(&self) -> bool {
        self.skip_key(false)
            && (self.application_options.get(4, 1).unwrap_or(0) == 0
                || self
                    .dialogue
                    .packet
                    .as_ref()
                    .is_some_and(|message| message.previously_seen))
    }

    pub(super) fn tob_play_voice(&mut self, voice: Option<&[u8]>) -> io::Result<()> {
        self.channels.lock().unwrap().stop(SCENARIO_VOICE_CHANNEL);
        if let Some(voice) = voice
            && self.tob_restore.is_none()
            && self.prepare_voice_clip(SCENARIO_VOICE_CHANNEL, voice)? >= 0
        {
            self.channels
                .lock()
                .unwrap()
                .start(SCENARIO_VOICE_CHANNEL, false);
        }
        Ok(())
    }

    fn tob_text_window(&mut self) -> io::Result<i32> {
        if let Some(window) = self.tob_message.take() {
            let display = self.graphics.display();
            if self.graphics.contains_layer(display, window.body)
                && self.graphics.contains_layer(display, window.name)
            {
                self.tob_message = Some(window);
                return Ok(window.body);
            }
            self.menu.free(window.body, &mut self.graphics);
            self.menu.free(window.name, &mut self.graphics);
            self.fonts.remove(&window.font);
        }

        let font = self.graphics.next_surface()?;
        self.fonts.insert(
            font,
            Font {
                family: self
                    .decode_text(self.application_options.font_name())
                    .into_owned(),
                size: 22,
                line_spacing: 2,
                foreground: [255; 3],
                shadow: [0; 3],
                effect: (
                    self.application_options.get(2, 3).unwrap_or_default() as u8,
                    2,
                    2,
                ),
                glyph_capacity: 512,
                gradient: None,
                bold: self.application_options.get(2, 4).unwrap_or(0) != 0,
                italic: false,
                antialias: self.application_options.get(2, 1).unwrap_or(1) != 0,
            },
        );
        let old_overlay = self.menu.select_overlay(true);
        let result = self.create_tob_message_window(font);
        self.menu.select_overlay(old_overlay != 0);
        let window = result.inspect_err(|_| {
            self.fonts.remove(&font);
        })?;
        self.tob_message = Some(window);
        Ok(window.body)
    }

    fn create_tob_message_window(&mut self, font: i32) -> io::Result<MessageWindow> {
        // The sibling ADVINIT positions the text and name panels 134 and
        // 173 pixels above the bottom of the original 800×600 canvas.
        let height = self.system.height as i32;
        let body = self.create_tob_message_control("ms", font, height - 134, true)?;
        let name = match self.create_tob_message_control("nm", font, height - 173, false) {
            Ok(name) => name,
            Err(error) => {
                self.menu.free(body, &mut self.graphics);
                return Err(error);
            }
        };
        self.menu
            .set_scroll_text_padding(body, [28, 13, 16, 34], [2; 4], &mut self.graphics);
        self.menu
            .set_scroll_text_padding(name, [23, 7, 23, 7], [2; 4], &mut self.graphics);
        self.menu.set_scroll_flow(body, [1, 0, 2, 1, 2, 0]);
        self.menu.link_scroll_controls(body, name, 1);
        self.graphics.show_texture(body, false);
        self.graphics.show_texture(name, false);
        Ok(MessageWindow { font, body, name })
    }

    fn create_tob_message_control(
        &mut self,
        prefix: &str,
        font: i32,
        y: i32,
        is_backlog: bool,
    ) -> io::Result<i32> {
        let source = self.tob_ui_skin(&format!("{prefix}_frm_"))?;
        let (mode, color) = self.tob_ui_appearance();
        let skin = source.render(mode, color)?.expect("TOB UI skin has a base");
        let size = [skin.width, skin.height];
        self.menu.create_scroll_control(
            &mut self.graphics,
            ScrollSetup {
                position: [4, y],
                size,
                font,
                priority: 1500,
                is_backlog,
                skin: Some(skin),
                skin_source: source,
            },
        )
    }

    pub(super) fn tob_ui_skin(&mut self, prefix: &str) -> io::Result<ScrollSkin> {
        let mut load = |variant| self.load_scroll_bitmap(&format!("sys/{prefix}{variant}.elg"));
        Ok(ScrollSkin {
            base: Some(load('b')?),
            primary_mask: Some(load('a')?),
            secondary_mask: Some(load('g')?),
        })
    }

    pub(super) fn tob_ui_appearance(&self) -> (bool, [u8; 4]) {
        let mode = self.application_options.get(2, 6).unwrap_or(0) != 0;
        let [r, g, b] = packed_rgb(self.application_options.get(2, 8).unwrap_or(0) as u32);
        let alpha = self.application_options.get(2, 7).unwrap_or(255) as u8;
        (mode, [r, g, b, alpha])
    }
}

use super::{Host, TobExecution};
use crate::effects::HazeTiming;
use shinki_emu_lucifen_formats::TobOperand;
use std::io;

#[derive(Clone, Copy, Default)]
pub(in crate::host) struct Backdrop {
    source: Option<i32>,
    tone: i32,
    mirror_x: bool,
    mirror_y: bool,
    letterbox: bool,
    blur: u32,
    wave: Option<i32>,
}

pub(super) struct Scope {
    source: Option<i32>,
    window: Option<[i32; 4]>,
}

impl TobExecution {
    pub(super) fn begin_backdrop_scope(
        &mut self,
        host: &mut Host,
        next_scene: bool,
    ) -> io::Result<()> {
        if next_scene {
            self.apply_prepared_scene(host)?;
        }
        self.backdrop_scopes.push(Scope {
            source: host.tob_backdrop.source,
            window: host.graphics.background_window(host.graphics.display()),
        });
        Ok(())
    }

    pub(super) fn finish_backdrop_scope(
        &mut self,
        host: &mut Host,
        position: usize,
        commit: bool,
    ) -> io::Result<()> {
        let scope = self.backdrop_scopes.pop().ok_or_else(|| {
            self.unsupported(position, "background scope end without a beginning")
        })?;
        host.stop_tob_background_motion();
        if !commit
            && scope.source == host.tob_backdrop.source
            && let Some(window) = scope.window
        {
            host.graphics
                .set_background_window(host.graphics.display(), window);
        }
        Ok(())
    }
}

pub(super) fn boolean_operand(operand: &TobOperand<'_>) -> Option<bool> {
    match operand {
        TobOperand::Omitted | TobOperand::Integer(0) => Some(false),
        TobOperand::Integer(1) => Some(true),
        _ => None,
    }
}

impl Host {
    pub(super) fn reset_tob_backdrop(&mut self, source: Option<i32>) {
        let previous = std::mem::replace(
            &mut self.tob_backdrop,
            Backdrop {
                source,
                ..Backdrop::default()
            },
        );
        if let Some(bitmap) = previous.source {
            self.graphics.free(bitmap);
        }
        if let Some(wave) = previous.wave {
            self.effects.stop(wave, &mut self.graphics);
        }
    }

    pub(super) fn set_tob_backdrop_appearance(
        &mut self,
        tone: i32,
        mirror_x: bool,
        mirror_y: bool,
        letterbox: bool,
    ) -> io::Result<()> {
        self.update_tob_backdrop(Backdrop {
            tone,
            mirror_x,
            mirror_y,
            letterbox,
            ..self.tob_backdrop
        })
    }

    pub(super) fn set_tob_backdrop_blur(&mut self, blur: u32) -> io::Result<()> {
        self.update_tob_backdrop(Backdrop {
            blur,
            ..self.tob_backdrop
        })
    }

    pub(super) fn start_tob_background_wave(
        &mut self,
        kind: i32,
        amplitude: i32,
        samples: u32,
        timing: HazeTiming,
    ) -> io::Result<()> {
        self.stop_tob_background_wave();
        let target = self.graphics.display();
        let now = self.timers.now();
        let handle = if kind == 0 {
            self.effects.start_raster_wave(
                target,
                amplitude,
                samples,
                timing,
                now,
                &mut self.graphics,
            )?
        } else {
            let spec = if kind == 1 { "(1,0,10)" } else { "(1,0,20)" };
            self.effects
                .start_haze(target, spec, samples, timing, now, &mut self.graphics)?
        };
        self.tob_backdrop.wave = (handle != 0).then_some(handle);
        Ok(())
    }

    pub(super) fn stop_tob_background_wave(&mut self) {
        if let Some(handle) = self.tob_backdrop.wave.take() {
            self.effects.stop(handle, &mut self.graphics);
        }
    }

    fn update_tob_backdrop(&mut self, appearance: Backdrop) -> io::Result<()> {
        let source = appearance
            .source
            .ok_or_else(|| invalid("background filter without an image"))?;
        let bitmap = self.graphics.clone_bitmap(source)?;
        if bitmap == 0 {
            return Err(invalid("background filter source was released"));
        }
        // The sibling's background routine works from the original bitmap for
        // each new filter, then applies tone, blur, matte and mirrors in order.
        if matches!(appearance.tone, 1 | 2) {
            self.graphics.grayscale_bitmap(bitmap, None);
        }
        match appearance.tone {
            2 => {
                self.graphics
                    .adjust_bitmap_colors(bitmap, None, [152, 128, 107], [24, 0, -4]);
            }
            3 => {
                self.graphics.invert_bitmap_colors(bitmap, None, 0);
            }
            4 => {
                self.graphics.set_bitmap_brightness(bitmap, 150, None);
            }
            _ => {}
        }
        if appearance.blur != 0 {
            self.graphics
                .blur_bitmap(bitmap, [appearance.blur; 2], None, false);
        }
        if appearance.letterbox {
            let width = self.system.width as i32;
            let height = self.system.height as i32;
            let bar = height / 8;
            self.graphics
                .fill(bitmap, Some([0, 0, width, bar]), [0, 0, 0, 255]);
            self.graphics.fill(
                bitmap,
                Some([0, height - bar, width, height]),
                [0, 0, 0, 255],
            );
        }
        if appearance.mirror_x {
            self.graphics.flip_bitmap(bitmap, None, true);
        }
        if appearance.mirror_y {
            self.graphics.flip_bitmap(bitmap, None, false);
        }
        let installed = self
            .graphics
            .replace_background_image(self.graphics.display(), bitmap);
        self.graphics.free(bitmap);
        if !installed {
            return Err(invalid("background filter target was released"));
        }
        self.tob_backdrop = appearance;
        Ok(())
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

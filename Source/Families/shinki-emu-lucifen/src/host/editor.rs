use super::{Host, NativeCall, Word, packed_rgb};
use std::io;

pub(super) struct Editor {
    bitmap: i32,
    font: i32,
    text: String,
}

impl Host {
    pub(super) fn open_editor(&mut self, call: NativeCall) -> io::Result<i32> {
        let position = [self.arg(call, 0)?.integer()?, self.arg(call, 1)?.integer()?];
        let font = self.arg(call, 2)?.integer()?;
        let inset = self.arg(call, 3)?.integer()?.clamp(0, 32);
        let width = self.arg(call, 4)?.integer()?;
        let Some(height) = self
            .fonts
            .get(&font)
            .map(|font| i32::from(font.size) + 2 * inset)
        else {
            return Ok(0);
        };
        if width <= 0 || height <= 0 {
            return Ok(0);
        }
        let blend = self.arg(call, 5)?.integer()?;
        let bitmap = self.graphics.create(width as u32, height as u32)?;
        let button = self.menu.create_direct_button(
            crate::menu::DirectButton {
                atlas: bitmap,
                owns_atlas: true,
                position,
                frames: 1,
                vertical_frames: false,
                kind: 0,
                blend: if blend == 0xffff { 2 } else { blend as u8 },
                priority: if blend == 0xffff {
                    0
                } else {
                    self.arg(call, 8)?.integer()? as u32
                },
            },
            &mut self.graphics,
        );
        if !matches!(button, Ok(id) if id > 0) {
            self.graphics.free(bitmap);
            return button;
        }
        let id = button?;
        self.editors.insert(
            id,
            Editor {
                bitmap,
                font,
                text: String::new(),
            },
        );
        self.redraw_editor(id)?;
        Ok(id)
    }

    pub(super) fn set_editor_text(&mut self, id: i32, value: Word) -> io::Result<i32> {
        let text = match value {
            Word::Integer(0) => String::new(),
            value => {
                let bytes = self.game.vm().text(value.address()?)?;
                self.decode_text(&bytes).into_owned()
            }
        };
        self.editors.get_mut(&id).unwrap().text = text;
        self.redraw_editor(id)?;
        Ok(0)
    }

    pub(super) fn editor_text(&mut self, id: i32) -> Word {
        let editor = &self.editors[&id];
        let (bytes, _, _) = self.text_encoding.encode(&editor.text);
        self.game.vm_mut().host_text(0x1000_0000, &bytes)
    }

    pub(super) fn update_editor(&mut self) -> io::Result<()> {
        self.editors.retain(|id, _| self.menu.has_button(*id));
        if !self.editing_enabled || self.editors.is_empty() {
            return Ok(());
        }
        let focused = self.menu.focused_control();
        let id = if self.editors.contains_key(&focused) {
            focused
        } else if self.editors.len() == 1 {
            *self.editors.keys().next().unwrap()
        } else {
            return Ok(());
        };
        let Some(editor) = self.editors.get_mut(&id) else {
            return Ok(());
        };
        let mut changed = self.input.key(0x0e, true) && editor.text.pop().is_some();
        for ch in self.input.take_text().chars().filter(|ch| !ch.is_control()) {
            let mut candidate = editor.text.clone();
            candidate.push(ch);
            let (encoded, _, failed) = self.text_encoding.encode(&candidate);
            if !failed && encoded.len() <= 139 {
                editor.text = candidate;
                changed = true;
            }
        }
        if changed {
            self.redraw_editor(id)?;
        }
        Ok(())
    }

    fn redraw_editor(&mut self, id: i32) -> io::Result<()> {
        let editor = &self.editors[&id];
        let bitmap = editor.bitmap;
        let font = editor.font;
        let text = editor.text.clone();
        let [r, g, b] = packed_rgb(self.editor_appearance[1]);
        self.graphics
            .fill(bitmap, None, [r, g, b, self.editor_appearance[0] as u8]);
        self.draw_surface_text(bitmap, 4, 3, font, text, 0)?;
        Ok(())
    }
}

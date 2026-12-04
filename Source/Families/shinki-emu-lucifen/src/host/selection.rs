use super::{Host, NativeCall, Text, Word, packed_rgb};
use std::{io, sync::Arc};

impl Host {
    pub(super) fn open_selection_button(&mut self, call: NativeCall) -> io::Result<i32> {
        let position = [self.arg(call, 0)?.integer()?, self.arg(call, 1)?.integer()?];
        let atlas = self.arg(call, 2)?.integer()?;
        let mode = self.arg(call, 3)?.integer()? as u8;
        let Some(&frames) = [6, 4, 4, 3].get(usize::from(mode)) else {
            return Ok(0);
        };
        let (disabled, blend, priority) = if self.arg(call, 4)?.integer()? == 0xffff {
            (false, 2, 0)
        } else {
            (
                self.arg(call, 4)?.integer()? != 0,
                self.arg(call, 6)?.integer()? as u8,
                self.arg(call, 7)?.integer()? as u32,
            )
        };
        self.menu.create_direct_button(
            crate::menu::DirectButton {
                atlas,
                owns_atlas: false,
                position,
                frames: frames + 2 * u8::from(disabled),
                vertical_frames: false,
                kind: 4 + mode,
                blend,
                priority,
            },
            &mut self.graphics,
        )
    }

    pub(super) fn open_slider(&mut self, call: NativeCall) -> io::Result<i32> {
        let position = [self.arg(call, 0)?.integer()?, self.arg(call, 1)?.integer()?];
        let vertical_track = self.arg(call, 2)?.integer()? != 0;
        let name = self.resource_name(call, 4)?;
        let defaults =
            self.arg(call, 5)?.integer()? == 0xffff || self.arg(call, 12)?.integer()? == 0xffff;
        let (press, disabled, blend, key, priority) = if defaults {
            (true, false, 2, [-1; 2], 0)
        } else {
            (
                self.arg(call, 13)?.integer()? != 0,
                self.arg(call, 12)?.integer()? != 0,
                self.arg(call, 14)?.integer()? as u8,
                [
                    self.arg(call, 15)?.integer()?,
                    self.arg(call, 16)?.integer()?,
                ],
                self.arg(call, 17)?.integer()? as u32,
            )
        };
        let bytes = match self.game.assets_mut().read(&name, 64 * 1024 * 1024) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        let atlas = self.graphics.load(&bytes)?;
        self.graphics.button_color_key(atlas, key);
        let result = self.menu.create_direct_button(
            crate::menu::DirectButton {
                atlas,
                owns_atlas: true,
                position,
                frames: 2 + u8::from(press) + u8::from(disabled),
                vertical_frames: !vertical_track,
                kind: if press { 1 } else { 3 },
                blend,
                priority,
            },
            &mut self.graphics,
        );
        if !matches!(result, Ok(id) if id > 0) {
            self.graphics.free(atlas);
        }
        let id = result?;
        if id > 0
            && !defaults
            && self.arg(call, 10)? != Word::Integer(0)
            && self.arg(call, 11)? != Word::Integer(0)
        {
            let before = match self.open_slider_arrow(call, 10, position, priority) {
                Ok(before) => before,
                Err(error) => {
                    self.menu.free(id, &mut self.graphics);
                    return Err(error);
                }
            };
            match self.open_slider_arrow(call, 11, position, priority) {
                Ok(after) => self.menu.set_slider_arrows(id, [before, after]),
                Err(error) => {
                    self.graphics.free_texture(before);
                    self.menu.free(id, &mut self.graphics);
                    return Err(error);
                }
            }
        }
        Ok(id)
    }

    fn open_slider_arrow(
        &mut self,
        call: NativeCall,
        index: usize,
        position: [i32; 2],
        priority: u32,
    ) -> io::Result<i32> {
        let name = self.resource_name(call, index)?;
        let frames = self.arg(call, index - 5)?.integer()?.max(1) as u32;
        let bytes = self.game.assets_mut().read(&name, 32 * 1024 * 1024)?;
        let image = self.graphics.load(&bytes)?;
        let result =
            self.menu
                .create_slider_arrow(image, frames, position, priority, &mut self.graphics);
        self.graphics.free(image);
        result
    }

    pub(super) fn open_selection_list(&mut self, call: NativeCall) -> io::Result<i32> {
        let position = [self.arg(call, 0)?.integer()?, self.arg(call, 1)?.integer()?];
        let font = self.arg(call, 2)?.integer()?;
        let Some(row_height) = self.fonts.get(&font).map(|font| i32::from(font.size)) else {
            return Ok(0);
        };
        let height = self.arg(call, 3)?.integer()?;
        let width = self.arg(call, 4)?.integer()?;
        let compact = self.arg(call, 11)?.integer()? == 0xffff;
        let gap = if compact {
            3
        } else {
            self.arg(call, 13)?.integer()?
        };
        if !(0..=4096).contains(&gap) || width <= 0 || height == 0 {
            return Ok(0);
        }
        let height = if height < 0 {
            height.saturating_abs().saturating_mul(row_height + gap) - gap
        } else {
            height
        };
        let Some(scroll_bar) = self.load_selection_art(call, 5)? else {
            return Ok(0);
        };
        let checks = if compact {
            None
        } else {
            self.load_selection_art(call, 12)?
        };
        let width =
            width.saturating_add(checks.as_ref().map_or(0, |image| (image.width / 4) as i32));
        let priority = if compact {
            0
        } else {
            self.arg(call, 14)?.integer()? as u32
        };
        let bitmap = self.graphics.create(width as u32, height as u32)?;
        let result = self.menu.create_direct_button(
            crate::menu::DirectButton {
                atlas: bitmap,
                owns_atlas: true,
                position,
                frames: 1,
                vertical_frames: false,
                kind: 0,
                blend: 2,
                priority,
            },
            &mut self.graphics,
        );
        if !matches!(result, Ok(id) if id > 0) {
            self.graphics.free(bitmap);
            return result;
        }
        let handle = result?;
        self.menu.set_selection_list(
            handle,
            crate::menu::SelectionList {
                bitmap,
                font,
                size: [width, height],
                row_height,
                gap,
                colors: self.selection_colors,
                checks,
                scroll_bar,
                rows: Vec::new(),
                index: None,
                first: 0,
                dirty: true,
            },
        );
        Ok(handle)
    }

    fn load_selection_art(
        &mut self,
        call: NativeCall,
        arg: usize,
    ) -> io::Result<Option<Arc<crate::Surface>>> {
        if self.arg(call, arg)? == Word::Integer(0) {
            return Ok(None);
        }
        let name = self.resource_name(call, arg)?;
        let bytes = self.game.assets_mut().read(&name, 64 * 1024 * 1024)?;
        let id = self.graphics.load(&bytes)?;
        let image = Arc::clone(self.graphics.surface(id)?);
        self.graphics.free(id);
        Ok(Some(image))
    }

    pub(super) fn update_selection_list(&mut self, call: NativeCall) -> io::Result<i32> {
        let handle = self.arg(call, 0)?.integer()?;
        let value = self.arg(call, 1)?;
        match call.function {
            748 => {
                let (label, alternate) = (value, self.arg(call, 2)?);
                let checked = self.arg(call, 3)?.integer()? != 0;
                let label = if label == Word::Integer(0) {
                    alternate
                } else {
                    label
                };
                let text = match label {
                    Word::Integer(0) => None,
                    word => {
                        let bytes = self.game.vm().text(word.address()?)?;
                        Some(self.decode_text(&bytes).into_owned())
                    }
                };
                let Some(list) = self.menu.selection_list(handle) else {
                    return Ok(-1);
                };
                if let Some(text) = text {
                    if list.rows.len() >= 4096 {
                        return Ok(1);
                    }
                    list.rows.push(crate::menu::SelectionRow { text, checked });
                    list.dirty = true;
                }
                Ok(0)
            }
            749 => {
                if self.menu.selection_list(handle).is_none() {
                    return Ok(0);
                }
                self.draw_selection_list(handle)?;
                Ok(1)
            }
            750 => {
                let index = value.integer()? as usize;
                let checked = self.arg(call, 2)?.integer()? != 0;
                let Some(list) = self.menu.selection_list(handle) else {
                    return Ok(-1);
                };
                let Some(row) = list.rows.get_mut(index) else {
                    return Ok(2);
                };
                row.checked = checked;
                list.dirty = true;
                Ok(0)
            }
            751 => Ok(i32::from(
                self.menu
                    .selection_list(handle)
                    .and_then(|list| {
                        value
                            .integer()
                            .ok()
                            .and_then(|index| list.rows.get(index as usize))
                    })
                    .is_some_and(|row| row.checked),
            )),
            _ => unreachable!("checked Lucifen selection-list call"),
        }
    }

    pub(super) fn draw_selection_list(&mut self, handle: i32) -> io::Result<()> {
        let Some(list) = self.menu.selection_list(handle) else {
            return Ok(());
        };
        let Some(font) = self.fonts.get(&list.font) else {
            return Ok(());
        };
        if self.text.is_none() {
            self.text = Some(Text::open(self.text_encoding == encoding_rs::GBK)?);
        }
        let engine = self.text.as_ref().unwrap();
        let [width, height] = list.size;
        let color = |value: u32| {
            let [r, g, b] = packed_rgb(value);
            [r, g, b, (value >> 24) as u8]
        };
        let bitmap = list.bitmap;
        self.graphics.fill(bitmap, None, color(list.colors[0]));
        let count = list.visible_rows();
        let check_width = list
            .checks
            .as_ref()
            .map_or(0, |image| (image.width / 4) as i32);
        let scrollbar_width = if list.rows.len() > count {
            (list.scroll_bar.width / 3) as i32
        } else {
            0
        };
        for (offset, row) in list.rows.iter().skip(list.first).take(count).enumerate() {
            let y = offset as i32 * (list.row_height + list.gap);
            if list.index == Some(list.first + offset) {
                self.graphics.fill(
                    bitmap,
                    Some([check_width, y, width, y + list.row_height]),
                    color(list.colors[2]),
                );
            }
            if let Some(checks) = &list.checks {
                let x = i64::from(check_width) * if row.checked { 2 } else { 0 };
                self.graphics.stamp_bitmap(
                    crate::graphics::BitmapTarget::Surface(bitmap),
                    checks,
                    [x, 0, x + i64::from(check_width), i64::from(checks.height)],
                    [0, y + (list.row_height - checks.height as i32) / 2],
                    true,
                );
            }
            let x = check_width + 2;
            let layout = engine.shape(
                font,
                row.text.clone(),
                (width - x - scrollbar_width).max(1) as u32,
            )?;
            let raster = engine.rasterize(layout, [x, y], [0, 0])?;
            self.graphics.draw_glyphs(bitmap, font, &raster)?;
        }
        if scrollbar_width > 0 {
            let thumb = (list.scroll_bar.height as i32).min(height);
            let travel = (height - thumb).max(0) as usize;
            let y = travel * list.first / (list.rows.len() - count);
            self.graphics.stamp_bitmap(
                crate::graphics::BitmapTarget::Surface(bitmap),
                &list.scroll_bar,
                [0, 0, i64::from(scrollbar_width), i64::from(thumb)],
                [width - scrollbar_width, y as i32],
                true,
            );
        }
        list.dirty = false;
        Ok(())
    }
}

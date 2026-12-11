use super::{Font, Host, NativeCall, Text, Word};
use crate::app::NativeLayout;
use std::{io, sync::Arc};

type PromptButtons = (&'static [&'static str], &'static [i32]);

fn yes_no(chinese: bool) -> PromptButtons {
    let labels: &[_] = if chinese {
        &["是", "否"]
    } else {
        &["はい", "いいえ"]
    };
    (labels, &[1, 0])
}

fn message_buttons(
    layout: NativeLayout,
    function: u32,
    mode: Word,
    chinese: bool,
) -> PromptButtons {
    match function {
        785 => (&["OK"], &[0]),
        787 if chinese => (&["重试", "取消"], &[1, 0]),
        787 => (&["再試行", "キャンセル"], &[1, 0]),
        // Prelude's native 760 uses mode 1 for yes/no confirmations.
        788 if layout == NativeLayout::Earlier && mode == Word::Integer(1) => yes_no(chinese),
        _ => (&["OK"], &[1]),
    }
}

pub(super) struct Dialog {
    controls: Vec<[i32; 4]>,
    result: Vec<i32>,
}

impl Host {
    pub(super) fn start_system_prompt(&mut self, call: NativeCall) -> io::Result<Option<i32>> {
        let text = self.message_text(call, 2)?;
        if text.is_empty() {
            return Ok(Some(0));
        }
        let buttons: PromptButtons = match self.arg(call, 1)?.integer()? {
            128 => (&["OK"], &[0]),
            1 => yes_no(self.text_encoding == encoding_rs::GBK),
            mode => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("unsupported Lucifen system prompt mode {mode}"),
                ));
            }
        };
        self.show_prompt("", &text, buttons)
    }

    pub(super) fn start_message(&mut self, call: NativeCall) -> io::Result<Option<i32>> {
        let text = self.message_text(call, if call.function == 788 { 2 } else { 1 })?;
        if text.is_empty() {
            return Ok(Some(0));
        }
        let caption = if call.function == 788 {
            String::new()
        } else {
            self.message_text(call, 0)?
        };
        let layout = self.bootstrap.layout;
        let mode = if call.function == 788 && layout == NativeLayout::Earlier {
            self.arg(call, 0)?
        } else {
            Word::Integer(0)
        };
        let buttons = message_buttons(
            layout,
            call.function,
            mode,
            self.text_encoding == encoding_rs::GBK,
        );
        self.show_prompt(&caption, &text, buttons)
    }

    fn show_prompt(
        &mut self,
        caption: &str,
        text: &str,
        (labels, answers): PromptButtons,
    ) -> io::Result<Option<i32>> {
        if self.options[0] == 0
            && let Some(window) = &mut self.window
            && let Some((index, _)) = window.modal(caption, text, labels, None)?
        {
            return Ok(Some(answers.get(index).copied().unwrap_or(0)));
        }
        self.draw_message(caption, text, labels, answers.to_vec())?;
        Ok(None)
    }

    fn message_text(&self, call: NativeCall, arg: usize) -> io::Result<String> {
        match self.arg(call, arg)? {
            Word::Integer(0) => Ok(String::new()),
            text => {
                let bytes = self.game.vm().text(text.address()?)?;
                Ok(self.decode_text(&bytes).into_owned())
            }
        }
    }

    pub(super) fn draw_message(
        &mut self,
        caption: &str,
        message: &str,
        labels: &[&str],
        result: Vec<i32>,
    ) -> io::Result<()> {
        let width = self.system.width as i32;
        let height = self.system.height as i32;
        let panel_width = (width * 4 / 5).max(1);
        let panel_height = if labels.len() > 8 {
            height * 4 / 5
        } else {
            height / 2
        }
        .max(1);
        let x = (width - panel_width) / 2;
        let y = (height - panel_height) / 2;
        let vertical = labels.len() > 2;
        let button_height = if vertical {
            (panel_height.saturating_sub(64) / labels.len() as i32 - 5).max(1)
        } else {
            (panel_height / 5).max(1)
        };
        let button_width = if vertical {
            panel_width.saturating_sub(32).max(1)
        } else {
            (panel_width / (labels.len() as i32 + 2)).max(1)
        };
        let font = Font {
            family: String::new(),
            size: ((panel_height / 11).min(button_height - 4).clamp(10, 24)) as u16,
            line_spacing: 4,
            foreground: [239, 243, 251],
            shadow: [0; 3],
            effect: (0, 0, 0),
            glyph_capacity: 512,
            gradient: None,
            bold: false,
            italic: false,
            antialias: true,
        };
        if self.text.is_none() {
            self.text = Some(Text::open(self.text_encoding == encoding_rs::GBK)?);
        }
        let engine = self.text.as_ref().unwrap();
        let panel = self
            .graphics
            .create(panel_width as u32, panel_height as u32)?;
        let image = (|| {
            self.graphics.fill(panel, None, [28, 33, 45, 252]);
            let paint = |label: &str,
                         at: [i32; 2],
                         limit: i32,
                         graphics: &mut crate::Graphics|
             -> io::Result<()> {
                if !label.is_empty() {
                    let layout = engine.shape(&font, label.to_owned(), limit.max(1) as u32)?;
                    let raster = engine.rasterize(layout, at, [0, 0])?;
                    graphics.draw_glyphs(panel, &font, &raster)?;
                }
                Ok(())
            };
            paint(caption, [16, 16], panel_width - 32, &mut self.graphics)?;
            let body_y = if caption.is_empty() {
                16
            } else {
                i32::from(font.size) + 28
            };
            paint(message, [16, body_y], panel_width - 32, &mut self.graphics)?;
            let mut controls = Vec::new();
            for (index, label) in labels.iter().enumerate() {
                let (left, top) = if vertical {
                    (16, 56 + index as i32 * (button_height + 5))
                } else {
                    (
                        (panel_width
                            - button_width * labels.len() as i32
                            - 8 * (labels.len() as i32 - 1))
                            / 2
                            + index as i32 * (button_width + 8),
                        (panel_height - button_height - 16).max(0),
                    )
                };
                self.graphics.fill(
                    panel,
                    Some([left, top, left + button_width, top + button_height]),
                    if index == 0 {
                        [44, 100, 177, 255]
                    } else {
                        [65, 76, 96, 255]
                    },
                );
                paint(
                    label,
                    [
                        left + 8,
                        top + (button_height - i32::from(font.size)).max(0) / 2,
                    ],
                    button_width - 12,
                    &mut self.graphics,
                )?;
                controls.push([
                    x + left,
                    y + top,
                    x + left + button_width,
                    y + top + button_height,
                ]);
            }
            Ok::<_, io::Error>((Arc::clone(self.graphics.surface(panel)?), controls))
        })();
        self.graphics.free(panel);
        let (image, controls) = image?;
        if self.options[0] != 0
            && let Some(&[left, top, right, bottom]) = controls.first()
        {
            self.move_pointer([left.midpoint(right), top.midpoint(bottom)]);
        }
        self.dialog = Some(Dialog { controls, result });
        self.graphics.show_dialog_frame(image, [x, y]);
        self.input.next_tick();
        self.graphics.present_display()?;
        Ok(())
    }

    pub(super) fn poll_message(&mut self) -> io::Result<Option<i32>> {
        let Some(dialog) = &self.dialog else {
            return Ok(None);
        };
        let (_, release) = self.input.take_primary_edges();
        let answer = if self.input.action(4, true) != 0 {
            Some(0)
        } else if self.input.action(5, true) != 0 {
            Some(dialog.controls.len().saturating_sub(1))
        } else if let Some([x, y]) = release {
            dialog
                .controls
                .iter()
                .position(|&[l, t, r, b]| (l..r).contains(&x) && (t..b).contains(&y))
        } else {
            None
        };
        self.input.next_tick();
        if let Some(index) = answer {
            let result = dialog.result[index];
            self.dialog = None;
            self.graphics.hide_dialog_frame();
            return Ok(Some(result));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prelude_confirmation_has_a_negative_answer_without_changing_notices() {
        assert_eq!(
            message_buttons(NativeLayout::Earlier, 788, Word::Integer(1), false),
            (&["はい", "いいえ"][..], &[1, 0][..])
        );
        assert_eq!(
            message_buttons(NativeLayout::Earlier, 788, Word::Integer(0), false),
            (&["OK"][..], &[1][..])
        );
        assert_eq!(
            message_buttons(NativeLayout::Standard, 788, Word::Integer(1), false),
            (&["OK"][..], &[1][..])
        );
    }
}

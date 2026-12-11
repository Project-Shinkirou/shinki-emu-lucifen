use super::{TobExecution, message::optional_string};
use crate::{host::Host, menu::ChoiceSkin};
use shinki_emu_lucifen_formats::TobOperand;
use std::io;

// TOB branch predicates immediately after a choice read this SOB1 variable.
const CHOICE_INDEX_VARIABLE: u32 = 285;

#[derive(Default)]
pub(super) struct Draft {
    prompt: Option<u32>,
    number: Option<u32>,
    options: Vec<(i32, Vec<u8>)>,
    active: Option<ChoiceWindow>,
}

struct ChoiceWindow {
    list: i32,
    routing_saved: bool,
}

impl Draft {
    pub(super) fn number(&mut self, id: u32) -> io::Result<()> {
        let number = if self.options.is_empty() {
            &mut self.prompt
        } else {
            &mut self.number
        };
        if number.replace(id).is_some() {
            return Err(invalid("duplicate TOB choice line number"));
        }
        Ok(())
    }

    pub(super) fn set_options(&mut self, entries: &[TobOperand<'_>]) -> io::Result<()> {
        if self.prompt.is_none() || !self.options.is_empty() {
            return Err(invalid("misplaced TOB choice options"));
        }
        for (index, entry) in entries.iter().enumerate() {
            if let Some(text) =
                optional_string(entry).ok_or_else(|| invalid("invalid TOB choice option"))?
            {
                self.options.push((index as i32, text));
            }
        }
        if self.options.is_empty() {
            return Err(invalid("empty TOB choice options"));
        }
        Ok(())
    }

    pub(super) fn ready(&self) -> Option<u32> {
        self.number.and(self.prompt)
    }
}

impl TobExecution {
    pub(super) fn poll_choice(&mut self, host: &mut Host, message: i32) -> io::Result<bool> {
        let draft = self.choice.as_mut().expect("active choice exists");
        if draft.active.is_none() {
            draft.active = Some(host.create_tob_choice_window(message, &draft.options)?);
            return Ok(true);
        }

        host.menu.update(
            &mut host.input,
            &mut host.graphics,
            &mut host.dialogue.choices_read,
        )?;
        let selected = host.menu.take_command();
        if !draft.options.iter().any(|(index, _)| *index == selected) {
            return Ok(true);
        }
        let number = draft.number.expect("choice has passed its line marker");
        host.game
            .vm_mut()
            .set_tob_variable(CHOICE_INDEX_VARIABLE, selected)?;
        self.record_choice(host, selected);
        host.tob_read_lines
            .entry(self.name.clone())
            .or_default()
            .insert(number);

        self.discard_choice(host);
        Ok(false)
    }

    pub(super) fn discard_choice(&mut self, host: &mut Host) {
        if let Some(window) = self.choice.take().and_then(|choice| choice.active) {
            host.menu.free(window.list, &mut host.graphics);
            if window.routing_saved {
                host.menu.pop_routing();
            }
        }
    }

    pub(super) fn apply_replayed_choice(&mut self, host: &mut Host, index: i32) -> io::Result<()> {
        let draft = self
            .choice
            .take()
            .ok_or_else(|| invalid("missing TOB replay choice"))?;
        if draft.active.is_some() || !draft.options.iter().any(|(choice, _)| *choice == index) {
            return Err(invalid("invalid TOB replay choice"));
        }
        host.game
            .vm_mut()
            .set_tob_variable(CHOICE_INDEX_VARIABLE, index)
    }
}

impl Host {
    fn create_tob_choice_window(
        &mut self,
        message: i32,
        options: &[(i32, Vec<u8>)],
    ) -> io::Result<ChoiceWindow> {
        let font = self
            .menu
            .scroll_font(message)
            .ok_or_else(|| invalid("missing TOB choice font"))?;
        let source = self.tob_ui_skin("sel01")?;
        let (mode, color) = self.tob_ui_appearance();
        let bitmap = source
            .render(mode, color)?
            .expect("TOB choice skin has a base");
        let old_overlay = self.menu.select_overlay(true);
        let list = self
            .menu
            .create_text_list(&mut self.graphics, [38, 220], [0; 3], font, 1500);
        self.menu.select_overlay(old_overlay != 0);
        let list = list?;
        let result = (|| {
            let style = self
                .menu
                .text_lists
                .get_mut(&list)
                .expect("new TOB text list");
            style.background = color;
            style.highlight = (1, 0x800000aa);
            if self.menu.set_choice_skin(
                list,
                ChoiceSkin {
                    bitmap,
                    frames: 1,
                    disabled_frame: false,
                    source,
                },
            ) != 0
            {
                return Err(invalid("invalid TOB choice skin"));
            }
            for (index, text) in options {
                let text = self.decode_text(text).into_owned();
                if self.draw_text_list_row(list, text, false, Some(*index))? != 0 {
                    return Err(invalid("could not draw a TOB choice row"));
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            self.menu.free(list, &mut self.graphics);
            return Err(error);
        }
        let routing_saved = self.menu.push_routing() == 0;
        if self.menu.attach_input(list, -1) != 0 {
            self.menu.free(list, &mut self.graphics);
            if routing_saved {
                self.menu.pop_routing();
            }
            return Err(invalid("could not route TOB choice input"));
        }
        Ok(ChoiceWindow {
            list,
            routing_saved,
        })
    }
}

fn invalid(detail: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, detail)
}

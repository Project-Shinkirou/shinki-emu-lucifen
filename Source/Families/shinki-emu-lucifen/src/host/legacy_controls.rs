use super::{Host, NativeCall, Step, Word};
use crate::{Address, app::NativeLayout};
use std::io;

/// The AfterStory launcher receives six live script variables and a scene
/// surface. The scripts still own the commands and load their UI sound clips.
#[derive(Default)]
pub(super) struct LegacyControls {
    variables: [Option<Address>; 6],
    surface: Option<i32>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum StorySource {
    Prelude,
    AfterStory,
}

#[derive(Clone, Copy)]
pub(crate) enum StoryAction {
    Save,
    Load,
    ReturnToTitle,
    Quit,
}

impl StoryAction {
    pub(crate) const fn bit(self) -> u8 {
        1 << self as u8
    }
}

pub(super) struct StoryMenu {
    source: StorySource,
    panel: StoryPanel,
}

enum StoryPanel {
    Actions,
    ReturnToTitle,
    Quit,
}

impl LegacyControls {
    pub(super) fn active(&self) -> bool {
        self.surface.is_some()
    }
}

impl Host {
    pub(super) fn prelude_story_visible(&self) -> bool {
        self.bootstrap.layout == NativeLayout::Earlier
            && self.dialogue.packet.is_some()
            && self.menu.has_visible_message(&self.graphics)
    }

    pub(super) fn tob_story_active(&self) -> bool {
        !self.game.vm().tob_statement_running()
            && self.tob_execution.is_some()
            && self.tob_restore.is_none()
    }

    fn session_story_source(&self) -> Option<StorySource> {
        if self.dialog.is_some() || self.movie.is_some() {
            return None;
        }
        if self.prelude_story_visible() {
            return Some(StorySource::Prelude);
        }
        if self.bootstrap.layout == NativeLayout::Later && self.tob_story_active() {
            return Some(StorySource::AfterStory);
        }
        None
    }

    pub(super) fn can_save_story(&self, source: StorySource) -> bool {
        match source {
            StorySource::Prelude => {
                // MAIN resumes the script named by E59. The opening theatre
                // has no resume target, so a slot made there cannot be read.
                let vm = self.game.vm();
                vm.read(Address::Engine(0x59))
                    .and_then(Word::address)
                    .and_then(|address| vm.text(address))
                    .is_ok_and(|name| !name.is_empty())
            }
            StorySource::AfterStory => self
                .tob_history
                .as_ref()
                .is_some_and(super::tob::TobHistory::can_save),
        }
    }

    pub(crate) fn session_actions_available(&self) -> u8 {
        let Some(source) = self.session_story_source() else {
            return 0;
        };
        let mut actions =
            StoryAction::Load.bit() | StoryAction::ReturnToTitle.bit() | StoryAction::Quit.bit();
        if self.can_save_story(source) {
            actions |= StoryAction::Save.bit();
        }
        actions
    }

    pub(crate) fn open_session_action(&mut self, action: StoryAction) -> io::Result<()> {
        if let Some(source) = self.session_story_source()
            && (!matches!(action, StoryAction::Save) || self.can_save_story(source))
        {
            self.open_story_action(source, action)?;
        }
        Ok(())
    }

    pub(super) fn advance_legacy_controls(&mut self, call: NativeCall) -> io::Result<Option<Step>> {
        let result = match call.function {
            58 => {
                let selector = self.arg(call, 0)?.integer()?;
                if selector == 5 {
                    return self.open_tob_scene(call).map(Some);
                }
                if self.skip_legacy_system_ui && matches!(selector, 0 | 1 | 2 | 4 | 6 | 7 | 9) {
                    0
                } else {
                    let Some(result) = self.legacy_control(call, selector)? else {
                        return Ok(Some(Step::Yield));
                    };
                    result
                }
            }
            791 if self.skip_legacy_system_ui => 0,
            791 => self.attach_legacy_controls(call)?,
            793 if self.arg(call, 0)? == Word::Integer(0)
                && matches!(self.arg(call, 1)?, Word::Address(_)) =>
            {
                return self.open_tob_scene(call).map(Some);
            }
            793 if self.arg(call, 0)? == Word::Integer(-1) => {
                // MAIN asks the launcher to resume the slot it just reapplied.
                // Keep this call parked until the restored scene ends.
                if self.start_tob_restore()? {
                    return Ok(Some(Step::BudgetExhausted));
                }
                0
            }
            793 if self.skip_legacy_system_ui => 0,
            794 if self.skip_legacy_system_ui => 0,
            794 => self.register_legacy_variable(call)?,
            _ => return Ok(None),
        };
        self.game.vm_mut().complete_call(Word::Integer(result))?;
        Ok(Some(Step::BudgetExhausted))
    }

    fn legacy_control(&mut self, call: NativeCall, selector: i32) -> io::Result<Option<i32>> {
        match selector {
            // The scripts draw their own menus when the optional launcher
            // presentation is absent and no auxiliary object is busy.
            0 | 1 | 2 | 4 => Ok(Some(0)),
            6 => {
                if let Word::Address(output) = self.arg(call, 3)? {
                    self.game.vm_mut().write(output, Word::Integer(0))?;
                }
                Ok(Some(0))
            }
            // The TOB unlock notices use acknowledgement mode and are already
            // acknowledged at a restored dialogue checkpoint.
            7 if self.tob_restore.is_some() && self.arg(call, 1)?.integer()? == 128 => Ok(Some(0)),
            7 => self.start_system_prompt(call),
            8 => {
                self.graphics.hide_dialog_frame();
                self.input.next_tick();
                Ok(Some(0))
            }
            // The script has a separate path for an absent launcher transition.
            9 if matches!(self.arg(call, 1)?.integer()?, 0 | 1 | 3) => Ok(Some(0)),
            _ => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("unsupported Lucifen system control selector {selector}"),
            )),
        }
    }

    fn register_legacy_variable(&mut self, call: NativeCall) -> io::Result<i32> {
        let index = self.arg(call, 0)?.integer()? as usize;
        let address = self.arg(call, 1)?.address()?;
        let Some(variable) = self.legacy_controls.variables.get_mut(index) else {
            return Ok(1);
        };
        *variable = Some(address);
        Ok(0)
    }

    fn attach_legacy_controls(&mut self, call: NativeCall) -> io::Result<i32> {
        let surface = self.arg(call, 2)?.integer()?;
        if surface == 0 {
            self.legacy_controls.surface = None;
            return Ok(0);
        }
        if self.graphics.surface(surface).is_err() {
            return Ok(1);
        }
        for address in self.legacy_controls.variables.into_iter().flatten() {
            self.game.vm().read(address)?;
        }
        self.legacy_controls.surface = Some(surface);
        Ok(0)
    }

    pub(super) fn show_story_menu(&mut self, source: StorySource) -> io::Result<()> {
        let (title, save, load, return_title, quit, resume) =
            if self.text_encoding == encoding_rs::GBK {
                ("系统菜单", "保存", "读取", "返回标题", "退出游戏", "继续")
            } else {
                (
                    "システムメニュー",
                    "セーブ",
                    "ロード",
                    "タイトルに戻る",
                    "ゲーム終了",
                    "続ける",
                )
            };
        self.play_legacy_menu_sound(source, 3);
        self.draw_message(
            title,
            "",
            &[save, load, return_title, quit, resume],
            vec![1, 2, 3, 4, 0],
        )?;
        self.story_menu = Some(StoryMenu {
            source,
            panel: StoryPanel::Actions,
        });
        Ok(())
    }

    pub(super) fn choose_story_menu(&mut self, menu: StoryMenu, result: i32) -> io::Result<Step> {
        if result == 0 {
            self.play_legacy_menu_sound(menu.source, 2);
            return Ok(Step::BudgetExhausted);
        }
        match menu.panel {
            StoryPanel::Actions => {
                let action = match result {
                    1 => StoryAction::Save,
                    2 => StoryAction::Load,
                    3 => StoryAction::ReturnToTitle,
                    4 => StoryAction::Quit,
                    _ => return Ok(Step::BudgetExhausted),
                };
                self.open_story_action(menu.source, action)?;
            }
            StoryPanel::ReturnToTitle => {
                self.play_legacy_menu_sound(menu.source, 0);
                self.slot_checkpoint = None;
                if menu.source == StorySource::AfterStory {
                    self.discard_tob_presentation()?;
                    self.game
                        .vm_mut()
                        .write(Address::User(0), Word::Integer(0))?;
                    self.game.vm_mut().complete_call(Word::Integer(0))?;
                } else {
                    self.dialogue.clear_message();
                    self.game.restart_prelude_at_title()?;
                }
                return Ok(Step::BudgetExhausted);
            }
            StoryPanel::Quit => {
                self.play_legacy_menu_sound(menu.source, 0);
                if menu.source == StorySource::AfterStory {
                    self.discard_tob_presentation()?;
                }
                self.game.finish_from_menu();
                return Ok(Step::BudgetExhausted);
            }
        }
        Ok(Step::Yield)
    }

    fn open_story_action(&mut self, source: StorySource, action: StoryAction) -> io::Result<()> {
        self.play_legacy_menu_sound(source, 0);
        match action {
            StoryAction::Save => self.open_story_slot_dialog(true, source),
            StoryAction::Load => self.open_story_slot_dialog(false, source),
            StoryAction::ReturnToTitle => {
                self.confirm_story_action(source, StoryPanel::ReturnToTitle)
            }
            StoryAction::Quit => self.confirm_story_action(source, StoryPanel::Quit),
        }
    }

    fn confirm_story_action(&mut self, source: StorySource, panel: StoryPanel) -> io::Result<()> {
        let chinese = self.text_encoding == encoding_rs::GBK;
        let question = match (&panel, chinese) {
            (StoryPanel::ReturnToTitle, true) => "返回标题画面？",
            (StoryPanel::ReturnToTitle, false) => "タイトル画面に戻りますか？",
            (_, true) => "退出游戏？",
            (_, false) => "ゲームを終了しますか？",
        };
        let labels = if chinese {
            ["是", "否"]
        } else {
            ["はい", "いいえ"]
        };
        self.draw_message("", question, &labels, vec![1, 0])?;
        self.story_menu = Some(StoryMenu { source, panel });
        Ok(())
    }

    fn play_legacy_menu_sound(&mut self, source: StorySource, channel: i32) {
        // GAMEINIT loads these UI samples through the SDK audio decoder.
        if source == StorySource::AfterStory {
            self.channels.lock().unwrap().start(channel, false);
        }
    }
}

use crate::worker_fs::File;
use super::legacy_controls::StorySource;
use super::{Host, Step, Word, slot_date};
use shinki_emu_lucifen_formats::SaveSlotPreview;
use std::{
    io::{self, Read},
};

const FIRST_MANUAL_BANK: i32 = 2;
const BANK_COUNT: i32 = 12;
const SLOTS_PER_BANK: i32 = 10;
const CANCEL: i32 = -1;
const PREVIOUS: i32 = -2;
const NEXT: i32 = -3;
const CONFIRM: i32 = -4;
const BACK: i32 = -5;

pub(super) struct SlotDialog {
    saving: bool,
    bank: i32,
    confirm_slot: Option<i32>,
    story: Option<StorySource>,
}

impl SlotDialog {
    fn first_bank(&self) -> i32 {
        if self.saving && self.story != Some(StorySource::AfterStory) {
            FIRST_MANUAL_BANK
        } else {
            0
        }
    }

    fn bank_count(&self) -> i32 {
        if self.story == Some(StorySource::AfterStory) {
            // The title's SAVELOAD.SOB numbers its ten manual pages 0–9.
            10
        } else {
            BANK_COUNT
        }
    }
}

impl Host {
    pub(super) fn open_slot_dialog(&mut self, saving: bool) -> io::Result<()> {
        self.begin_slot_dialog(saving, None)
    }

    pub(super) fn open_story_slot_dialog(
        &mut self,
        saving: bool,
        source: StorySource,
    ) -> io::Result<()> {
        self.begin_slot_dialog(saving, Some(source))
    }

    fn begin_slot_dialog(&mut self, saving: bool, story: Option<StorySource>) -> io::Result<()> {
        let mut dialog = SlotDialog {
            saving,
            bank: self.slot_dialog_bank,
            confirm_slot: None,
            story,
        };
        dialog.bank = dialog
            .bank
            .clamp(dialog.first_bank(), dialog.bank_count() - 1);
        self.slot_dialog = Some(dialog);
        self.show_slot_dialog("")
    }

    pub(super) fn choose_slot_dialog(&mut self, result: i32) -> io::Result<Step> {
        let mut dialog = self.slot_dialog.take().expect("active slot dialog");
        if result == CANCEL {
            self.slot_dialog_bank = dialog.bank;
            if dialog.story.is_none() {
                self.game.vm_mut().complete_call(Word::Integer(1))?;
            }
            return Ok(Step::BudgetExhausted);
        }
        if result == PREVIOUS {
            dialog.bank = (dialog.bank - 1).max(dialog.first_bank());
        } else if result == NEXT {
            dialog.bank = (dialog.bank + 1).min(dialog.bank_count() - 1);
        } else if result == BACK {
            dialog.confirm_slot = None;
        } else if result == CONFIRM {
            if let Some(slot) = dialog.confirm_slot.take() {
                return self.finish_slot_dialog(dialog, slot);
            }
        } else if (0..SLOTS_PER_BANK).contains(&result) {
            let occupied = self.slot_dialog_preview(&dialog, result)?.is_some();
            if dialog.saving && !occupied {
                return self.finish_slot_dialog(dialog, result);
            }
            if occupied {
                dialog.confirm_slot = Some(result);
            }
        }
        self.slot_dialog = Some(dialog);
        self.show_slot_dialog("")?;
        Ok(Step::Yield)
    }

    fn finish_slot_dialog(&mut self, dialog: SlotDialog, slot: i32) -> io::Result<Step> {
        let story = dialog.story == Some(StorySource::AfterStory);
        let result = if dialog.saving
            && dialog
                .story
                .is_some_and(|source| !self.can_save_story(source))
        {
            1
        } else if dialog.saving {
            self.write_slot_at(dialog.bank, slot)?
        } else if story {
            self.read_story_slot_at(dialog.bank, slot)?
        } else {
            self.read_slot_at(dialog.bank, slot)?
        };
        if result == 0 {
            self.slot_dialog_bank = dialog.bank;
            if story {
                if !dialog.saving {
                    self.discard_tob_presentation()?;
                    if !self.start_tob_restore()? {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "missing AfterStory dialogue checkpoint",
                        ));
                    }
                }
            } else if dialog.saving {
                if dialog.story.is_none() {
                    self.game.vm_mut().complete_call(Word::Integer(1))?;
                }
            } else {
                self.game.restart_from_slot()?;
                self.slot_labels = [None; 2];
                self.thumbnail_conditions = [None; 2];
            }
            return Ok(Step::BudgetExhausted);
        }
        let message = match (self.text_encoding == encoding_rs::GBK, dialog.saving) {
            (true, true) => "保存失败",
            (true, false) => "读取失败",
            (false, true) => "セーブに失敗しました",
            (false, false) => "ロードに失敗しました",
        };
        self.slot_dialog = Some(dialog);
        self.show_slot_dialog(message)?;
        Ok(Step::Yield)
    }

    fn show_slot_dialog(&mut self, message: &str) -> io::Result<()> {
        let dialog = self.slot_dialog.as_ref().expect("active slot dialog");
        let chinese = self.text_encoding == encoding_rs::GBK;
        let title = match (chinese, dialog.saving) {
            (true, true) => "保存",
            (true, false) => "读取",
            (false, true) => "セーブ",
            (false, false) => "ロード",
        };
        if dialog.confirm_slot.is_some() {
            let question = match (chinese, dialog.saving) {
                (true, true) => "覆盖选中的存档？",
                (true, false) => "读取选中的存档？",
                (false, true) => "選択したデータを上書きしますか？",
                (false, false) => "選択したデータをロードしますか？",
            };
            let back = if chinese { "返回" } else { "戻る" };
            return self.draw_message(title, question, &["OK", back], vec![CONFIRM, BACK]);
        }
        let bank = match (dialog.story, chinese, dialog.bank) {
            (Some(StorySource::AfterStory), _, bank) => (bank + 1).to_string(),
            (_, true, 0) => "自动".to_owned(),
            (_, true, 1) => "快速".to_owned(),
            (_, false, 0) => "オート".to_owned(),
            (_, false, 1) => "クイック".to_owned(),
            (_, _, bank) => (bank - FIRST_MANUAL_BANK + 1).to_string(),
        };
        let caption = if message.is_empty() {
            format!("{title}  [{bank}]")
        } else {
            format!("{title}  [{bank}]  {message}")
        };
        let mut labels = Vec::new();
        let mut results = Vec::new();
        for slot in 0..SLOTS_PER_BANK {
            let description = self
                .slot_dialog_preview(dialog, slot)?
                .unwrap_or_else(|| "—".to_owned());
            labels.push(format!("{:02}  {description}", slot + 1));
            results.push(slot);
        }
        if dialog.bank > dialog.first_bank() {
            labels.push(
                if chinese {
                    "上一页"
                } else {
                    "前のページ"
                }
                .to_owned(),
            );
            results.push(PREVIOUS);
        }
        if dialog.bank + 1 < dialog.bank_count() {
            labels.push(
                if chinese {
                    "下一页"
                } else {
                    "次のページ"
                }
                .to_owned(),
            );
            results.push(NEXT);
        }
        labels.push(if chinese { "取消" } else { "キャンセル" }.to_owned());
        results.push(CANCEL);
        let labels = labels.iter().map(String::as_str).collect::<Vec<_>>();
        self.draw_message(&caption, "", &labels, results)
    }

    fn slot_dialog_preview(&self, dialog: &SlotDialog, slot: i32) -> io::Result<Option<String>> {
        let name = if dialog.story == Some(StorySource::AfterStory) {
            Some(Self::tob_slot_file_name(dialog.bank, slot))
        } else {
            self.slot_file_name(dialog.bank, slot)
        };
        let Some(name) = name else {
            return Ok(None);
        };
        let mut file = match File::open(self.save_path(&name)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let date = slot_date(file.metadata()?.modified()?);
        let mut bytes = vec![0; SaveSlotPreview::SIZE];
        let preview = file
            .read_exact(&mut bytes)
            .and_then(|()| SaveSlotPreview::decode(&bytes));
        let Ok(preview) = preview else {
            // An unrecognized record still occupies its slot and needs overwrite confirmation.
            return Ok(Some(date));
        };
        let chapter = preview
            .chapter
            .split(|&byte| byte == 0)
            .next()
            .unwrap_or_default();
        let chapter = self.decode_text(chapter);
        Ok(Some(if chapter.is_empty() {
            date
        } else {
            format!("{chapter}  {date}")
        }))
    }
}

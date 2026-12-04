use super::Host;
use std::io;

#[derive(Clone, Copy)]
enum OptionId {
    Fullscreen,
    DialogPointer,
    FrameSkipping,
    Movies,
}

struct Entry {
    id: OptionId,
    title: String,
    choices: [String; 2],
}

pub(super) struct Preferences {
    entries: Vec<Entry>,
    selecting: Option<usize>,
}

impl Host {
    pub(super) fn open_preferences(&mut self) -> io::Result<bool> {
        let data = match self
            .game
            .assets_mut()
            .read("script/config.dat", 1024 * 1024)
        {
            Ok(data) => data,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        let cp932 = encoding_rs::SHIFT_JIS;
        let decode = |bytes| cp932.decode_without_bom_handling(bytes).0.into_owned();
        let chinese = self.text_encoding == encoding_rs::GBK;
        let entries = shinki_emu_lucifen_formats::read_config_choices(&data)?
            .into_iter()
            .filter_map(|choice| {
                let title = decode(choice.title);
                let [off, on] = match choice.choices.as_slice() {
                    &[off, on] => [decode(off), decode(on)],
                    _ if (choice.bank, choice.offset) == (3, 0) => [
                        decode(choice.choices.last()?),
                        if chinese {
                            "全屏"
                        } else {
                            "フルスクリーン"
                        }
                        .to_owned(),
                    ],
                    _ => return None,
                };
                let id = match (choice.bank, choice.offset) {
                    (3, 0) => OptionId::Fullscreen,
                    (3, 10) => OptionId::DialogPointer,
                    (4, 5) => OptionId::FrameSkipping,
                    (4, 7) => OptionId::Movies,
                    _ => return None,
                };
                Some(Entry {
                    id,
                    title,
                    choices: [off, on],
                })
            })
            .collect::<Vec<_>>();
        if entries.is_empty() {
            return Ok(false);
        }
        self.preferences = Some(Preferences {
            entries,
            selecting: None,
        });
        self.show_preferences()?;
        Ok(true)
    }

    pub(super) fn choose_preference(&mut self, choice: i32) -> io::Result<bool> {
        let prefs = self.preferences.as_mut().unwrap();
        if let Some(index) = prefs.selecting.take() {
            if matches!(choice, 0 | 1) {
                let id = prefs.entries[index].id;
                self.set_preference(id, choice != 0)?;
            }
        } else if choice < 0 || choice as usize >= prefs.entries.len() {
            self.preferences = None;
            return Ok(true);
        } else {
            prefs.selecting = Some(choice as usize);
        }
        self.show_preferences()?;
        Ok(false)
    }

    fn show_preferences(&mut self) -> io::Result<()> {
        let prefs = self.preferences.as_ref().unwrap();
        let chinese = self.text_encoding == encoding_rs::GBK;
        let (title, labels) = if let Some(index) = prefs.selecting {
            let entry = &prefs.entries[index];
            (
                entry.title.clone(),
                [
                    entry.choices[0].clone(),
                    entry.choices[1].clone(),
                    if chinese { "返回" } else { "戻る" }.to_owned(),
                ]
                .to_vec(),
            )
        } else {
            let mut labels = prefs
                .entries
                .iter()
                .map(|entry| {
                    let enabled = match entry.id {
                        OptionId::Fullscreen => self.display_mode == 0,
                        OptionId::DialogPointer => self.options[0] != 0,
                        OptionId::FrameSkipping => self.options[1] != 0,
                        OptionId::Movies => self.options[4] != 0,
                    };
                    format!("{} ({})", entry.title, entry.choices[usize::from(enabled)])
                })
                .collect::<Vec<_>>();
            labels.push(if chinese { "关闭" } else { "閉じる" }.to_owned());
            (
                if chinese {
                    "输入及其他设置"
                } else {
                    "入力その他の設定"
                }
                .to_owned(),
                labels,
            )
        };
        let labels = labels.iter().map(String::as_str).collect::<Vec<_>>();
        let mut results = (0..labels.len() as i32 - 1).collect::<Vec<_>>();
        results.push(-1);
        self.draw_message(&title, "", &labels, results)
    }

    fn set_preference(&mut self, id: OptionId, enabled: bool) -> io::Result<()> {
        let value = u8::from(enabled);
        match id {
            OptionId::Fullscreen => {
                self.set_fullscreen(enabled)?;
                return Ok(());
            }
            OptionId::DialogPointer => {
                self.options[0] = i32::from(value);
                self.user_config.set_byte(3, 10, value);
            }
            OptionId::FrameSkipping => {
                self.options[1] = i32::from(value);
                self.active_host_option = enabled;
                self.user_config.set_byte(4, 5, value);
            }
            OptionId::Movies => {
                self.options[4] = i32::from(value);
                self.user_config.set_byte(4, 7, value);
            }
        }
        self.write_save_file("USER.CFG", &self.user_config.encode())
    }
}

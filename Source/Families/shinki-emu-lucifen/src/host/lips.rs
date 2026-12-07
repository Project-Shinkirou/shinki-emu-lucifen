use super::{Host, NativeCall, Word};
use shinki_emu_lucifen_formats::{Lad, Lag, member_key};
use std::io;

impl Host {
    pub(super) fn load_lip_clip(&mut self, call: NativeCall) -> io::Result<i32> {
        if self.arg(call, 0)? == Word::Integer(0) {
            return Ok(0);
        }
        let name = self.resource_name(call, 0)?;
        let data = match self.game.assets_mut().read(&name, 16 * 1024 * 1024) {
            Ok(data) => data,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        let lad = Lad::parse(&data)?;
        let bank = name.rsplit_once('/').map_or("", |(bank, _)| bank);
        let mut size = 0;
        let mut images = Vec::new();
        for image in &lad.names {
            let Some(image) =
                encoding_rs::SHIFT_JIS.decode_without_bom_handling_and_without_replacement(image)
            else {
                return Ok(0);
            };
            let image = member_key(&image)?;
            let image = if image.contains('/') {
                image
            } else {
                format!("{bank}/{image}")
            };
            let bytes = match self.game.assets_mut().read(&image, 32 * 1024 * 1024) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
                Err(error) => return Err(error),
            };
            size += bytes.len();
            if size > 128 * 1024 * 1024 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Lucifen lip animation exceeds its image budget",
                ));
            }
            images.push(bytes);
        }
        let id = self.graphics.next_surface()?;
        let clip = Lag::from_named_frames(lad.sequences, images)?;
        self.animations.insert_clip(id, clip);
        self.lip_headers.insert(id, lad.header);
        Ok(id)
    }

    pub(super) fn release_lip_clip(&mut self, call: NativeCall) -> io::Result<i32> {
        let Word::Address(output) = self.arg(call, 0)? else {
            return Ok(1);
        };
        let id = self.game.vm().read(output)?.integer()?;
        if id == 0 {
            return Ok(1);
        }
        if self.lip_headers.remove(&id).is_none() {
            return Ok(2);
        }
        self.animations.remove(id, &mut self.graphics);
        self.game.vm_mut().write(output, Word::Integer(0))?;
        Ok(0)
    }

    pub(super) fn start_lip_clip(&mut self, call: NativeCall) -> io::Result<i32> {
        let clip = self.arg(call, 0)?.integer()?;
        let sound = self.arg(call, 1)?.integer()?;
        if sound == 0 || !self.lip_headers.contains_key(&clip) {
            return Ok(0);
        }
        let now = self.timers.now();
        let texture = self.animations.start(
            crate::animation::Playback {
                target: self.graphics.display(),
                clip,
                sequence: 0,
                repeats: -1,
                priority: 0,
                catch_up: true,
                detach_on_end: true,
            },
            now,
            &mut self.graphics,
        )?;
        if texture != 0 {
            self.lip_playback.insert(texture, (sound, now));
        }
        Ok(texture)
    }

    pub(super) fn update_lip_clips(&mut self, now: u32) {
        self.lip_playback.retain(|&texture, playback| {
            let (sound, started) = *playback;
            if self.channels.lock().unwrap().handle_playing(sound)
                || now.wrapping_sub(started) < 120
            {
                return true;
            }
            self.animations.remove_player(texture, &mut self.graphics);
            false
        });
    }
}

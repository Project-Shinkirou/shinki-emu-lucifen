use crate::text::{Font, Text};
use crate::{GameAssets, Graphics};
use std::io;

const IMAGE_PRIORITY: u32 = 101;
const TEXT_PRIORITY: u32 = 100;

pub(crate) struct StaffRoll {
    target: i32,
    started: u32,
    paused_at: Option<u32>,
    viewport_height: i32,
    duration: u32,
    distance: i32,
    hold: u32,
    fade_out: u32,
    group_fade: [u32; 2],
    rows: Vec<Row>,
    groups: Vec<Group>,
}

struct Row {
    texture: i32,
    position: [i32; 2],
    height: i32,
}

struct Group {
    texture: Option<i32>,
    at: i32,
}

impl StaffRoll {
    pub(crate) fn open(
        script: &str,
        target: i32,
        now: u32,
        text: &Text,
        assets: &mut GameAssets,
        graphics: &mut Graphics,
    ) -> io::Result<Self> {
        let viewport = graphics.surface(target)?;
        let width = viewport.width as i32;
        let mut roll = Self {
            target,
            started: now,
            paused_at: None,
            viewport_height: viewport.height as i32,
            duration: 0,
            distance: 0,
            hold: 0,
            fade_out: 0,
            group_fade: [0, 0],
            rows: Vec::new(),
            groups: Vec::new(),
        };
        if let Err(error) = roll.read(script, width, text, assets, graphics) {
            roll.free(graphics);
            return Err(error);
        }
        Ok(roll)
    }

    fn read(
        &mut self,
        script: &str,
        width: i32,
        text: &Text,
        assets: &mut GameAssets,
        graphics: &mut Graphics,
    ) -> io::Result<()> {
        let mut cursor = 0i32;
        let mut layout = [width / 2, 1];
        let mut font = Font {
            family: String::new(),
            size: 24,
            line_spacing: 0,
            foreground: [255; 3],
            shadow: [0; 3],
            effect: (1, 1, 1),
            glyph_capacity: 512,
            gradient: None,
            bold: false,
            italic: false,
            antialias: true,
        };
        for (i, line) in script.lines().enumerate() {
            let line = line.trim_start_matches('\u{feff}').trim();
            if line.is_empty() || line.starts_with("//") {
                continue;
            }
            let invalid = || {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid Lucifen staff roll command on line {}", i + 1),
                )
            };
            let (command, arguments) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let mut args = arguments.splitn(3, ',').map(str::trim);
            let first = args.next().unwrap_or_default();
            let second = args.next();
            let rest = args.next();
            let number = |value: &str| value.parse::<i32>().map_err(|_| invalid());
            let time = |value| u32::try_from(number(value)?).map_err(|_| invalid());
            match command {
                "init" => self.duration = time(first)?,
                "layout" => {
                    let x = number(first)?;
                    let alignment = number(second.ok_or_else(invalid)?)?;
                    if !(0..=2).contains(&alignment) {
                        return Err(invalid());
                    }
                    layout = [if x == 0 { width / 2 } else { x }, alignment];
                }
                "laygrp" => {
                    let (enter, exit) = rest
                        .and_then(|rest| rest.split_once(','))
                        .ok_or_else(invalid)?;
                    self.group_fade = [time(enter.trim())?, time(exit.trim())?];
                }
                "font" => {
                    if !first.is_empty() {
                        font.family = quoted(first).ok_or_else(invalid)?.to_owned();
                    }
                    font.size = u16::try_from(time(second.ok_or_else(invalid)?)?)
                        .ok()
                        .filter(|size| *size > 0)
                        .ok_or_else(invalid)?;
                }
                "text" | "gtext" => {
                    cursor = cursor
                        .checked_add(number(second.ok_or_else(invalid)?)?)
                        .ok_or_else(invalid)?;
                    let value = quoted(rest.ok_or_else(invalid)?).ok_or_else(invalid)?;
                    let center = if first.is_empty() {
                        layout[0]
                    } else {
                        number(first)?
                    };
                    let bitmap = if command == "text" {
                        let shaped = text.shape(&font, value.to_owned(), width as u32)?;
                        let line_width = shaped
                            .lines
                            .iter()
                            .map(|line| line.width.ceil() as u32)
                            .max()
                            .unwrap_or(0);
                        let height = shaped.height.ceil() as u32;
                        let raster = text.rasterize(shaped, [0, 0], [0, 0])?;
                        let bitmap = graphics
                            .create(line_width.saturating_add(1), height.saturating_add(1))?;
                        if let Err(error) = graphics.draw_glyphs(bitmap, &font, &raster) {
                            graphics.free(bitmap);
                            return Err(error);
                        }
                        bitmap
                    } else {
                        graphics.load(&assets.read(value, 64 * 1024 * 1024)?)?
                    };
                    let surface = graphics.surface(bitmap)?;
                    let row_width = surface.width as i32;
                    let height = surface.height as i32;
                    let position = [center.saturating_sub(row_width * layout[1] / 2), cursor];
                    let texture = self.attach(graphics, bitmap, position, TEXT_PRIORITY)?;
                    self.rows.push(Row {
                        texture,
                        position,
                        height,
                    });
                }
                "grp" => {
                    let position = [number(first)?, number(second.ok_or_else(invalid)?)?];
                    let file = quoted(rest.ok_or_else(invalid)?).ok_or_else(invalid)?;
                    let bitmap = graphics.load(&assets.read(file, 64 * 1024 * 1024)?)?;
                    let texture = self.attach(graphics, bitmap, position, IMAGE_PRIORITY)?;
                    self.groups.push(Group {
                        texture: Some(texture),
                        at: cursor,
                    });
                }
                "egrp" => self.groups.push(Group {
                    texture: None,
                    at: cursor,
                }),
                "end" => {
                    self.distance = cursor.checked_add(number(first)?).ok_or_else(invalid)?;
                    self.hold = time(second.ok_or_else(invalid)?)?;
                    let (fade, _) = rest
                        .and_then(|value| value.split_once(','))
                        .ok_or_else(invalid)?;
                    self.fade_out = time(fade.trim())?;
                }
                _ => return Err(invalid()),
            }
        }
        if self.duration == 0 || self.distance <= 0 || self.rows.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "incomplete Lucifen staff roll",
            ));
        }
        Ok(())
    }

    fn attach(
        &self,
        graphics: &mut Graphics,
        bitmap: i32,
        position: [i32; 2],
        priority: u32,
    ) -> io::Result<i32> {
        let texture = graphics.texture_from_surface(bitmap, None, position);
        graphics.free(bitmap);
        let texture = texture?;
        graphics.show_texture(texture, false);
        if graphics.attach_layer(self.target, texture, priority, 0, true, true) != 0 {
            graphics.free_texture(texture);
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Lucifen staff roll layer",
            ));
        }
        Ok(texture)
    }

    pub(crate) fn pause(&mut self, now: u32, paused: bool) {
        if paused {
            self.paused_at.get_or_insert(now);
        } else if let Some(since) = self.paused_at.take() {
            self.started = self.started.wrapping_add(now.wrapping_sub(since));
        }
    }

    pub(crate) fn status(&self, now: u32) -> i32 {
        if self.elapsed(now) < self.duration {
            1
        } else {
            2
        }
    }

    fn elapsed(&self, now: u32) -> u32 {
        self.paused_at.unwrap_or(now).wrapping_sub(self.started)
    }

    pub(crate) fn tick(&self, now: u32, graphics: &mut Graphics) -> bool {
        let elapsed = self.elapsed(now);
        let fade_start = self.duration.saturating_add(self.hold);
        if elapsed >= fade_start.saturating_add(self.fade_out)
            || graphics.surface(self.target).is_err()
        {
            return false;
        }
        let opacity = 255 - fade(elapsed.saturating_sub(fade_start), self.fade_out.max(1));
        let scroll = i64::from(self.distance) * i64::from(elapsed.min(self.duration))
            / i64::from(self.duration);
        for row in &self.rows {
            let [x, y] = row.position;
            let y = y.saturating_sub(scroll as i32);
            let visible = y < self.viewport_height && y.saturating_add(row.height) > 0;
            graphics.show_texture(row.texture, visible);
            if visible {
                graphics.texture_move(row.texture, x, y, false);
                graphics.texture_opacity(row.texture, opacity);
            }
        }
        let position_time = |at: i32| {
            let position = at.saturating_sub(self.viewport_height / 2).max(0);
            let time = u64::from(position as u32) * u64::from(self.duration) / self.distance as u64;
            time.min(u64::from(u32::MAX)) as u32
        };
        for (i, group) in self.groups.iter().enumerate() {
            if let Some(texture) = group.texture {
                let enter = position_time(group.at);
                let exit = self
                    .groups
                    .get(i + 1)
                    .map_or(self.duration, |next| position_time(next.at));
                let alpha = if elapsed < enter {
                    0
                } else if elapsed < exit {
                    fade(elapsed - enter, self.group_fade[0])
                } else {
                    255 - fade(elapsed - exit, self.group_fade[1])
                };
                graphics.texture_opacity(
                    texture,
                    ((u16::from(alpha) * u16::from(opacity)) / 255) as u8,
                );
                graphics.show_texture(texture, alpha > 0);
            }
        }
        true
    }

    pub(crate) fn free(&self, graphics: &mut Graphics) {
        for texture in self
            .rows
            .iter()
            .map(|row| row.texture)
            .chain(self.groups.iter().filter_map(|group| group.texture))
        {
            graphics.free_texture(texture);
        }
    }
}

fn quoted(text: &str) -> Option<&str> {
    text.strip_prefix('"')?.strip_suffix('"')
}

fn fade(elapsed: u32, duration: u32) -> u8 {
    if duration == 0 {
        255
    } else {
        (u64::from(elapsed.min(duration)) * 255 / u64::from(duration)) as u8
    }
}

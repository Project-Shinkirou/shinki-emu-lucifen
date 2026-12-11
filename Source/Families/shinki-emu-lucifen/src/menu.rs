use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::Arc,
};

use shinki_emu_lucifen_formats::{Lgm, member_key};

use crate::{
    GameAssets, Graphics, Surface, Word, dialogue::MessageReveal, graphics::BitmapTarget,
    input::Input,
};

pub(crate) struct MenuControl {
    pub(crate) handle: i32,
    pub(crate) extent: [i16; 2],
    pub(crate) states: u8,
}

struct Button {
    group: Word,
    atlas: i32,
    owns_atlas: bool,
    width: i32,
    height: i32,
    frames: u8,
    vertical_frames: bool,
    kind: u8,
    frame: u8,
    enabled: bool,
    rectangular_hit: bool,
    neighbors: [i32; 4],
    selected: bool,
    radio_root: Option<i32>,
    command: i32,
    tooltip: Vec<u8>,
    slider: Option<Slider>,
    slider_arrows: Option<[i32; 2]>,
    selection_list: Option<SelectionList>,
}

pub(crate) struct SelectionRow {
    pub(crate) text: String,
    pub(crate) checked: bool,
}

pub(crate) struct SelectionList {
    pub(crate) bitmap: i32,
    pub(crate) font: i32,
    pub(crate) size: [i32; 2],
    pub(crate) row_height: i32,
    pub(crate) gap: i32,
    pub(crate) colors: [u32; 3],
    pub(crate) checks: Option<Arc<Surface>>,
    pub(crate) scroll_bar: Arc<Surface>,
    pub(crate) rows: Vec<SelectionRow>,
    pub(crate) index: Option<usize>,
    pub(crate) first: usize,
    pub(crate) dirty: bool,
}

impl SelectionList {
    pub(crate) fn visible_rows(&self) -> usize {
        ((self.size[1] + self.gap) / (self.row_height + self.gap)).max(1) as usize
    }

    pub(crate) fn select(&mut self, index: i32) {
        self.index = usize::try_from(index)
            .ok()
            .filter(|&row| row < self.rows.len());
        if let Some(row) = self.index {
            self.first = self
                .first
                .clamp((row + 1).saturating_sub(self.visible_rows()), row);
        }
        self.dirty = true;
    }

    fn click(&mut self, x: i32, y: i32) {
        let visible = self.visible_rows();
        let tail = self.rows.len().saturating_sub(visible);
        let bar_width = (self.scroll_bar.width / 3) as i32;
        if tail != 0 && x >= self.size[0] - bar_width {
            self.first = (y.clamp(0, self.size[1]) as usize * tail) / self.size[1] as usize;
        } else {
            let offset = (y / (self.row_height + self.gap)) as usize;
            if offset < visible
                && let Some(row) = self.rows.get_mut(self.first + offset)
            {
                if self
                    .checks
                    .as_ref()
                    .is_some_and(|image| x < (image.width / 4) as i32)
                {
                    row.checked = !row.checked;
                }
                self.index = Some(self.first + offset);
            }
        }
        self.dirty = true;
    }
}

struct Slider {
    start: [i32; 2],
    axis: usize,
    travel: i32,
    maximum: i32,
    value: i32,
    arrow_pressed: bool,
}

impl Slider {
    fn value_at(&self, coordinate: i32) -> i32 {
        let offset = coordinate
            .saturating_sub(self.start[self.axis])
            .clamp(0, self.travel);
        ((i64::from(offset) * i64::from(self.maximum) + i64::from(self.travel / 2))
            / i64::from(self.travel)) as i32
    }

    fn position(&self) -> [i32; 2] {
        let mut position = self.start;
        position[self.axis] = position[self.axis].saturating_add(
            ((i64::from(self.value) * i64::from(self.travel)) / i64::from(self.maximum)) as i32,
        );
        position
    }
}

pub(crate) struct DirectButton {
    pub(crate) atlas: i32,
    pub(crate) owns_atlas: bool,
    pub(crate) position: [i32; 2],
    pub(crate) frames: u8,
    pub(crate) vertical_frames: bool,
    pub(crate) kind: u8,
    pub(crate) blend: u8,
    pub(crate) priority: u32,
}

pub(crate) struct TextList {
    group: Word,
    pub(crate) position: [i32; 2],
    pub(crate) layout: [i32; 3],
    pub(crate) font: i32,
    pub(crate) priority: u32,
    pub(crate) overlay: bool,
    pub(crate) visible: bool,
    rows: Vec<i32>,
    annotation_key: Option<(u8, u16)>,
    command: i32,
    pub(crate) text_colors: [u32; 4],
    pub(crate) gradients: [[u32; 2]; 4],
    pub(crate) highlight: (u8, u32),
    pub(crate) padding: [i32; 4],
    pub(crate) text_inset: [i32; 2],
    pub(crate) background: [u8; 4],
    pub(crate) skin: Option<ChoiceSkin>,
}

#[derive(Clone)]
pub(crate) struct ChoiceSkin {
    pub(crate) bitmap: Arc<Surface>,
    pub(crate) frames: u8,
    pub(crate) disabled_frame: bool,
    pub(crate) source: ScrollSkin,
}

struct ScrollControl {
    group: Word,
    bitmap: i32,
    font: i32,
    text_layout: ScrollTextLayout,
    is_backlog: bool,
    text: String,
    companion: Option<(i32, u8)>,
    skin: Option<Arc<Surface>>,
    skin_source: ScrollSkin,
    cursor_strip: i32,
    history_toggle: Option<i32>,
    message_active: bool,
    automatic_message: bool,
    reveal: Option<MessageReveal>,
    caret: [i32; 2],
    line_height: i32,
    enabled: bool,
    command: i32,
}

#[derive(Clone, Copy)]
pub(crate) struct ScrollTextLayout {
    pub(crate) flow: [i32; 6],
    pub(crate) padding: [i32; 4],
    pub(crate) overhang: [i32; 4],
    pub(crate) font_size: Option<u16>,
}

struct Hotspot {
    group: Word,
    rect: [i32; 4],
    center: [i32; 2],
    mouse: bool,
    can_activate: bool,
    enabled: bool,
    command: i32,
}

pub(crate) struct ScrollSetup {
    pub(crate) position: [i32; 2],
    pub(crate) size: [u32; 2],
    pub(crate) font: i32,
    pub(crate) priority: u32,
    pub(crate) is_backlog: bool,
    pub(crate) skin: Option<Arc<Surface>>,
    pub(crate) skin_source: ScrollSkin,
}

#[derive(Clone, Default)]
pub(crate) struct ScrollSkin {
    pub(crate) base: Option<Arc<Surface>>,
    pub(crate) primary_mask: Option<Arc<Surface>>,
    pub(crate) secondary_mask: Option<Arc<Surface>>,
}

impl ScrollSkin {
    pub(crate) fn render(&self, mode: bool, color: [u8; 4]) -> io::Result<Option<Arc<Surface>>> {
        let mask = if mode {
            self.primary_mask.as_deref()
        } else {
            self.secondary_mask.as_deref()
        };
        Graphics::text_window_skin(self.base.clone(), mask, color)
    }
}

pub(crate) struct Menu {
    pub(crate) controls: Vec<MenuControl>,
    buttons: BTreeMap<i32, Button>,
    pub(crate) text_lists: BTreeMap<i32, TextList>,
    scroll_controls: BTreeMap<i32, ScrollControl>,
    hotspots: BTreeMap<i32, Hotspot>,
    active_text_list: Option<i32>,
    routing: Vec<i32>,
    routing_stack: Vec<Vec<i32>>,
    current_group: Word,
    overlay: bool,
    focus: Option<i32>,
    pressed: Option<i32>,
    pointer: Option<[i32; 2]>,
    command: i32,
}

impl Default for Menu {
    fn default() -> Self {
        Self {
            controls: Vec::new(),
            buttons: BTreeMap::new(),
            text_lists: BTreeMap::new(),
            scroll_controls: BTreeMap::new(),
            hotspots: BTreeMap::new(),
            active_text_list: None,
            routing: Vec::new(),
            routing_stack: Vec::new(),
            current_group: Word::Integer(0),
            overlay: false,
            focus: None,
            pressed: None,
            pointer: None,
            command: -1,
        }
    }
}

impl Button {
    fn release(&self, handle: i32, graphics: &mut Graphics) {
        graphics.free_texture(handle);
        if self.owns_atlas {
            graphics.free(self.atlas);
        }
        for arrow in self.slider_arrows.into_iter().flatten() {
            graphics.free_texture(arrow);
        }
    }

    fn sprite_frame(&self, focused: bool, pressed: bool) -> u8 {
        if self.frames == 1 {
            return 0;
        }
        let state = if !self.enabled {
            3
        } else if focused {
            if pressed { 2 } else { 1 }
        } else {
            0
        };
        match self.kind {
            1 | 2 if self.frames == 3 && state == 3 => 0,
            1 | 2 => state,
            3 if self.frames == 2 && state == 3 => 0,
            3 => state.min(1) + u8::from(state == 3),
            4..=9 => {
                let (base, cells) = match self.kind {
                    4 => (6, [0, 1, 2, 3, 4, 5, 6, 7]),
                    5 => (4, [0, 1, 1, 2, 3, 3, 4, 5]),
                    6 | 8 => (4, [0, 1, 2, 3, 3, 3, 4, 5]),
                    _ => (3, [0, 1, 1, 2, 2, 2, 3, 4]),
                };
                let selected = usize::from(self.selected);
                let state = if state == 3 && self.frames > base {
                    6 + selected
                } else {
                    usize::from(if state == 3 { 0 } else { state }) + 3 * selected
                };
                cells[state]
            }
            _ => state,
        }
    }
}

impl Menu {
    pub(crate) fn clear(&mut self) {
        self.controls.clear();
    }

    pub(crate) fn reset_input(&mut self) {
        self.focus = None;
        self.pressed = None;
        self.pointer = None;
        self.command = -1;
    }

    pub(crate) fn focus_control(&mut self, id: i32, pointer: [i32; 2], graphics: &Graphics) -> i32 {
        let routed = self.routed_buttons();
        if routed.is_empty() {
            return 1;
        }
        if id != 0 && !routed.contains(&id) {
            return 2;
        }
        if id != 0 && self.routed_command(id, graphics).is_none() {
            return 3;
        }
        self.focus = (id != 0).then_some(id);
        self.pointer = Some(pointer);
        0
    }

    pub(crate) fn focused_control(&self) -> i32 {
        self.focus.unwrap_or(0)
    }

    pub(crate) fn pressed_control(&self) -> i32 {
        self.pressed.unwrap_or(0)
    }

    pub(crate) fn has_button(&self, id: i32) -> bool {
        self.buttons.contains_key(&id)
    }

    pub(crate) fn take_command(&mut self) -> i32 {
        std::mem::replace(&mut self.command, -1)
    }

    pub(crate) fn free(&mut self, handle: i32, graphics: &mut Graphics) -> bool {
        if let Some(button) = self.buttons.remove(&handle) {
            button.release(handle, graphics);
        } else if let Some(list) = self.text_lists.remove(&handle) {
            for row in list.rows {
                self.free(row, graphics);
            }
        } else if let Some(control) = self.scroll_controls.remove(&handle) {
            graphics.free_texture(handle);
            graphics.free(control.bitmap);
            for related in self.scroll_controls.values_mut() {
                if related.companion.is_some_and(|(id, _)| id == handle) {
                    related.companion = None;
                }
            }
        } else if self.hotspots.remove(&handle).is_none() {
            return false;
        }
        if self.active_text_list == Some(handle) {
            self.active_text_list = None;
        }
        self.detach_input(handle);
        true
    }

    pub(crate) fn detach_input(&mut self, handle: i32) {
        self.routing.retain(|&entry| entry != handle);
        for routing in &mut self.routing_stack {
            routing.retain(|&entry| entry != handle);
        }
        if self.focus == Some(handle) {
            self.focus = None;
            self.pointer = None;
        }
        if self.pressed == Some(handle) {
            self.pressed = None;
        }
    }

    pub(crate) fn attach_input(&mut self, handle: i32, index: i32) -> i32 {
        if handle == 0 {
            return -1;
        }
        if !self.buttons.contains_key(&handle)
            && !self.text_lists.contains_key(&handle)
            && !self.hotspots.contains_key(&handle)
            && !self.scroll_controls.contains_key(&handle)
        {
            return 1;
        }
        if self.routing.contains(&handle)
            || self
                .routing_stack
                .iter()
                .any(|routing| routing.contains(&handle))
        {
            return 2;
        }
        self.routing
            .insert((index as usize).min(self.routing.len()), handle);
        self.pointer = None;
        0
    }

    pub(crate) fn clear_routing(&mut self) {
        self.routing.clear();
        self.reset_input();
    }

    pub(crate) fn push_routing(&mut self) -> i32 {
        if self.routing.is_empty() {
            return 1;
        }
        self.routing_stack.push(std::mem::take(&mut self.routing));
        self.reset_input();
        0
    }

    pub(crate) fn pop_routing(&mut self) -> i32 {
        let Some(previous) = self.routing_stack.pop() else {
            return 1;
        };
        self.routing = previous;
        self.reset_input();
        0
    }

    pub(crate) fn select_group(&mut self, group: Word) {
        self.current_group = group;
    }

    pub(crate) fn select_overlay(&mut self, overlay: bool) -> i32 {
        i32::from(std::mem::replace(&mut self.overlay, overlay))
    }

    pub(crate) fn free_group(&mut self, group: Word, keep_group: bool, graphics: &mut Graphics) {
        let handles: Vec<_> = self
            .buttons
            .iter()
            .filter_map(|(&handle, button)| {
                ((button.group == group) != keep_group).then_some(handle)
            })
            .chain(self.text_lists.iter().filter_map(|(&handle, list)| {
                ((list.group == group) != keep_group).then_some(handle)
            }))
            .chain(
                self.scroll_controls
                    .iter()
                    .filter_map(|(&handle, control)| {
                        ((control.group == group) != keep_group).then_some(handle)
                    }),
            )
            .chain(self.hotspots.iter().filter_map(|(&handle, hotspot)| {
                ((hotspot.group == group) != keep_group).then_some(handle)
            }))
            .collect();
        for handle in handles {
            self.free(handle, graphics);
        }
    }

    pub(crate) fn free_all(&mut self, graphics: &mut Graphics) {
        for (handle, button) in std::mem::take(&mut self.buttons) {
            button.release(handle, graphics);
        }
        self.text_lists.clear();
        self.hotspots.clear();
        for (handle, control) in std::mem::take(&mut self.scroll_controls) {
            graphics.free_texture(handle);
            graphics.free(control.bitmap);
        }
        self.active_text_list = None;
        self.clear();
        self.clear_routing();
        self.routing_stack.clear();
    }

    pub(crate) fn create_direct_button(
        &mut self,
        setup: DirectButton,
        graphics: &mut Graphics,
    ) -> io::Result<i32> {
        let Ok(atlas) = graphics.surface(setup.atlas) else {
            return Ok(0);
        };
        let frames = setup.frames;
        let (width, height) = if setup.vertical_frames {
            (
                atlas.width as i32,
                (atlas.height / u32::from(frames)) as i32,
            )
        } else {
            (
                (atlas.width / u32::from(frames)) as i32,
                atlas.height as i32,
            )
        };
        if width == 0 || height == 0 {
            return Ok(0);
        }
        let texture = graphics.texture_from_surface(
            setup.atlas,
            Some([0, 0, width, height]),
            setup.position,
        )?;
        graphics.texture_blend(texture, setup.blend);
        if graphics.attach_layer(
            graphics.display(),
            texture,
            setup.priority,
            0,
            self.overlay,
            false,
        ) != 0
        {
            graphics.free_texture(texture);
            return Ok(0);
        }
        self.buttons.insert(
            texture,
            Button {
                group: self.current_group,
                atlas: setup.atlas,
                owns_atlas: setup.owns_atlas,
                width,
                height,
                frames,
                vertical_frames: setup.vertical_frames,
                kind: setup.kind,
                frame: 0,
                enabled: true,
                rectangular_hit: setup.blend == 0,
                neighbors: [0; 4],
                selected: false,
                radio_root: None,
                command: -1,
                tooltip: Vec::new(),
                slider: None,
                slider_arrows: None,
                selection_list: None,
            },
        );
        Ok(texture)
    }

    pub(crate) fn set_selection_list(&mut self, handle: i32, list: SelectionList) {
        if let Some(button) = self.buttons.get_mut(&handle) {
            button.selection_list = Some(list);
        }
    }

    pub(crate) fn selection_list(&mut self, handle: i32) -> Option<&mut SelectionList> {
        self.buttons.get_mut(&handle)?.selection_list.as_mut()
    }

    pub(crate) fn dirty_selection_lists(&self) -> Vec<i32> {
        self.buttons
            .iter()
            .filter_map(|(&id, button)| {
                button
                    .selection_list
                    .as_ref()
                    .is_some_and(|list| list.dirty)
                    .then_some(id)
            })
            .collect()
    }

    pub(crate) fn create_hotspot(
        &mut self,
        graphics: &mut Graphics,
        rect: [i32; 4],
        center: [i32; 2],
        mouse: bool,
        can_activate: bool,
    ) -> io::Result<i32> {
        let [x, y, width, height] = rect;
        if width <= 0 || height <= 0 {
            return Ok(0);
        }
        let handle = graphics.next_surface()?;
        self.hotspots.insert(
            handle,
            Hotspot {
                group: self.current_group,
                rect,
                center: [
                    if center[0] < 0 {
                        x.saturating_add(width / 2)
                    } else {
                        center[0]
                    },
                    if center[1] < 0 {
                        y.saturating_add(height / 2)
                    } else {
                        center[1]
                    },
                ],
                mouse,
                can_activate,
                enabled: true,
                command: -1,
            },
        );
        Ok(handle)
    }

    pub(crate) fn move_hotspot(&mut self, handle: i32, position: [i32; 2]) -> bool {
        let Some(hotspot) = self.hotspots.get_mut(&handle) else {
            return false;
        };
        hotspot.rect[..2].copy_from_slice(&position);
        true
    }

    pub(crate) fn set_hotspot_center(&mut self, handle: i32, center: [i32; 2]) -> bool {
        let Some(hotspot) = self.hotspots.get_mut(&handle) else {
            return false;
        };
        hotspot.center = center;
        true
    }

    pub(crate) fn create_text_list(
        &mut self,
        graphics: &mut Graphics,
        position: [i32; 2],
        layout: [i32; 3],
        font: i32,
        priority: u32,
    ) -> io::Result<i32> {
        let handle = graphics.next_surface()?;
        self.text_lists.insert(
            handle,
            TextList {
                group: self.current_group,
                position,
                layout,
                font,
                priority,
                overlay: self.overlay,
                visible: true,
                rows: Vec::new(),
                annotation_key: None,
                command: -1,
                text_colors: [0xffffff, 9428959, 0xfff000, 0x909090],
                gradients: [
                    [16771840, 16729670],
                    [65515, 2546982],
                    [16777030, 16749202],
                    [11579568, 5855577],
                ],
                highlight: (1, 0x80000080),
                padding: [8, 2, 8, 2],
                text_inset: [2, 2],
                background: [0, 0, 0, 128],
                skin: None,
            },
        );
        Ok(handle)
    }

    pub(crate) fn activate_text_list(&mut self, handle: i32) -> i32 {
        self.bind_text_list_annotations(None);
        self.active_text_list = self.text_lists.contains_key(&handle).then_some(handle);
        i32::from(self.active_text_list.is_none())
    }

    pub(crate) fn bind_text_list_annotations(&mut self, key: Option<(u8, u16)>) {
        if let Some(list) = self
            .active_text_list
            .and_then(|id| self.text_lists.get_mut(&id))
        {
            list.annotation_key = key.filter(|(group, _)| *group != 2);
        }
    }

    pub(crate) fn copy_text_list_annotations(&mut self, handle: i32) -> i32 {
        let source = self
            .active_text_list
            .and_then(|id| self.text_lists.get(&id));
        let key = source.map(|list| list.annotation_key);
        let Some(destination) = self.text_lists.get_mut(&handle) else {
            return -1;
        };
        let Some(key) = key else {
            return 1;
        };
        destination.annotation_key = key;
        0
    }

    pub(crate) fn set_choice_skin(&mut self, handle: i32, skin: ChoiceSkin) -> i32 {
        let Some(list) = self.text_lists.get_mut(&handle) else {
            return 4;
        };
        let width = skin.bitmap.width / u32::from(skin.frames);
        if width == 0 {
            return 1;
        }
        list.layout[0] = width as i32;
        list.layout[1] = skin.bitmap.height as i32;
        list.skin = Some(skin);
        0
    }

    pub(crate) fn create_scroll_control(
        &mut self,
        graphics: &mut Graphics,
        setup: ScrollSetup,
    ) -> io::Result<i32> {
        let bitmap = graphics.create(setup.size[0], setup.size[1])?;
        if let Some(skin) = &setup.skin {
            graphics.stamp_bitmap(
                BitmapTarget::Surface(bitmap),
                skin,
                [0, 0, i64::from(skin.width), i64::from(skin.height)],
                [0, 0],
                false,
            );
        }
        let result = (|| {
            let texture = graphics.texture_from_surface(bitmap, None, setup.position)?;
            if graphics.attach_layer(
                graphics.display(),
                texture,
                setup.priority,
                0,
                self.overlay,
                false,
            ) != 0
            {
                graphics.free_texture(texture);
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid Lucifen scroll control target",
                ));
            }
            self.scroll_controls.insert(
                texture,
                ScrollControl {
                    group: self.current_group,
                    bitmap,
                    font: setup.font,
                    text_layout: ScrollTextLayout {
                        flow: [0; 6],
                        padding: [8; 4],
                        overhang: [2; 4],
                        font_size: None,
                    },
                    is_backlog: setup.is_backlog,
                    text: String::new(),
                    companion: None,
                    skin: setup.skin,
                    skin_source: setup.skin_source,
                    cursor_strip: 0,
                    history_toggle: None,
                    message_active: false,
                    automatic_message: false,
                    reveal: None,
                    caret: [8, 8],
                    line_height: 0,
                    enabled: true,
                    command: -1,
                },
            );
            Ok(texture)
        })();
        if result.is_err() {
            graphics.free(bitmap);
        }
        result
    }

    pub(crate) fn scroll_font(&self, handle: i32) -> Option<i32> {
        self.scroll_controls
            .get(&handle)
            .map(|control| control.font)
    }

    pub(crate) fn is_message_window(&self, handle: i32) -> bool {
        self.scroll_controls
            .get(&handle)
            .is_some_and(|control| control.is_backlog)
    }

    pub(crate) fn has_visible_message(&self, graphics: &Graphics) -> bool {
        self.scroll_controls.iter().any(|(&handle, control)| {
            control.is_backlog && control.message_active && graphics.texture_visible(handle)
        })
    }

    pub(crate) fn message_active(&self, handle: i32) -> bool {
        self.scroll_controls
            .get(&handle)
            .is_some_and(|control| control.message_active)
    }

    pub(crate) fn set_message_reveal(&mut self, handle: i32, reveal: Option<MessageReveal>) {
        if let Some(control) = self.scroll_controls.get_mut(&handle) {
            control.reveal = reveal;
        }
    }

    pub(crate) fn message_state(&self, handle: i32) -> i32 {
        self.scroll_controls.get(&handle).map_or(0, |control| {
            control.reveal.as_ref().map_or(
                if control.message_active { 3 } else { 0 },
                MessageReveal::state,
            )
        })
    }

    pub(crate) fn tick_messages(
        &mut self,
        now: u32,
        confirm: bool,
        skip: bool,
        skip_read_only: bool,
    ) -> Vec<(i32, String)> {
        self.scroll_controls
            .iter_mut()
            .filter_map(|(&handle, control)| {
                let text = control
                    .reveal
                    .as_mut()?
                    .tick(now, confirm, skip, skip_read_only)?;
                Some((handle, text.to_owned()))
            })
            .collect()
    }

    pub(crate) fn control_message(&mut self, handle: i32, mode: u8, now: u32) -> Option<String> {
        self.scroll_controls
            .get_mut(&handle)?
            .reveal
            .as_mut()?
            .control(mode, now)
            .map(str::to_owned)
    }

    pub(crate) fn message_automatic(&self, handle: i32) -> bool {
        self.scroll_controls
            .get(&handle)
            .is_some_and(|control| control.automatic_message)
    }

    pub(crate) fn set_message_automatic(&mut self, handle: i32, automatic: bool) {
        if let Some(control) = self.scroll_controls.get_mut(&handle) {
            control.automatic_message = automatic;
        }
    }

    pub(crate) fn set_scroll_caret(&mut self, handle: i32, position: [i32; 2], line_height: i32) {
        if let Some(control) = self.scroll_controls.get_mut(&handle) {
            control.caret = position;
            control.line_height = line_height;
        }
    }

    pub(crate) fn scroll_caret(&self, handle: i32, height: i32) -> Option<[i32; 2]> {
        let control = self.scroll_controls.get(&handle)?;
        let [x, y] = control.caret;
        Some([
            x,
            y.saturating_add(control.line_height).saturating_sub(height),
        ])
    }

    pub(crate) fn text_row_caret(
        &self,
        handle: i32,
        index: i32,
        graphics: &Graphics,
    ) -> Option<[i32; 2]> {
        let list = self.text_lists.get(&handle)?;
        let texture = *list.rows.get(index as usize)?;
        let [x, y, _, bottom] = graphics.texture_bounds(texture)?;
        Some([x + list.padding[0] - 8, y + (bottom - y) / 2])
    }

    pub(crate) fn reset_scroll_text(&mut self, handle: i32, graphics: &mut Graphics) -> bool {
        let Some(control) = self.scroll_controls.get_mut(&handle) else {
            return false;
        };
        control.text.clear();
        let [left, top, _, _] = control.text_layout.padding;
        control.caret = [left, top];
        control.message_active = false;
        control.automatic_message = false;
        control.reveal = None;
        Self::restore_scroll_bitmap(control, graphics);
        if let Some((companion, _)) = control.companion {
            graphics.show_texture(companion, false);
        }
        true
    }

    pub(crate) fn message_companion(&self, handle: i32) -> Option<(i32, u8)> {
        self.scroll_controls.get(&handle)?.companion
    }

    pub(crate) fn set_control_value(&mut self, handle: i32, value: i32) -> i32 {
        let Some(button) = self.buttons.get_mut(&handle) else {
            return -1;
        };
        if let Some(slider) = &mut button.slider {
            slider.value = value.clamp(0, slider.maximum);
            return 0;
        }
        if let Some(list) = &mut button.selection_list {
            list.select(value);
            return 0;
        }
        match button.kind {
            1 => i32::from(std::mem::replace(&mut button.selected, value != 0) != (value != 0)),
            3..=9 => {
                button.selected = value != 0;
                0
            }
            _ => -1,
        }
    }

    pub(crate) fn set_slider_range(
        &mut self,
        handle: i32,
        travel: i32,
        maximum: i32,
        graphics: &mut Graphics,
    ) -> i32 {
        let Some(button) = self.buttons.get_mut(&handle) else {
            return -1;
        };
        let Some([x, y, ..]) = graphics.texture_bounds(handle) else {
            return -1;
        };
        if travel <= 0 || maximum <= 0 {
            return -1;
        }
        let axis = usize::from(!button.vertical_frames);
        let initial = button.slider.as_ref().map_or([x, y], |slider| slider.start);
        let mut start = initial;
        let mut travel = travel;
        if let Some([before, after]) = button.slider_arrows
            && let (Some(first), Some(last)) = (
                graphics.texture_bounds(before),
                graphics.texture_bounds(after),
            )
        {
            let first_size = first[axis + 2] - first[axis];
            let last_size = last[axis + 2] - last[axis];
            let knob_size = [button.width, button.height][axis];
            start[axis] = first[axis].saturating_add(first_size);
            let mut end = initial;
            end[axis] = first[axis].saturating_add(travel.saturating_sub(last_size));
            graphics.texture_move(after, end[0], end[1], false);
            travel = travel
                .saturating_sub(first_size + last_size + knob_size)
                .max(1);
        }
        let slider = button.slider.get_or_insert(Slider {
            start,
            axis,
            travel,
            maximum,
            value: 0,
            arrow_pressed: false,
        });
        slider.start = start;
        slider.travel = travel;
        slider.maximum = maximum;
        slider.value = slider.value.min(maximum);
        0
    }

    pub(crate) fn set_slider_arrows(&mut self, handle: i32, arrows: [i32; 2]) {
        if let Some(button) = self.buttons.get_mut(&handle) {
            button.slider_arrows = Some(arrows);
        }
    }

    pub(crate) fn create_slider_arrow(
        &self,
        image: i32,
        frames: u32,
        position: [i32; 2],
        priority: u32,
        graphics: &mut Graphics,
    ) -> io::Result<i32> {
        let bitmap = graphics.surface(image)?;
        let width = bitmap.width / frames.max(1);
        let height = bitmap.height;
        let id = graphics.texture_from_surface(
            image,
            Some([0, 0, width as i32, height as i32]),
            position,
        )?;
        if graphics.attach_layer(graphics.display(), id, priority, 0, self.overlay, false) != 0 {
            graphics.free_texture(id);
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Lucifen slider arrow target",
            ));
        }
        Ok(id)
    }

    pub(crate) fn set_message_appearance(
        &mut self,
        scroll: i32,
        list: i32,
        mode: bool,
        color: [u8; 4],
        refresh: bool,
        graphics: &mut Graphics,
    ) -> io::Result<()> {
        if let Some(control) = self.scroll_controls.get_mut(&scroll)
            && let Some(skin) = control.skin_source.render(mode, color)?
        {
            control.skin = Some(skin);
            if refresh {
                Self::restore_scroll_bitmap(control, graphics);
            }
        }
        if let Some(list) = self.text_lists.get_mut(&list) {
            list.background = color;
            if let Some(skin) = &mut list.skin
                && let Some(bitmap) = skin.source.render(mode, color)?
            {
                skin.bitmap = bitmap;
            }
        }
        Ok(())
    }

    pub(crate) fn link_scroll_controls(&mut self, backlog: i32, companion: i32, mode: u8) -> i32 {
        if self
            .scroll_controls
            .get(&backlog)
            .is_none_or(|control| !control.is_backlog)
        {
            return 1;
        }
        if self
            .scroll_controls
            .get(&companion)
            .is_none_or(|control| control.is_backlog)
        {
            return 2;
        }
        self.scroll_controls.get_mut(&backlog).unwrap().companion = Some((companion, mode));
        0
    }

    pub(crate) fn set_scroll_cursor(&mut self, handle: i32, strip: i32) -> bool {
        let Some(control) = self
            .scroll_controls
            .get_mut(&handle)
            .filter(|control| control.is_backlog)
        else {
            return false;
        };
        control.cursor_strip = strip;
        true
    }

    pub(crate) fn set_history_toggle(&mut self, handle: i32, toggle: i32) -> i32 {
        let Some(control) = self
            .scroll_controls
            .get_mut(&handle)
            .filter(|control| control.is_backlog)
        else {
            return 1;
        };
        if self
            .buttons
            .get(&toggle)
            .is_none_or(|button| button.kind < 4)
        {
            return 2;
        }
        control.history_toggle = Some(toggle);
        0
    }

    pub(crate) fn set_scroll_flow(&mut self, handle: i32, flow: [i32; 6]) -> bool {
        let Some(control) = self.scroll_controls.get_mut(&handle) else {
            return false;
        };
        control.text_layout.flow = flow;
        true
    }

    pub(crate) fn set_scroll_font_size(&mut self, handle: i32, size: Option<u16>) -> bool {
        let Some(control) = self.scroll_controls.get_mut(&handle) else {
            return false;
        };
        control.text_layout.font_size = size;
        true
    }

    pub(crate) fn set_scroll_text_padding(
        &mut self,
        handle: i32,
        padding: [i32; 4],
        overhang: [i32; 4],
        graphics: &mut Graphics,
    ) -> bool {
        let Some(control) = self.scroll_controls.get_mut(&handle) else {
            return false;
        };
        control.text_layout.padding = padding;
        control.text_layout.overhang = overhang;
        self.reset_scroll_text(handle, graphics)
    }

    pub(crate) fn update_scroll_text(
        &mut self,
        handle: i32,
        text: &str,
        replace: bool,
        graphics: &mut Graphics,
    ) -> Option<(i32, i32, ScrollTextLayout, &str)> {
        let control = self.scroll_controls.get_mut(&handle)?;
        if control.is_backlog && !replace {
            return None;
        }
        if replace {
            control.text.clear();
            let [left, top, _, _] = control.text_layout.padding;
            control.caret = [left, top];
            control.message_active = control.is_backlog;
            graphics.show_texture(handle, true);
        }
        control.text.push_str(text);
        Self::restore_scroll_bitmap(control, graphics);
        Some((
            control.bitmap,
            control.font,
            control.text_layout,
            &control.text,
        ))
    }

    fn restore_scroll_bitmap(control: &ScrollControl, graphics: &mut Graphics) {
        if let Some(skin) = &control.skin {
            graphics.stamp_bitmap(
                BitmapTarget::Surface(control.bitmap),
                skin,
                [0, 0, i64::from(skin.width), i64::from(skin.height)],
                [0, 0],
                false,
            );
        } else {
            graphics.fill(control.bitmap, None, [0, 0, 0, 0]);
        }
    }

    pub(crate) fn show_text_list(
        &mut self,
        handle: i32,
        visible: bool,
        graphics: &mut Graphics,
    ) -> bool {
        if let Some((companion, _)) = self
            .scroll_controls
            .get(&handle)
            .and_then(|control| control.companion)
        {
            graphics.show_texture(companion, false);
        }
        let Some(list) = self.text_lists.get_mut(&handle) else {
            return false;
        };
        list.visible = visible;
        for &row in &list.rows {
            graphics.show_texture(row, visible);
        }
        self.pointer = None;
        true
    }

    pub(crate) fn move_text_list(
        &mut self,
        handle: i32,
        position: [i32; 2],
        graphics: &mut Graphics,
    ) -> bool {
        let Some(list) = self.text_lists.get_mut(&handle) else {
            return false;
        };
        list.position = position;
        list.position_rows(graphics);
        self.pointer = None;
        true
    }

    pub(crate) fn append_text_row(
        &mut self,
        handle: i32,
        atlas: i32,
        disabled: bool,
        row_command: Option<i32>,
        graphics: &mut Graphics,
    ) -> io::Result<i32> {
        let list = self
            .text_lists
            .get_mut(&handle)
            .expect("validated text list");
        let [width, height, _] = list.layout;
        let texture =
            graphics.texture_from_surface(atlas, Some([0, 0, width, height]), list.position)?;
        let display = graphics.display();
        if graphics.attach_layer(display, texture, list.priority, 0, list.overlay, false) != 0 {
            graphics.free_texture(texture);
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Lucifen text list target",
            ));
        }
        graphics.show_texture(texture, list.visible);
        let command = if let Some(command) = row_command {
            command
        } else if list.command < 0 {
            -1
        } else {
            list.command.saturating_add(list.rows.len() as i32)
        };
        self.buttons.insert(
            texture,
            Button {
                group: list.group,
                atlas,
                owns_atlas: true,
                width,
                height,
                frames: 2,
                vertical_frames: false,
                kind: 3,
                frame: 0,
                enabled: !disabled,
                rectangular_hit: true,
                neighbors: [0; 4],
                selected: false,
                radio_root: None,
                command,
                tooltip: Vec::new(),
                slider: None,
                slider_arrows: None,
                selection_list: None,
            },
        );
        list.rows.push(texture);
        list.position_rows(graphics);
        self.pointer = None;
        Ok(0)
    }

    pub(crate) fn set_text_row_state(
        &mut self,
        handle: i32,
        index: i32,
        state: u8,
        graphics: &mut Graphics,
    ) -> io::Result<i32> {
        let Some(list) = self.text_lists.get(&handle) else {
            return Ok(-1);
        };
        let Some(row) = list
            .rows
            .get(index as usize)
            .and_then(|row| self.buttons.get_mut(row).map(|button| (*row, button)))
        else {
            return Ok(1);
        };
        let (texture, button) = row;
        let state = u8::from(state != 0);
        let left = i32::from(state) * button.width;
        graphics.set_texture_region(texture, [left, 0, left + button.width, button.height])?;
        button.frame = state;
        Ok(0)
    }

    pub(crate) fn clear_text_rows(&mut self, handle: i32, graphics: &mut Graphics) -> bool {
        let Some(list) = self.text_lists.get_mut(&handle) else {
            return false;
        };
        for row in std::mem::take(&mut list.rows) {
            self.free(row, graphics);
        }
        true
    }

    pub(crate) fn set_command(&mut self, handle: i32, command: i32) {
        if let Some(button) = self.buttons.get_mut(&handle) {
            button.command = command;
        }
        if let Some(scroll) = self.scroll_controls.get_mut(&handle) {
            scroll.command = command;
        }
        if let Some(hotspot) = self.hotspots.get_mut(&handle) {
            hotspot.command = command;
        }
        if let Some(list) = self.text_lists.get_mut(&handle) {
            list.command = command;
            for (index, id) in list.rows.iter().enumerate() {
                if let Some(row) = self.buttons.get_mut(id) {
                    row.command = if command < 0 {
                        -1
                    } else {
                        command.saturating_add(index as i32)
                    };
                }
            }
        }
    }

    pub(crate) fn set_tooltip(&mut self, handle: i32, text: Vec<u8>) {
        if let Some(button) = self.buttons.get_mut(&handle) {
            button.tooltip = text;
        }
    }

    pub(crate) fn set_enabled(&mut self, handle: i32, enabled: bool) -> i32 {
        if let Some(hotspot) = self.hotspots.get_mut(&handle) {
            return i32::from(std::mem::replace(&mut hotspot.enabled, enabled) != enabled);
        }
        if let Some(scroll) = self.scroll_controls.get_mut(&handle) {
            return i32::from(std::mem::replace(&mut scroll.enabled, enabled) != enabled);
        }
        let Some(button) = self.buttons.get_mut(&handle) else {
            return 0;
        };
        i32::from(std::mem::replace(&mut button.enabled, enabled) != enabled)
    }

    pub(crate) fn enabled(&self, handle: i32) -> bool {
        if let Some(hotspot) = self.hotspots.get(&handle) {
            return hotspot.enabled;
        }
        if let Some(scroll) = self.scroll_controls.get(&handle) {
            return scroll.enabled;
        }
        self.buttons
            .get(&handle)
            .is_some_and(|button| button.enabled)
    }

    pub(crate) fn image_handle(&self, handle: i32, atlas: bool) -> i32 {
        if handle == 0 {
            return -1;
        }
        if let Some(control) = self.scroll_controls.get(&handle) {
            return if atlas { control.bitmap } else { handle };
        }
        self.buttons
            .get(&handle)
            .map_or(0, |button| if atlas { button.atlas } else { handle })
    }

    pub(crate) fn rectangular_hit(&mut self, handle: i32, enable: bool) -> i32 {
        let Some(button) = self.buttons.get_mut(&handle) else {
            return -1;
        };
        button.rectangular_hit = enable;
        0
    }

    pub(crate) fn set_control_navigation(&mut self, handle: i32, neighbors: [i32; 4]) -> i32 {
        let Some(button) = self.buttons.get_mut(&handle) else {
            return 0;
        };
        button.neighbors = neighbors;
        1
    }

    pub(crate) fn selection_state(&self, handle: i32) -> i32 {
        if let Some(list) = self.text_lists.get(&handle) {
            return list.rows.len() as i32;
        }
        self.buttons.get(&handle).map_or(-1, |button| {
            if let Some(list) = &button.selection_list {
                return list.index.map_or(-1, |index| index as i32);
            }
            button.slider.as_ref().map_or_else(
                || {
                    if button.kind >= 4 {
                        i32::from(button.selected)
                    } else {
                        -1
                    }
                },
                |slider| slider.value,
            )
        })
    }

    pub(crate) fn radio_selection(&mut self, handle: i32, index: i32) -> i32 {
        let Some(button) = self.buttons.get(&handle).filter(|button| button.kind >= 4) else {
            return -1;
        };
        let Some(root) = button.radio_root else {
            return 1;
        };
        let count = self
            .buttons
            .values()
            .filter(|member| member.radio_root == Some(root))
            .count();
        if index < 0 || index as usize >= count {
            return 2;
        }
        for (member_index, member) in self
            .buttons
            .values_mut()
            .filter(|member| member.radio_root == Some(root))
            .enumerate()
        {
            member.selected = member_index == index as usize;
        }
        0
    }

    fn toggle_button(&mut self, owner: i32, read: &mut BTreeSet<(u8, u16)>) {
        if let Some(key) = self.text_lists.values().find_map(|list| {
            let row = list.rows.iter().position(|&id| id == owner)?;
            list.choice_key(row)
        }) {
            read.insert(key);
        }
        let Some(button) = self
            .buttons
            .get_mut(&owner)
            .filter(|button| button.kind >= 4)
        else {
            return;
        };
        if let Some(root) = button.radio_root {
            for (&handle, member) in &mut self.buttons {
                if member.radio_root == Some(root) {
                    member.selected = handle == owner;
                }
            }
        } else {
            button.selected = !button.selected;
        }
    }

    pub(crate) fn update(
        &mut self,
        input: &mut Input,
        graphics: &mut Graphics,
        read: &mut BTreeSet<(u8, u16)>,
    ) -> io::Result<i32> {
        let routed = self.routed_buttons();
        let visible =
            |handle: i32, button: &Button| button.enabled && graphics.texture_visible(handle);
        let (press, release) = input.take_primary_edges();
        let focus_changed = self.pointer.replace(input.pointer) != Some(input.pointer);
        if focus_changed || press.is_some() {
            self.focus = self.hit_button(&routed, graphics, input.pointer);
        }
        let pressed = press.map(|point| {
            if point == input.pointer {
                self.focus
            } else {
                self.hit_button(&routed, graphics, point)
            }
        });
        let arrow = input.first_action(0, 4, true);
        let direction = match arrow {
            0 | 2 => -1,
            1 | 3 => 1,
            _ => 0,
        };
        if direction != 0 {
            let active: Vec<_> = routed
                .iter()
                .copied()
                .filter(|&handle| {
                    self.hotspots
                        .get(&handle)
                        .is_some_and(|hotspot| hotspot.enabled)
                        || self.scroll_controls.get(&handle).is_some_and(|scroll| {
                            scroll.enabled && graphics.texture_visible(handle)
                        })
                        || self
                            .buttons
                            .get(&handle)
                            .is_some_and(|button| visible(handle, button))
                })
                .collect();
            if !active.is_empty() {
                let neighbor = self
                    .focus
                    .and_then(|focused| self.buttons.get(&focused))
                    .map(|button| button.neighbors[[2, 3, 0, 1][arrow as usize]])
                    .filter(|neighbor| active.contains(neighbor));
                let index = self
                    .focus
                    .and_then(|handle| active.iter().position(|&id| id == handle));
                self.focus = neighbor.or_else(|| {
                    Some(
                        active[match index {
                            Some(index) => (index as isize + direction)
                                .rem_euclid(active.len() as isize)
                                as usize,
                            None if direction < 0 => active.len() - 1,
                            None => 0,
                        }],
                    )
                });
            }
        }
        let mut event = if direction == 0 { 0 } else { 4 };
        if let Some(target) = pressed {
            self.pressed = target;
            if target.is_some() {
                event = 1;
            }
        }
        if let Some(handle) = self.pressed
            && let Some(button) = self.buttons.get_mut(&handle)
            && let Some(slider) = &mut button.slider
            && (input.mouse(0, false) || release.is_some())
        {
            let handle_size = [button.width, button.height][slider.axis];
            let coordinate =
                release.unwrap_or(input.pointer)[slider.axis].saturating_sub(handle_size / 2);
            let arrow = press.and_then(|[x, y]| {
                let arrows = button.slider_arrows?;
                arrows
                    .iter()
                    .position(|&arrow| graphics.hit_texture(arrow, x, y, false))
            });
            let value = if let Some(arrow) = arrow {
                slider.arrow_pressed = true;
                slider
                    .value
                    .saturating_add(if arrow == 0 { -1 } else { 1 })
                    .clamp(0, slider.maximum)
            } else if slider.arrow_pressed {
                slider.value
            } else {
                slider.value_at(coordinate)
            };
            if release.is_some() {
                slider.arrow_pressed = false;
            }
            if slider.value != value {
                slider.value = value;
                self.command = button.command;
                event = 1;
            }
        }
        if let Some(point) = release {
            if let Some(handle) = self.pressed.take()
                && self.hit_button(&routed, graphics, point) == Some(handle)
                && let Some(command) = self.routed_command(handle, graphics)
            {
                if let Some(list) = self.selection_list(handle)
                    && let Some([x, y, ..]) = graphics.texture_bounds(handle)
                {
                    list.click(point[0].saturating_sub(x), point[1].saturating_sub(y));
                }
                self.toggle_button(handle, read);
                self.command = command;
                event = 1;
            }
        } else if !input.mouse(0, false) {
            self.pressed = None;
        }
        if input.action(4, true) != 0 {
            if let Some((handle, command)) = self.focus.and_then(|id| {
                self.routed_command(id, graphics)
                    .map(|command| (id, command))
            }) {
                self.toggle_button(handle, read);
                self.command = command;
                event = 2;
            }
        }
        self.refresh(graphics)?;
        Ok(event)
    }

    fn hit_button(&self, routed: &[i32], graphics: &Graphics, [x, y]: [i32; 2]) -> Option<i32> {
        routed.iter().copied().find(|&handle| {
            self.hotspots.get(&handle).is_some_and(|hotspot| {
                let [left, top, width, height] = hotspot.rect;
                hotspot.enabled
                    && hotspot.mouse
                    && (left..left.saturating_add(width)).contains(&x)
                    && (top..top.saturating_add(height)).contains(&y)
            }) || self.scroll_controls.get(&handle).is_some_and(|scroll| {
                scroll.enabled
                    && graphics.texture_visible(handle)
                    && graphics.hit_texture(handle, x, y, false)
            }) || self.buttons.get(&handle).is_some_and(|button| {
                button.enabled
                    && graphics.texture_visible(handle)
                    && button.slider.as_ref().map_or_else(
                        || graphics.hit_texture(handle, x, y, !button.rectangular_hit),
                        |slider| {
                            let mut extent = [button.width, button.height];
                            extent[slider.axis] = extent[slider.axis].saturating_add(slider.travel);
                            button.slider_arrows.is_some_and(|arrows| {
                                arrows
                                    .into_iter()
                                    .any(|arrow| graphics.hit_texture(arrow, x, y, false))
                            }) || ((slider.start[0]..slider.start[0].saturating_add(extent[0]))
                                .contains(&x)
                                && (slider.start[1]..slider.start[1].saturating_add(extent[1]))
                                    .contains(&y))
                        },
                    )
            })
        })
    }

    fn routed_command(&self, handle: i32, graphics: &Graphics) -> Option<i32> {
        if let Some(hotspot) = self.hotspots.get(&handle) {
            return (hotspot.enabled && hotspot.can_activate).then_some(hotspot.command);
        }
        if let Some(scroll) = self.scroll_controls.get(&handle) {
            return (scroll.enabled && graphics.texture_visible(handle)).then_some(scroll.command);
        }
        let button = self.buttons.get(&handle)?;
        (button.enabled && graphics.texture_visible(handle)).then_some(button.command)
    }

    fn refresh(&mut self, graphics: &mut Graphics) -> io::Result<()> {
        self.buttons.retain(|&id, button| {
            if graphics.texture_bounds(id).is_some() {
                true
            } else {
                button.release(id, graphics);
                false
            }
        });
        self.routing.retain(|handle| {
            self.buttons.contains_key(handle)
                || self.text_lists.contains_key(handle)
                || self.hotspots.contains_key(handle)
                || self.scroll_controls.contains_key(handle)
        });
        for (&handle, button) in &mut self.buttons {
            if let Some(slider) = &button.slider {
                let [x, y] = slider.position();
                graphics.texture_move(handle, x, y, false);
            }
            let state =
                button.sprite_frame(self.focus == Some(handle), self.pressed == Some(handle));
            if button.frame != state {
                let frame = i32::from(state);
                let [x, y] = if button.vertical_frames {
                    [0, frame * button.height]
                } else {
                    [frame * button.width, 0]
                };
                graphics.set_texture_region(handle, [x, y, x + button.width, y + button.height])?;
                button.frame = state;
            }
        }
        Ok(())
    }

    fn routed_buttons(&self) -> Vec<i32> {
        let mut handles = Vec::new();
        for &handle in &self.routing {
            if let Some(list) = self.text_lists.get(&handle) {
                handles.extend_from_slice(&list.rows);
            } else {
                handles.push(handle);
            }
        }
        handles
    }

    pub(crate) fn load(
        &mut self,
        assets: &mut GameAssets,
        graphics: &mut Graphics,
        resource: &str,
        first_command: i32,
        priority: u32,
        color_keyed: bool,
    ) -> io::Result<i32> {
        self.clear();
        let target = graphics.display();
        if graphics.surface(target).is_err() {
            return Ok(1);
        }
        let resource = member_key(resource)?;
        let (directory, _) = resource.rsplit_once('/').unwrap_or_default();
        let data = match assets.read(&resource, 16 * 1024 * 1024) {
            Ok(data) => data,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(2),
            Err(error) => return Err(error),
        };
        let layout = Lgm::parse(&data)?;
        let color_key = color_keyed.then_some([0, 255, 0]);
        let mut inserted = Vec::with_capacity(layout.controls.len());
        let mut atlases = Vec::with_capacity(layout.controls.len());
        let background = layout
            .background
            .map(|name| load_image(assets, graphics, directory, name, color_key))
            .transpose()?;
        let result = (|| {
            let mut controls = Vec::with_capacity(layout.controls.len());
            let mut buttons = BTreeMap::new();
            let mut radio_group = None;
            for (index, control) in layout.controls.into_iter().enumerate() {
                let frames = match control.kind {
                    1 | 2 => 3 + u8::from(control.states == 4),
                    3 => 2 + u8::from(control.states == 3),
                    4 => 6 + 2 * u8::from(control.states == 8),
                    5 => 4 + 2 * u8::from(control.states == 8),
                    6 | 8 => 4 + 2 * u8::from(control.states == 6),
                    7 | 9 => 3 + 2 * u8::from(control.states == 5),
                    _ => unreachable!("checked by LGM parser"),
                };
                let atlas = load_image(assets, graphics, directory, control.image, color_key)?;
                atlases.push(atlas);
                let surface = graphics.surface(atlas)?;
                let width = (surface.width / u32::from(frames)) as i32;
                let height = surface.height as i32;
                let texture = graphics.texture_from_surface(
                    atlas,
                    Some([0, 0, width, height]),
                    [i32::from(control.x), i32::from(control.y)],
                )?;
                inserted.push(texture);
                graphics.show_texture(texture, control.visible);
                graphics.texture_opacity(texture, control.opacity);
                if graphics.attach_layer(target, texture, priority, 0, self.overlay, false) != 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid Lucifen menu target",
                    ));
                }
                controls.push(MenuControl {
                    handle: texture,
                    extent: control.extent,
                    states: control.states,
                });
                let radio_root = if (6..=9).contains(&control.kind) {
                    let root = radio_group
                        .filter(|&(kind, _)| kind == control.kind)
                        .map_or(texture, |(_, root)| root);
                    radio_group = Some((control.kind, root));
                    Some(root)
                } else {
                    radio_group = None;
                    None
                };
                buttons.insert(
                    texture,
                    Button {
                        group: self.current_group,
                        atlas,
                        owns_atlas: true,
                        width,
                        height,
                        frames,
                        vertical_frames: false,
                        kind: control.kind,
                        frame: 0,
                        enabled: true,
                        rectangular_hit: color_keyed,
                        neighbors: [0; 4],
                        selected: radio_root == Some(texture),
                        radio_root,
                        command: if first_command < 0 {
                            -1
                        } else {
                            first_command.saturating_add(index as i32)
                        },
                        tooltip: Vec::new(),
                        slider: None,
                        slider_arrows: None,
                        selection_list: None,
                    },
                );
            }
            if let Some(background) = background {
                graphics.set_background_image(target, background, [0, 0], false)?;
            }
            Ok::<_, io::Error>((controls, buttons))
        })();
        if let Some(background) = background {
            graphics.free(background);
        }
        match result {
            Ok((controls, buttons)) => {
                self.routing
                    .extend(controls.iter().map(|control| control.handle));
                self.controls = controls;
                self.buttons.extend(buttons);
                Ok(0)
            }
            Err(error) => {
                for texture in inserted {
                    graphics.free_texture(texture);
                }
                for atlas in atlases {
                    graphics.free(atlas);
                }
                Err(error)
            }
        }
    }
}

impl TextList {
    fn choice_key(&self, row: usize) -> Option<(u8, u16)> {
        let (group, base) = self.annotation_key?;
        Some((group, base.wrapping_add(row as u16)))
    }

    pub(crate) fn next_choice_key(&self) -> Option<(u8, u16)> {
        self.choice_key(self.rows.len())
    }

    fn position_rows(&self, graphics: &mut Graphics) {
        let [_, height, gap] = self.layout;
        let span = i64::from(height) + i64::from(gap);
        let total = i64::from(height) + span * self.rows.len().saturating_sub(1) as i64;
        let top = i64::from(self.position[1]) - total / 2;
        for (index, &texture) in self.rows.iter().enumerate() {
            let y = (top + span * index as i64).clamp(i64::from(i32::MIN), i64::from(i32::MAX));
            graphics.texture_move(texture, self.position[0], y as i32, false);
        }
    }
}

fn load_image(
    assets: &mut GameAssets,
    graphics: &mut Graphics,
    directory: &str,
    name: &[u8],
    color_key: Option<[u8; 3]>,
) -> io::Result<i32> {
    let name = encoding_rs::SHIFT_JIS
        .decode_without_bom_handling_and_without_replacement(name)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Lucifen menu image name",
            )
        })?;
    let bytes = assets.read(&format!("{directory}/{name}"), 64 * 1024 * 1024)?;
    graphics.load_image(&bytes, color_key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use shinki_emu_sdk::runtime::{KeyState, PointerButton, RuntimeEvent};

    fn menu() -> Menu {
        let mut menu = Menu::default();
        for (id, left) in [(1, 0), (2, 10)] {
            menu.hotspots.insert(
                id,
                Hotspot {
                    group: Word::Integer(0),
                    rect: [left, 0, 10, 10],
                    center: [left + 5, 5],
                    mouse: true,
                    can_activate: true,
                    enabled: true,
                    command: id,
                },
            );
            assert_eq!(menu.attach_input(id, i32::MAX), 0);
        }
        menu
    }

    fn primary(input: &mut Input, x: f32, state: KeyState) {
        input.event(RuntimeEvent::PointerMove { x, y: 5.0 });
        input.event(RuntimeEvent::PointerButton {
            button: PointerButton::Primary,
            state,
        });
    }

    #[test]
    fn dragging_slider_updates_value_and_keeps_capture_beyond_track() {
        let mut menu = Menu::default();
        let mut graphics = Graphics::open(80, 20).unwrap();
        let atlas = graphics.create(7, 21).unwrap();
        let slider = menu
            .create_direct_button(
                DirectButton {
                    atlas,
                    owns_atlas: true,
                    position: [2, 1],
                    frames: 3,
                    vertical_frames: true,
                    kind: 1,
                    blend: 0,
                    priority: 0,
                },
                &mut graphics,
            )
            .unwrap();
        assert_eq!(menu.set_slider_range(slider, 40, 100, &mut graphics), 0);
        assert_eq!(menu.attach_input(slider, 0), 0);
        menu.set_command(slider, 20);
        let mut input = Input::default();
        let mut read = BTreeSet::new();
        primary(&mut input, 5.0, KeyState::Pressed);
        menu.update(&mut input, &mut graphics, &mut read).unwrap();
        input.next_tick();
        input.event(RuntimeEvent::PointerMove { x: 65.0, y: 15.0 });
        menu.update(&mut input, &mut graphics, &mut read).unwrap();
        assert_eq!(menu.selection_state(slider), 100);
        assert_eq!(menu.take_command(), 20);
        assert_eq!(graphics.texture_bounds(slider), Some([42, 1, 49, 8]));

        primary(&mut input, 0.0, KeyState::Released);
        menu.update(&mut input, &mut graphics, &mut read).unwrap();
        assert_eq!(menu.selection_state(slider), 0);
        assert_eq!(menu.take_command(), 20);
    }

    #[test]
    fn vertical_slider_arrow_steps_without_jumping_to_the_bottom() {
        let mut menu = Menu::default();
        let mut graphics = Graphics::open(50, 70).unwrap();
        let atlas = graphics.create(24, 8).unwrap();
        let thumb = menu
            .create_direct_button(
                DirectButton {
                    atlas,
                    owns_atlas: true,
                    position: [8, 1],
                    frames: 3,
                    vertical_frames: false,
                    kind: 1,
                    blend: 0,
                    priority: 0,
                },
                &mut graphics,
            )
            .unwrap();
        let arrow = graphics.create(16, 8).unwrap();
        let up = menu
            .create_slider_arrow(arrow, 2, [8, 1], 0, &mut graphics)
            .unwrap();
        let down = menu
            .create_slider_arrow(arrow, 2, [8, 1], 0, &mut graphics)
            .unwrap();
        menu.set_slider_arrows(thumb, [up, down]);
        assert_eq!(menu.set_slider_range(thumb, 60, 100, &mut graphics), 0);
        assert_eq!(menu.attach_input(thumb, 0), 0);
        menu.set_command(thumb, 20);
        let mut input = Input::default();
        input.event(RuntimeEvent::PointerMove { x: 12.0, y: 56.0 });
        for state in [KeyState::Pressed, KeyState::Released] {
            input.event(RuntimeEvent::PointerButton {
                button: PointerButton::Primary,
                state,
            });
        }
        menu.update(&mut input, &mut graphics, &mut BTreeSet::new())
            .unwrap();
        assert_eq!(menu.selection_state(thumb), 1);
        assert_eq!(menu.take_command(), 20);
    }

    #[test]
    fn batched_primary_click_uses_both_endpoints_and_activates_once() {
        let mut menu = menu();
        let mut input = Input::default();
        let mut graphics = Graphics::open(20, 10).unwrap();
        let mut read = BTreeSet::new();
        primary(&mut input, 5.0, KeyState::Pressed);
        primary(&mut input, 15.0, KeyState::Released);
        menu.update(&mut input, &mut graphics, &mut read).unwrap();
        input.next_tick();
        menu.update(&mut input, &mut graphics, &mut read).unwrap();
        assert_eq!(menu.take_command(), -1);

        primary(&mut input, 15.0, KeyState::Pressed);
        primary(&mut input, 15.0, KeyState::Released);
        input.event(RuntimeEvent::PointerMove { x: 5.0, y: 5.0 });
        menu.update(&mut input, &mut graphics, &mut read).unwrap();
        assert_eq!(menu.take_command(), 2);
        menu.update(&mut input, &mut graphics, &mut read).unwrap();
        assert_eq!(menu.take_command(), -1);
    }

    #[test]
    fn primary_release_survives_a_frame_after_the_menu_observes_the_press() {
        let mut menu = menu();
        let mut input = Input::default();
        let mut graphics = Graphics::open(20, 10).unwrap();
        let mut read = BTreeSet::new();
        primary(&mut input, 5.0, KeyState::Pressed);
        menu.update(&mut input, &mut graphics, &mut read).unwrap();
        input.next_tick();

        primary(&mut input, 5.0, KeyState::Released);
        input.next_tick();
        menu.update(&mut input, &mut graphics, &mut read).unwrap();
        assert_eq!(menu.take_command(), 1);
    }

    #[test]
    fn focus_loss_cancels_primary_press_even_if_pointer_returns_before_poll() {
        let mut menu = menu();
        let mut input = Input::default();
        let mut graphics = Graphics::open(20, 10).unwrap();
        let mut read = BTreeSet::new();
        primary(&mut input, 5.0, KeyState::Pressed);
        menu.update(&mut input, &mut graphics, &mut read).unwrap();
        input.next_tick();

        input.event(RuntimeEvent::WindowFocused { focused: false });
        input.event(RuntimeEvent::WindowFocused { focused: true });
        primary(&mut input, 5.0, KeyState::Released);
        menu.update(&mut input, &mut graphics, &mut read).unwrap();
        assert_eq!(menu.take_command(), -1);
    }
}

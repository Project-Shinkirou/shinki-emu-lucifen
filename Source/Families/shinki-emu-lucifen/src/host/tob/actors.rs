use super::{Host, TobExecution, actor_position};
use crate::effects::SpritePlacement;
use crate::{Graphics, graphics::BitmapTarget};
use shinki_emu_lucifen_formats::TobOperand;
use std::io;

const BACK_ACTOR_PRIORITY: u32 = 2005;
const FRONT_ACTOR_PRIORITY: u32 = 2000;

#[derive(Clone, Copy, Default)]
pub(in crate::host) struct Actor {
    pub(super) staged: Option<i32>,
    pub(super) visible: Option<i32>,
    pub(super) motion: Option<i32>,
}

pub(super) enum ActorEdit {
    Pose { bitmap: i32, anchor: i32 },
    Hide,
}

#[derive(Default)]
pub(super) struct PreparedScene {
    actors: [Option<ActorEdit>; 5],
    placement: Vec<PreparedPlacement>,
}

enum PreparedPlacement {
    Position(usize, String),
    Motion {
        position: usize,
        slot: usize,
        path: String,
        duration: u32,
    },
    Anchor {
        slot: usize,
        edge: i32,
        outside: bool,
    },
    Order {
        slot: usize,
        back: bool,
    },
}

impl ActorEdit {
    fn release(self, host: &mut Host) {
        if let Self::Pose { bitmap, .. } = self {
            host.graphics.free(bitmap);
        }
    }
}

impl PreparedScene {
    fn release(self, host: &mut Host) {
        for actor in self.actors.into_iter().flatten() {
            actor.release(host);
        }
    }
}

impl TobExecution {
    pub(super) fn filter_actor_bitmap(
        &self,
        host: &mut Host,
        position: usize,
        slot: usize,
        prepared: bool,
        filter: impl FnOnce(&mut Graphics, i32),
    ) -> io::Result<()> {
        if prepared {
            let bitmap = self
                .prepared_scene
                .as_ref()
                .and_then(|scene| match scene.actors[slot].as_ref()? {
                    ActorEdit::Pose { bitmap, .. } => Some(*bitmap),
                    ActorEdit::Hide => None,
                })
                .ok_or_else(|| {
                    self.unsupported(position, "actor filter without a prepared pose")
                })?;
            filter(&mut host.graphics, bitmap);
            return Ok(());
        }
        let actor = &host.tob_actors[slot];
        let texture = actor
            .staged
            .or(actor.visible)
            .ok_or_else(|| self.unsupported(position, "actor filter without a live pose"))?;
        let bitmap = host
            .graphics
            .clone_bitmap_target(BitmapTarget::Texture(texture))?;
        if bitmap == 0 {
            return Err(self.unsupported(position, "invalid actor filter bitmap"));
        }
        filter(&mut host.graphics, bitmap);
        let result = host.graphics.rebind_texture(texture, bitmap, None);
        host.graphics.free(bitmap);
        if result? != 0 {
            return Err(self.unsupported(position, "could not apply actor filter"));
        }
        Ok(())
    }

    fn load_pose(&self, host: &mut Host, position: usize, pose: &[u8]) -> io::Result<i32> {
        let pose = pose.strip_suffix(&[0]).unwrap_or(pose);
        if pose.is_empty()
            || !pose
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        {
            return Err(self.unsupported(position, "invalid character pose name"));
        }
        let pose = std::str::from_utf8(pose).expect("ASCII pose name");
        let image = host
            .game
            .assets_mut()
            .read(&format!("chr/{pose}.elg"), 64 * 1024 * 1024)?;
        host.graphics.load(&image)
    }

    pub(super) fn load_live_pose(
        &self,
        host: &mut Host,
        position: usize,
        slot: usize,
        pose: &TobOperand<'_>,
        anchor: i32,
    ) -> io::Result<()> {
        let TobOperand::Bytes(pose) = pose else {
            return host.apply_tob_actor_edit(host.graphics.display(), slot, &ActorEdit::Hide);
        };
        let bitmap = self.load_pose(host, position, pose)?;
        let image = host.graphics.surface(bitmap)?;
        let (x, y) = image.origin;
        let origin = [i32::from(x), i32::from(y)];
        let viewport = [host.system.width as i32, host.system.height as i32];
        let explicit = actor_position(viewport, origin, image.width as i32, anchor, false);
        let position = host.tob_actors[slot]
            .visible
            .filter(|_| anchor == -1)
            .and_then(|texture| host.graphics.sprite_geometry(texture))
            .map_or(explicit, |geometry| preserve_actor_offset(origin, geometry));
        let texture = host.graphics.texture_from_surface(bitmap, None, position);
        host.graphics.free(bitmap);
        if let Some(old) = host.tob_actors[slot].staged.replace(texture?) {
            host.graphics.free_texture(old);
        }
        Ok(())
    }

    pub(super) fn read_pose_edit(
        &self,
        host: &mut Host,
        position: usize,
        pose: &TobOperand<'_>,
        anchor: i32,
    ) -> io::Result<ActorEdit> {
        Ok(match pose {
            TobOperand::Bytes(pose) => ActorEdit::Pose {
                bitmap: self.load_pose(host, position, pose)?,
                anchor,
            },
            TobOperand::Omitted => ActorEdit::Hide,
            _ => return Err(self.unsupported(position, "invalid prepared pose")),
        })
    }

    pub(super) fn prepare_pose(&mut self, host: &mut Host, slot: usize, edit: ActorEdit) {
        let scene = self
            .prepared_scene
            .get_or_insert_with(PreparedScene::default);
        if let Some(old) = scene.actors[slot].replace(edit) {
            old.release(host);
        }
    }

    pub(super) fn prepare_hide_all_actors(&mut self, host: &mut Host) {
        for slot in 0..host.tob_actors.len() {
            self.prepare_pose(host, slot, ActorEdit::Hide);
        }
    }

    pub(super) fn prepare_actor_order(&mut self, slot: usize, back: bool) {
        self.prepared_scene
            .get_or_insert_with(PreparedScene::default)
            .placement
            .push(PreparedPlacement::Order { slot, back });
    }

    pub(super) fn prepare_actor_position(&mut self, slot: usize, path: String) {
        self.prepared_scene
            .get_or_insert_with(PreparedScene::default)
            .placement
            .push(PreparedPlacement::Position(slot, path));
    }

    pub(super) fn prepare_actor_anchor(&mut self, slot: usize, edge: i32, outside: bool) {
        self.prepared_scene
            .get_or_insert_with(PreparedScene::default)
            .placement
            .push(PreparedPlacement::Anchor {
                slot,
                edge,
                outside,
            });
    }

    pub(super) fn discard_prepared_scene(&mut self, host: &mut Host) {
        if let Some(scene) = self.prepared_scene.take() {
            scene.release(host);
        }
    }

    pub(super) fn prepare_actor_motion(
        &mut self,
        position: usize,
        slot: usize,
        path: String,
        duration: u32,
    ) {
        self.prepared_scene
            .get_or_insert_with(PreparedScene::default)
            .placement
            .push(PreparedPlacement::Motion {
                position,
                slot,
                path,
                duration,
            });
    }

    pub(super) fn apply_prepared_scene(&mut self, host: &mut Host) -> io::Result<()> {
        let Some(mut scene) = self.prepared_scene.take() else {
            return Ok(());
        };
        let target = host.graphics.display();
        for slot in 0..scene.actors.len() {
            if let Some(edit) = scene.actors[slot].take() {
                let result = host.apply_tob_actor_edit(target, slot, &edit);
                edit.release(host);
                if let Err(error) = result {
                    scene.release(host);
                    return Err(error);
                }
            }
        }
        for placement in scene.placement {
            match placement {
                PreparedPlacement::Position(slot, path) => {
                    host.place_prepared_actor(slot, &path)?
                }
                PreparedPlacement::Motion {
                    position,
                    slot,
                    path,
                    duration,
                } => {
                    self.move_actor(host, position, slot, &path, duration)?;
                }
                PreparedPlacement::Anchor {
                    slot,
                    edge,
                    outside,
                } => {
                    if !host.place_tob_actor_on_edge(slot, edge, outside) {
                        return Err(self.unsupported(
                            self.offset,
                            "prepared character positioning without a pose",
                        ));
                    }
                }
                PreparedPlacement::Order { slot, back } => {
                    if let Some(texture) = host.tob_actors[slot].visible {
                        let priority = if back {
                            BACK_ACTOR_PRIORITY
                        } else {
                            FRONT_ACTOR_PRIORITY
                        };
                        host.graphics
                            .move_layer(target, texture, priority, false, back);
                    }
                }
            }
        }
        Ok(())
    }
}

impl Host {
    pub(super) fn place_tob_actor_on_edge(
        &mut self,
        slot: usize,
        edge: i32,
        outside: bool,
    ) -> bool {
        let actor = &self.tob_actors[slot];
        let Some(texture) = actor.staged.or(actor.visible) else {
            return false;
        };
        let Some(image) = self.graphics.bitmap(BitmapTarget::Texture(texture)) else {
            return false;
        };
        // The sibling position routine adds the bitmap origin to the viewport anchor.
        let (x, y) = image.origin;
        let [x, y] = actor_position(
            [self.system.width as i32, self.system.height as i32],
            [i32::from(x), i32::from(y)],
            image.width as i32,
            edge,
            outside,
        );
        self.graphics.texture_move(texture, x, y, false);
        true
    }

    fn place_prepared_actor(&mut self, slot: usize, path: &str) -> io::Result<()> {
        let actor = &mut self.tob_actors[slot];
        let Some(texture) = actor.visible else {
            return Ok(());
        };
        if let Some(motion) = actor.motion.take() {
            self.effects.stop(motion, &mut self.graphics);
        }
        let Some(geometry) = self.graphics.sprite_geometry(texture) else {
            return Ok(());
        };
        let placement = SpritePlacement::parse(path, geometry)?;
        let [x, y] = placement.position;
        self.graphics.texture_move(texture, x, y, false);
        self.graphics.transform_sprite(
            texture,
            placement.scale.unwrap_or(geometry.scale),
            placement.turns.unwrap_or(geometry.turns),
        );
        if placement.opacity >= 0 {
            self.graphics
                .texture_opacity(texture, placement.opacity as u8);
        }
        self.graphics.set_sprite_plane(texture, placement.plane);
        Ok(())
    }

    fn apply_tob_actor_edit(
        &mut self,
        target: i32,
        slot: usize,
        edit: &ActorEdit,
    ) -> io::Result<()> {
        let actor = &mut self.tob_actors[slot];
        if let Some(motion) = actor.motion.take() {
            self.effects.stop(motion, &mut self.graphics);
        }
        if let Some(staged) = actor.staged.take() {
            self.graphics.free_texture(staged);
        }
        let ActorEdit::Pose { bitmap, anchor } = *edit else {
            if let Some(texture) = actor.visible.take() {
                self.graphics.free_texture(texture);
            }
            return Ok(());
        };
        let image = self.graphics.surface(bitmap)?;
        let origin = [i32::from(image.origin.0), i32::from(image.origin.1)];
        let viewport = [self.system.width as i32, self.system.height as i32];
        let mut position = actor_position(viewport, origin, image.width as i32, anchor, false);
        if let Some(texture) = actor.visible
            && let Some(previous) = self.graphics.sprite_geometry(texture)
        {
            if anchor == -1 {
                position = preserve_actor_offset(origin, previous);
            }
            if self
                .graphics
                .rebind_texture(texture, bitmap, Some((None, position)))?
                == 0
            {
                return Ok(());
            }
        }
        let texture = self.graphics.texture_from_surface(bitmap, None, position)?;
        let priority = self
            .graphics
            .sprite_move_priorities
            .get_or_insert([2000, 2006])[0];
        let priority = priority.saturating_add(1 + slot as i32) as u32;
        if self
            .graphics
            .attach_layer(target, texture, priority, 0, false, false)
            != 0
        {
            self.graphics.free_texture(texture);
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid prepared character layer",
            ));
        }
        if let Some(old) = actor.visible.replace(texture) {
            self.graphics.free_texture(old);
        }
        Ok(())
    }
}

fn preserve_actor_offset(origin: [i32; 2], previous: crate::graphics::SpriteGeometry) -> [i32; 2] {
    std::array::from_fn(|axis| {
        origin[axis].saturating_add(previous.position[axis].saturating_sub(previous.origin[axis]))
    })
}

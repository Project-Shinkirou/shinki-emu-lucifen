use super::{Draw, Surface, sprite_pivot};
use roukaku_byte_source::OwnedByteBuffer;
use roukaku_media_core::{
    BlendMode, OwnedPixelBuffer, RectI, SceneCommand, TextureFrame, Transform2D,
};
use roukaku_platform::SceneFrame;
use shinki_emu_abi::{
    Extent, GPU_ASSET_FILTER_ALPHA_SAFE, GPU_ASSET_FILTER_OPAQUE, GPU_MAX_IMAGE_BYTES,
    MAX_RENDER_EXTENT,
};
use shinki_emu_sdk::{
    SceneTextureResidency, StageCanvas,
    gpu_scene::{GpuSceneHost, SceneOutput, SceneRequirements},
    native_wgpu_instance,
    runtime::SessionError,
};
use std::{collections::BTreeSet, io, sync::Arc};

pub(super) struct Renderer {
    output: SceneOutput,
    textures: SceneTextureResidency,
    sequence: u64,
}

impl Renderer {
    pub(super) fn open(
        host: Option<GpuSceneHost>,
        raster: Extent,
    ) -> io::Result<Option<Box<Self>>> {
        let output = if let Some(host) = host {
            SceneOutput::try_hosted(Some(host), SceneRequirements::Sprites)
        } else {
            // Explicit offscreen rendering is used by renderer tests.
            let instance = native_wgpu_instance()
                .map_err(|error| SessionError::new("LUCIFEN_GPU_INSTANCE", error.to_string()));
            instance.and_then(SceneOutput::offscreen).map(Some)
        }
        .map_err(io::Error::other)?;
        let Some(output) = output else {
            return Ok(None);
        };
        output.validate_raster(raster).map_err(io::Error::other)?;
        Ok(Some(Box::new(Self {
            output,
            textures: SceneTextureResidency::default(),
            sequence: 0,
        })))
    }

    pub(super) fn present_native(
        &mut self,
        canvas: StageCanvas,
        image: Arc<Surface>,
    ) -> io::Result<Option<Surface>> {
        // Keep the hosted frame extent stable for pointer coordinates. The
        // intermediate comes from the native canvas, and the stage scales it.
        let draw = Draw {
            transient: true,
            ..Draw::image(&image, [0, 0], None)
        };
        self.render(canvas, std::iter::once(&draw))
    }

    fn next_sequence(&mut self) -> io::Result<u64> {
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| io::Error::other("Lucifen GPU frame sequence overflow"))?;
        Ok(self.sequence)
    }

    pub(super) fn render<'a>(
        &mut self,
        canvas: StageCanvas,
        draws: impl Iterator<Item = &'a Draw>,
    ) -> io::Result<Option<Surface>> {
        let commands = prepare_scene(
            &mut self.textures,
            canvas,
            draws,
            self.output.supports_asset_filter(),
            |resource, source, pixels, target, flags| {
                self.output
                    .register_filtered_asset(resource, source, pixels, target, flags)
                    .map_err(io::Error::other)
            },
        )?;
        let sequence = self.next_sequence()?;
        let raster = canvas.raster();
        let logical = canvas.logical();
        let pixels = self
            .output
            .submit(
                &SceneFrame {
                    sequence,
                    width: raster.width,
                    height: raster.height,
                    clear_rgba: [0, 0, 0, 255],
                    commands,
                    semantics: None,
                },
                Extent {
                    width: logical.width,
                    height: logical.height,
                },
            )
            .map_err(io::Error::other)?;
        pixels
            .map(|pixels| {
                if pixels.len() != raster.width as usize * raster.height as usize * 4 {
                    return Err(io::Error::other("invalid Lucifen GPU readback size"));
                }
                Ok(Surface {
                    width: raster.width,
                    height: raster.height,
                    origin: (0, 0),
                    pixels: pixels.as_ref().to_vec(),
                    indices: None,
                    group: 0,
                })
            })
            .transpose()
    }
}

fn texture_command(index: usize, draw: &Draw) -> Option<(SceneCommand, RectI)> {
    let [x, y, width, height] = draw.destination;
    let [left, top, right, bottom] = draw.source;
    if width <= 0 || height <= 0 || right <= left || bottom <= top || draw.opacity == Some(0) {
        return None;
    }
    let l = left.max(0);
    let t = top.max(0);
    let r = right.min(i64::from(draw.image.width));
    let b = bottom.min(i64::from(draw.image.height));
    if r <= l || b <= t {
        return None;
    }
    let map_x = |coordinate: i64| {
        x.saturating_add(((coordinate - left) * i64::from(width) / (right - left)) as i32)
    };
    let map_y = |coordinate: i64| {
        y.saturating_add(((coordinate - top) * i64::from(height) / (bottom - top)) as i32)
    };
    let [x, y] = [map_x(l), map_y(t)];
    let w = map_x(r).saturating_sub(x);
    let h = map_y(b).saturating_sub(y);
    if w <= 0 || h <= 0 {
        return None;
    }
    Some((
        SceneCommand::Texture {
            // The draw ID distinguishes instances. Residency uses the immutable pixel owner.
            id: format!("lucifen-draw-{index}"),
            frame: TextureFrame {
                width: draw.image.width,
                height: draw.image.height,
                rgba8: OwnedPixelBuffer::from_owned(OwnedByteBuffer::from_owner(
                    Arc::clone(&draw.image),
                    |surface| surface.pixels(),
                )),
            },
            destination: RectI::new(x, y, w as u32, h as u32),
            opacity: f32::from(draw.opacity.unwrap_or(255)) / 255.0,
            blend: draw.opacity.map_or(BlendMode::Opaque, |_| BlendMode::Alpha),
        },
        RectI::new(l as i32, t as i32, (r - l) as u32, (b - t) as u32),
    ))
}

fn prepare_scene<'a>(
    textures: &mut SceneTextureResidency,
    canvas: StageCanvas,
    draws: impl Iterator<Item = &'a Draw>,
    filtering: bool,
    mut register: impl FnMut(&str, Extent, &OwnedPixelBuffer, Extent, u32) -> io::Result<bool>,
) -> io::Result<Vec<SceneCommand>> {
    let mut commands = vec![
        SceneCommand::PushClip {
            rect: canvas.viewport_rect().map_err(io::Error::other)?,
        },
        SceneCommand::PushTransform {
            transform: canvas.logical_to_raster_transform(),
        },
    ];
    let mut sources = vec![None; commands.len()];
    let filtering = filtering && canvas.logical() != canvas.raster();
    let mut transient = BTreeSet::new();
    for (index, draw) in draws.enumerate() {
        if let Some((command, source)) = texture_command(index, draw) {
            if filtering && draw.transient {
                transient.insert(draw.image.pixels().as_ptr() as usize);
            }
            let rotated = draw.turns.fract() != 0.0;
            if rotated {
                // The runtime composes pushed matrices after the canvas transform.
                // Rotate around the sprite's logical pivot in raster coordinates.
                let stage = canvas.logical_to_raster_transform();
                let [x, y] = sprite_pivot(draw.destination).map(|axis| axis as f32);
                let [px, py] = [stage.m11 * x + stage.tx, stage.m22 * y + stage.ty];
                let (sin, cos) = (draw.turns.fract() as f32 * std::f32::consts::TAU).sin_cos();
                let m12 = sin * stage.m22 / stage.m11;
                let m21 = -sin * stage.m11 / stage.m22;
                commands.push(SceneCommand::PushTransform {
                    transform: Transform2D {
                        m11: cos,
                        m12,
                        m21,
                        m22: cos,
                        tx: px - cos * px - m21 * py,
                        ty: py - m12 * px - cos * py,
                    },
                });
                sources.push(None);
            }
            commands.push(command);
            sources.push(Some(source));
            if rotated {
                commands.push(SceneCommand::PopTransform);
                sources.push(None);
            }
        }
    }
    commands.extend([SceneCommand::PopTransform, SceneCommand::PopClip]);
    sources.extend([None, None]);
    textures
        .prepare_with_sources(&mut commands, &sources)
        .map_err(io::Error::other)?;
    if !filtering {
        return Ok(commands);
    }

    let scale = canvas.logical_to_raster_transform();
    let mut filtered = BTreeSet::new();
    for command in &commands {
        let SceneCommand::UploadTexture { resource_id, frame } = command else {
            continue;
        };
        if transient.contains(&(frame.rgba8.as_ref().as_ptr() as usize)) {
            continue;
        }
        let source_extent = Extent {
            width: frame.width,
            height: frame.height,
        };
        let target = commands
            .iter()
            .filter_map(|command| {
                let SceneCommand::Sprite {
                    texture_id,
                    source: Some(crop),
                    destination,
                    ..
                } = command
                else {
                    return None;
                };
                if texture_id != resource_id {
                    return None;
                }
                // Sprite source coordinates remain in the original texture extent.
                let width =
                    (f64::from(frame.width) * f64::from(destination.width) * f64::from(scale.m11)
                        / f64::from(crop.width))
                    .ceil() as u32;
                let height =
                    (f64::from(frame.height) * f64::from(destination.height) * f64::from(scale.m22)
                        / f64::from(crop.height))
                    .ceil() as u32;
                let width = width.max(frame.width);
                let height = height.max(frame.height);
                ((width > frame.width || height > frame.height)
                    && width <= MAX_RENDER_EXTENT
                    && height <= MAX_RENDER_EXTENT
                    && u64::from(width) * u64::from(height) * 4 <= GPU_MAX_IMAGE_BYTES as u64)
                    .then_some(Extent { width, height })
            })
            .max_by_key(|extent| u64::from(extent.width) * u64::from(extent.height));
        if let Some(target) = target {
            let flags = if frame
                .rgba8
                .as_ref()
                .chunks_exact(4)
                .all(|pixel| pixel[3] == 255)
            {
                GPU_ASSET_FILTER_OPAQUE
            } else {
                GPU_ASSET_FILTER_ALPHA_SAFE
            };
            if register(resource_id, source_extent, &frame.rgba8, target, flags)? {
                filtered.insert(resource_id.clone());
            }
        }
    }
    commands.retain(|command| !matches!(command, SceneCommand::UploadTexture { resource_id, .. } if filtered.contains(resource_id)));
    Ok(commands)
}

#[cfg(test)]
mod tests {
    use super::*;
    use roukaku_media_core::Extent2D;

    #[test]
    fn a_rotated_sprite_emits_a_scoped_transform_in_raster_coordinates() {
        let canvas = StageCanvas::new(Extent2D::new(12, 12), Extent2D::new(24, 24)).unwrap();
        let image = Arc::new(Surface::empty(2, 3).unwrap());
        let mut draw = Draw::image(&image, [4, 3], Some(255));
        draw.turns = 0.25;
        let commands = prepare_scene(
            &mut SceneTextureResidency::default(),
            canvas,
            [&draw].into_iter(),
            false,
            |_, _, _, _, _| Ok(false),
        )
        .unwrap();
        let mut transforms = commands.iter().filter_map(|command| {
            if let SceneCommand::PushTransform { transform } = command {
                Some(*transform)
            } else {
                None
            }
        });
        assert_eq!(
            transforms.next(),
            Some(canvas.logical_to_raster_transform())
        );
        let rotation = transforms.next().unwrap();
        assert!(transforms.next().is_none());
        assert!(rotation.m11.abs() < 0.000_001);
        assert!((rotation.m12 - 1.0).abs() < 0.000_001);
        assert!((rotation.m21 + 1.0).abs() < 0.000_001);
        assert!((rotation.tx - 22.0).abs() < 0.000_01);
        assert!((rotation.ty - 2.0).abs() < 0.000_01);
    }

    #[test]
    fn reordered_layers_reuse_resident_assets_and_release_removed_layers() {
        let canvas = StageCanvas::new(Extent2D::new(4, 4), Extent2D::new(8, 8)).unwrap();
        let mut opaque = Surface::empty(1, 1).unwrap();
        opaque.pixels.copy_from_slice(&[90, 20, 10, 255]);
        let a = Draw::image(&Arc::new(opaque), [0, 0], None);
        let b = Draw::image(&Arc::new(Surface::empty(1, 1).unwrap()), [1, 0], Some(255));
        let sprites = |commands: &[SceneCommand]| {
            commands
                .iter()
                .filter_map(|command| match command {
                    SceneCommand::Sprite { texture_id, .. } => Some(texture_id.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let mut residency = SceneTextureResidency::default();
        let mut registrations = Vec::new();
        let first = prepare_scene(
            &mut residency,
            canvas,
            [&a, &b].into_iter(),
            true,
            |id, src, _, dst, flags| {
                assert_eq!((src.width, src.height, dst.width, dst.height), (1, 1, 2, 2));
                registrations.push((id.to_owned(), flags));
                Ok(flags == GPU_ASSET_FILTER_OPAQUE)
            },
        )
        .unwrap();
        let first_ids = sprites(&first);
        assert_eq!(
            registrations,
            [
                (first_ids[0].clone(), GPU_ASSET_FILTER_OPAQUE),
                (first_ids[1].clone(), GPU_ASSET_FILTER_ALPHA_SAFE),
            ]
        );
        let uploads: Vec<_> = first
            .iter()
            .filter_map(|command| match command {
                SceneCommand::UploadTexture { resource_id, .. } => Some(resource_id),
                _ => None,
            })
            .collect();
        assert_eq!(uploads, [&first_ids[1]]);
        let reordered = prepare_scene(
            &mut residency,
            canvas,
            [&b, &a].into_iter(),
            true,
            |_, _, _, _, _| panic!("registered twice"),
        )
        .unwrap();
        assert_eq!(
            sprites(&reordered),
            [first_ids[1].clone(), first_ids[0].clone()]
        );
        assert!(!reordered.iter().any(|cmd| matches!(
            cmd,
            SceneCommand::UploadTexture { .. } | SceneCommand::ReleaseResource { .. }
        )));
        let remaining = prepare_scene(
            &mut residency,
            canvas,
            [&b].into_iter(),
            true,
            |_, _, _, _, _| panic!("registered twice"),
        )
        .unwrap();
        assert!(remaining.iter().any(|cmd| matches!(cmd, SceneCommand::ReleaseResource { resource_id } if resource_id == &first_ids[0])));
    }
}

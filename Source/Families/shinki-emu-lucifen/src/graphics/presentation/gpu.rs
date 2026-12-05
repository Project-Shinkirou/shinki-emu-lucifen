use super::{Draw, Surface};
use roukaku_byte_source::OwnedByteBuffer;
use roukaku_media_core::{BlendMode, OwnedPixelBuffer, RectI, SceneCommand, TextureFrame};
use roukaku_platform::SceneFrame;
use shinki_emu_abi::Extent;
use shinki_emu_sdk::{
    SceneTextureResidency, StageCanvas,
    gpu_scene::{GpuSceneHost, SceneOutput, SceneRequirements},
    native_wgpu_instance,
    runtime::SessionError,
};
use std::{io, sync::Arc};

pub(super) struct Renderer {
    output: SceneOutput,
    textures: SceneTextureResidency,
    sequence: u64,
}

impl Renderer {
    pub(super) fn open(host: Option<GpuSceneHost>, raster: Extent) -> io::Result<Box<Self>> {
        let output = SceneOutput::open(host, SceneRequirements::Sprites, || {
            native_wgpu_instance()
                .map_err(|error| SessionError::new("LUCIFEN_GPU_INSTANCE", error.to_string()))
        })
        .map_err(io::Error::other)?;
        output.validate_raster(raster).map_err(io::Error::other)?;
        Ok(Box::new(Self {
            output,
            textures: SceneTextureResidency::default(),
            sequence: 0,
        }))
    }

    pub(super) fn render<'a>(
        &mut self,
        canvas: StageCanvas,
        draws: impl Iterator<Item = &'a Draw>,
    ) -> io::Result<Option<Surface>> {
        let mut commands = vec![
            SceneCommand::PushClip {
                rect: canvas.viewport_rect().map_err(io::Error::other)?,
            },
            SceneCommand::PushTransform {
                transform: canvas.logical_to_raster_transform(),
            },
        ];
        let mut sources = vec![None; commands.len()];
        for (index, draw) in draws.enumerate() {
            if let Some((command, source)) = texture_command(index, draw) {
                commands.push(command);
                sources.push(Some(source));
            }
        }
        commands.extend([SceneCommand::PopTransform, SceneCommand::PopClip]);
        sources.extend([None, None]);
        self.textures
            .prepare_with_sources(&mut commands, &sources)
            .map_err(io::Error::other)?;
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| io::Error::other("Lucifen GPU frame sequence overflow"))?;
        let raster = canvas.raster();
        let logical = canvas.logical();
        let pixels = self
            .output
            .submit(
                &SceneFrame {
                    sequence: self.sequence,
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
            id: format!("lucifen-layer-{index}"),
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

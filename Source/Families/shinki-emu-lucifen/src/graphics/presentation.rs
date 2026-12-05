use super::{
    BackgroundRotation, Graphics, MOVE_CURSOR_DOTS, Surface, Texture, draw_scaled_texture,
};
use roukaku_media_core::Extent2D;
use shinki_emu_abi::Extent;
use shinki_emu_sdk::StageCanvas;
use std::{
    io,
    sync::{Arc, LazyLock},
};

#[cfg(not(target_env = "ohos"))]
mod gpu;

pub(crate) struct OutputRequest {
    pub(crate) extent: Extent,
    #[cfg(not(target_env = "ohos"))]
    pub(crate) gpu: Option<Option<shinki_emu_sdk::gpu_scene::GpuSceneHost>>,
}

pub(super) struct Presentation {
    canvas: StageCanvas,
    #[cfg(not(target_env = "ohos"))]
    gpu: Option<Box<gpu::Renderer>>,
    submitted: bool,
}

impl Presentation {
    pub(super) fn has_submitted(&self) -> bool {
        self.submitted
    }

    fn render(&mut self, base: &Draw, layers: &[Draw]) -> io::Result<Option<Arc<Surface>>> {
        #[cfg(not(target_env = "ohos"))]
        if let Some(render) = &mut self.gpu {
            let frame = render.render(self.canvas, std::iter::once(base).chain(layers))?;
            self.submitted = true;
            return Ok(frame.map(Arc::new));
        }

        let viewport = self.canvas.viewport();
        let raster = self.canvas.raster();
        let logical = self.canvas.logical();
        let mut stage = Surface::empty(viewport.width, viewport.height)?;
        let scale = [
            f64::from(viewport.width) / f64::from(logical.width),
            f64::from(viewport.height) / f64::from(logical.height),
        ];
        for draw in std::iter::once(base).chain(layers) {
            let [left, top, width, height] = draw.destination;
            let start = [left, top];
            let end = [left.saturating_add(width), top.saturating_add(height)];
            let point = |point: [i32; 2]| {
                [0, 1].map(|axis| (f64::from(point[axis]) * scale[axis]).round() as i32)
            };
            let start = point(start);
            let end = point(end);
            draw.paint(
                &mut stage,
                start,
                [0, 1].map(|axis| end[axis].saturating_sub(start[axis])),
            );
        }

        let frame = if (viewport.width, viewport.height) == (raster.width, raster.height) {
            stage
        } else {
            let mut frame = Surface::empty(raster.width, raster.height)?;
            for pixel in frame.pixels.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
            frame.composite_region(
                &stage,
                stage.full_region().map(i64::from),
                viewport.x as i32,
                viewport.y as i32,
                None,
            );
            frame
        };
        self.submitted = true;
        Ok(Some(Arc::new(frame)))
    }
}

pub(super) enum SceneSnapshot {
    Bitmap(Arc<Surface>),
    Layers {
        base: Arc<Surface>,
        layers: Vec<Draw>,
    },
}

impl SceneSnapshot {
    pub(super) fn native_bitmap(&self) -> Arc<Surface> {
        match self {
            Self::Bitmap(frame) => Arc::clone(frame),
            Self::Layers { base, layers } => {
                let mut frame = Arc::clone(base);
                for layer in layers {
                    let [x, y, w, h] = layer.destination;
                    layer.paint(Arc::make_mut(&mut frame), [x, y], [w, h]);
                }
                frame
            }
        }
    }
}

#[derive(Clone)]
pub(super) struct Draw {
    image: Arc<Surface>,
    source: [i64; 4],
    destination: [i32; 4],
    opacity: Option<u8>,
    filtered: bool,
}

impl Draw {
    fn image(image: &Arc<Surface>, position: [i32; 2], opacity: Option<u8>) -> Self {
        Self {
            image: Arc::clone(image),
            source: image.full_region().map(i64::from),
            destination: [
                position[0],
                position[1],
                image.width as i32,
                image.height as i32,
            ],
            opacity,
            filtered: false,
        }
    }

    fn texture(texture: &Texture, image: &Arc<Surface>, offset: [i32; 2]) -> Self {
        let ([x, y], [width, height]) = texture.placement();
        Self {
            image: Arc::clone(image),
            source: texture.source_region(),
            destination: [
                x.saturating_add(offset[0]),
                y.saturating_add(offset[1]),
                width,
                height,
            ],
            opacity: Some(texture.opacity),
            filtered: texture.stretch.is_some() && texture.sampling & 0x0f != 0,
        }
    }

    fn movie(image: &Arc<Surface>, [left, top, right, bottom]: [i32; 4], opaque: bool) -> Self {
        let mut draw = Self::image(image, [left, top], (!opaque).then_some(255));
        draw.destination[2] = right.saturating_sub(left);
        draw.destination[3] = bottom.saturating_sub(top);
        draw.filtered = true;
        draw
    }

    fn paint(&self, output: &mut Surface, position: [i32; 2], size: [i32; 2]) {
        draw_scaled_texture(
            &self.image,
            output,
            self.source,
            position,
            size,
            self.opacity,
            self.filtered,
        );
    }
}

impl Graphics {
    pub(crate) fn configure_output(&mut self, request: OutputRequest) -> io::Result<Extent> {
        let native = self.surface(self.base_display)?;
        let logical = Extent2D::new(native.width, native.height);
        let extent = if request.extent == Extent::default() {
            Extent {
                width: logical.width,
                height: logical.height,
            }
        } else {
            request.extent
        };
        let raster = Extent2D::new(extent.width, extent.height);
        let canvas = StageCanvas::new(logical, raster).map_err(io::Error::other)?;
        #[cfg(not(target_env = "ohos"))]
        let gpu = request
            .gpu
            .map(|host| gpu::Renderer::open(host, extent))
            .transpose()?;
        #[cfg(not(target_env = "ohos"))]
        let hardware = gpu.is_some();
        #[cfg(target_env = "ohos")]
        let hardware = false;
        self.presentation = (hardware || logical != raster).then_some(Presentation {
            canvas,
            #[cfg(not(target_env = "ohos"))]
            gpu,
            submitted: false,
        });
        Ok(extent)
    }

    pub(super) fn present_at_output_extent(&mut self) -> io::Result<()> {
        let target = self.display;
        // Native transitions update VM-visible buffers and can depend on the previous pixels.
        if self.transitions.contains_key(&target) {
            self.present_native()?;
            let frame = self
                .presented
                .take()
                .expect("native presentation produced an image");
            let base = Draw::image(&frame, [0, 0], None);
            self.presented = self.presentation.as_mut().unwrap().render(&base, &[])?;
            return Ok(());
        }

        if let Some((image, rect)) = &self.movie_frame
            && self.dialog_frame.is_none()
            && self.move_cursor.is_none()
            && *rect == image.full_region()
            && *rect == self.surface(target)?.full_region()
        {
            let base = Draw::movie(image, *rect, true);
            self.presented = self.presentation.as_mut().unwrap().render(&base, &[])?;
            return Ok(());
        }

        let mut layers = Vec::new();
        let background = self.presentation_background(target, &mut layers)?;
        let base = Draw::image(&background, [0, 0], None);
        self.for_each_layer(target, 0, 0, false, |texture, image, offset| {
            layers.push(Draw::texture(texture, image, offset));
        })?;
        let primary = layers.len();
        self.for_each_layer(target, 0, 0, true, |texture, image, offset| {
            layers.push(Draw::texture(texture, image, offset));
        })?;
        if let Some((image, rect)) = &self.movie_frame {
            layers.push(Draw::movie(image, *rect, false));
        }
        if let Some((image, position)) = &self.dialog_frame {
            layers.push(Draw::image(image, *position, Some(255)));
        }
        if let Some([x, y]) = self.move_cursor {
            layers.push(Draw::image(
                &CURSOR,
                [x.saturating_sub(5), y.saturating_sub(5)],
                Some(255),
            ));
        }
        self.presented = self.presentation.as_mut().unwrap().render(&base, &layers)?;
        layers.truncate(primary);
        self.presented_scene = Some((
            target,
            SceneSnapshot::Layers {
                base: background,
                layers,
            },
        ));
        Ok(())
    }

    fn presentation_background(
        &self,
        target: i32,
        layers: &mut Vec<Draw>,
    ) -> io::Result<Arc<Surface>> {
        if !self.background_warps.contains_key(&target)
            && self
                .scene_offsets
                .get(&target)
                .is_none_or(|offset| offset.primary == [0, 0])
            && let Some(background) = self.backgrounds.get(&target)
            && self
                .hidden_passes
                .get(&target)
                .is_none_or(|hidden| !hidden.background)
            && background.transformed.is_none()
            && background.rotation == BackgroundRotation::default()
            && background.stretch.is_none()
            && background.window.is_none()
        {
            let image = self
                .surfaces
                .get(&background.source)
                .unwrap_or(&background.image);
            layers.push(Draw::image(
                image,
                background.position.map(i32::saturating_neg),
                Some(255),
            ));
            return self.surface(target).cloned();
        }
        self.render_background(target)
    }
}

static CURSOR: LazyLock<Arc<Surface>> = LazyLock::new(|| {
    let mut cursor = Surface::empty(11, 11).unwrap();
    for [x, y, gray] in MOVE_CURSOR_DOTS {
        let at = ((y + 5) * 11 + x + 5) as usize * 4;
        let gray = gray as u8;
        cursor.pixels[at..at + 4].copy_from_slice(&[gray, gray, gray, 255]);
    }
    Arc::new(cursor)
});

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphics::Layer;

    fn stage() -> Graphics {
        let mut graphics = Graphics::open(4, 2).unwrap();
        let target = graphics.display();
        graphics.fill(target, None, [20, 0, 0, 255]);
        for (id, overlay, color) in [
            (100, false, [0, 140, 0, 255]),
            (101, true, [0, 0, 200, 255]),
        ] {
            let mut image = Surface::empty(1, 1).unwrap();
            image.pixels.copy_from_slice(&color);
            graphics.textures.insert(
                id,
                Texture {
                    group: 0,
                    source: None,
                    pixels: Arc::new(image),
                    region: [0, 0, 1, 1],
                    source_offset: [0, 0],
                    position: [1, 0],
                    blend: 0,
                    opacity: 255,
                    visible: true,
                    sampling: 0,
                    stretch: None,
                },
            );
            graphics.layers.insert(
                id,
                Layer {
                    target,
                    group: 0,
                    priority: 0,
                    overlay,
                    order: 0,
                },
            );
        }
        graphics
    }

    fn pixel(image: &Surface, x: usize, y: usize) -> &[u8] {
        &image.pixels[(y * image.width as usize + x) * 4..][..4]
    }

    fn assert_scaled_scene(graphics: &Graphics) {
        let frame = graphics.presented().unwrap();
        assert_eq!((frame.width, frame.height), (12, 12));
        assert_eq!(pixel(frame, 3, 2), [0, 0, 0, 255]);
        assert_eq!(pixel(frame, 2, 4), [20, 0, 0, 255]);
        assert_eq!(pixel(frame, 4, 4), [0, 0, 200, 255]);
        assert_eq!(pixel(frame, 6, 4), [20, 0, 0, 255]);
        let capture = graphics
            .save_thumbnail_source(graphics.display(), false)
            .unwrap()
            .unwrap();
        assert_eq!((capture.width, capture.height), (4, 2));
        assert_eq!(pixel(&capture, 1, 0), [0, 140, 0, 255]);
    }

    #[test]
    fn scaled_cpu_scene_uses_letterbox_and_native_capture_excludes_overlay() {
        let mut graphics = stage();
        graphics
            .configure_output(OutputRequest {
                extent: Extent {
                    width: 12,
                    height: 12,
                },
                #[cfg(not(target_env = "ohos"))]
                gpu: None,
            })
            .unwrap();
        graphics.present_display().unwrap();
        assert_scaled_scene(&graphics);
    }

    #[cfg(not(target_env = "ohos"))]
    #[test]
    #[ignore = "requires the platform's native GPU backend"]
    fn offscreen_gpu_draws_scaled_layers_and_keeps_native_capture() {
        let mut graphics = stage();
        graphics
            .configure_output(OutputRequest {
                extent: Extent {
                    width: 12,
                    height: 12,
                },
                gpu: Some(None),
            })
            .unwrap();
        graphics.present_display().unwrap();
        assert_scaled_scene(&graphics);
    }
}

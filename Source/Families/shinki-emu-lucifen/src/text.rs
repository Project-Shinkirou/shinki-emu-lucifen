use roukaku_core::Hash256;
use roukaku_text::{
    CosmicTextLayoutProvider, FontBindingContext, GlyphResource, LayoutConstraint, OverflowPolicy,
    PackagedFont, TextDirection, TextLayoutConfig, TextLayoutRequest, TextLayoutResult, TextRun,
    UnicodeRange, WrapPolicy,
};
use shinki_emu_sdk::TextScene;
use std::{borrow::Cow, io, sync::Arc};

const JP: &str = "Noto Sans JP";
const SC: &str = "Noto Sans SC";
pub(crate) const FAMILIES: [&str; 2] = [JP, SC];

pub(crate) fn decode_ui_text<'a>(
    bytes: &'a [u8],
    encoding: &'static encoding_rs::Encoding,
) -> Cow<'a, str> {
    use encoding_rs::{GBK, SHIFT_JIS};

    let (preferred, malformed) = encoding.decode_without_bom_handling(bytes);
    if encoding == GBK
        && let Some(japanese) = SHIFT_JIS.decode_without_bom_handling_and_without_replacement(bytes)
        && japanese
            .split(|ch| !('ぁ'..='ゖ').contains(&ch))
            .any(|run| run.chars().take(4).count() == 4)
    {
        // Original title scripts can supply CP932 prompts in a GBK session.
        // A run of full-width hiragana distinguishes these from GBK UI text.
        return japanese;
    }
    if encoding == SHIFT_JIS
        && (malformed
            || preferred
                .chars()
                .any(|ch| ('\u{e000}'..='\u{f8ff}').contains(&ch)))
        && !preferred.chars().any(|ch| ('ぁ'..='ヺ').contains(&ch))
        && let Some(chinese) = GBK.decode_without_bom_handling_and_without_replacement(bytes)
        && chinese
            .chars()
            .filter(|ch| ('\u{3400}'..='\u{9fff}').contains(ch))
            .take(2)
            .count()
            == 2
    {
        return chinese;
    }
    preferred
}

#[derive(Clone)]
pub(crate) struct Font {
    pub family: String,
    pub size: u16,
    pub line_spacing: i32,
    pub foreground: [u8; 3],
    pub shadow: [u8; 3],
    pub effect: (u8, i32, i32),
    pub glyph_capacity: u16,
    pub gradient: Option<[[u8; 3]; 2]>,
    pub bold: bool,
    pub italic: bool,
    pub antialias: bool,
}

pub(crate) struct Text {
    scene: TextScene,
    chinese: bool,
    coverage: Vec<UnicodeRange>,
}

pub(crate) struct NativeTextRaster {
    layout: Arc<TextLayoutResult>,
    origin_carry: [i32; 2],
    tracking_carry: [i32; 2],
}

impl NativeTextRaster {
    pub(crate) fn resources(&self) -> &[GlyphResource] {
        &self.layout.glyph_resources
    }

    pub(crate) fn glyphs(&self) -> impl Iterator<Item = (&str, [i64; 2])> {
        let mut tracking =
            (self.tracking_carry != [0, 0]).then(|| GlyphTracking::new(self.tracking_carry));
        self.layout
            .shaped_runs
            .iter()
            .flat_map(|run| &run.glyphs)
            .filter_map(move |glyph| {
                // Track every shaped glyph, including spaces with no bitmap.
                let offsets = tracking.as_mut().map(|tracking| tracking.next(glyph.line));
                let mut x = glyph.render_x?;
                if let Some([first, second]) = offsets {
                    x = x.saturating_add(first).saturating_add(second);
                }
                Some((
                    glyph.resource_id.as_deref()?,
                    [
                        i64::from(x) + i64::from(self.origin_carry[0]),
                        i64::from(glyph.render_y?) + i64::from(self.origin_carry[1]),
                    ],
                ))
            })
    }
}

struct GlyphTracking {
    spacing: [i32; 2],
    line: Option<u32>,
    index: i32,
}

impl GlyphTracking {
    fn new(spacing: [i32; 2]) -> Self {
        Self {
            spacing,
            line: None,
            index: 0,
        }
    }

    fn next(&mut self, line: u32) -> [i32; 2] {
        if self.line != Some(line) {
            self.line = Some(line);
            self.index = 0;
        }
        let offsets = self.spacing.map(|value| value.saturating_mul(self.index));
        self.index += 1;
        offsets
    }
}

impl Text {
    pub(crate) fn open(chinese: bool) -> io::Result<Self> {
        let context = FontBindingContext {
            target: "shinki-emu-lucifen".into(),
            profile: "lucifen.native".into(),
            default_locale: if chinese { "zh-CN" } else { "ja-JP" }.into(),
        };
        let fonts = [
            (
                JP,
                "asset:/font/emu/noto-sans-jp",
                include_bytes!("../../../../Assets/Fonts/NotoSansJP-Variable.ttf").as_slice(),
            ),
            (
                SC,
                "asset:/font/emu/noto-sans-sc",
                include_bytes!("../../../../Assets/Fonts/NotoSansSC-Variable.ttf").as_slice(),
            ),
        ]
        .into_iter()
        .map(|(family, id, bytes)| {
            Ok(PackagedFont {
                asset_id: id.into(),
                family: family.into(),
                face_index: 0,
                hash: Hash256::from_sha256(bytes),
                license_id: "OFL-1.1".into(),
                subset: None,
                coverage: roukaku_text::font_unicode_coverage(bytes, 0).map_err(layout_error)?,
                targets: vec![context.target.clone()],
                profiles: vec![context.profile.clone()],
                bytes: bytes.to_vec(),
            })
        })
        .collect::<io::Result<Vec<_>>>()?;
        let coverage = fonts
            .iter()
            .flat_map(|font| font.coverage.iter().cloned())
            .collect();
        let provider =
            CosmicTextLayoutProvider::new(context, fonts, TextLayoutConfig::production_defaults())
                .map_err(layout_error)?;
        Ok(Self {
            scene: TextScene::new(provider),
            chinese,
            coverage,
        })
    }

    pub(crate) fn shape(
        &self,
        font: &Font,
        text: String,
        width: u32,
    ) -> io::Result<Arc<TextLayoutResult>> {
        self.shape_with_wrap(font, text, width, WrapPolicy::None)
    }

    pub(crate) fn shape_with_wrap(
        &self,
        font: &Font,
        text: String,
        width: u32,
        wrap: WrapPolicy,
    ) -> io::Result<Arc<TextLayoutResult>> {
        // Script dialogs use Windows paragraph breaks. The SDK indexes source
        // text by LF while its shaper also recognizes CR as a paragraph break.
        let text = if text.contains('\r') {
            text.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            text
        };
        let families = match font.family.as_str() {
            JP => [JP, SC],
            SC => [SC, JP],
            _ if self.chinese => [SC, JP],
            _ => [JP, SC],
        };
        let covered = |value: char| {
            value.is_control()
                || self
                    .coverage
                    .iter()
                    .any(|range| (range.start..=range.end).contains(&(value as u32)))
        };
        let text = if text.chars().all(covered) {
            text
        } else {
            let default_glyph = if covered('\u{fffd}') {
                '\u{fffd}'
            } else {
                '\u{25a1}'
            };
            text.chars()
                .map(|value| if covered(value) { value } else { default_glyph })
                .collect()
        };
        let request = TextLayoutRequest {
            key: "lucifen.native".into(),
            runs: vec![TextRun {
                text,
                language: if self.chinese { "zh-CN" } else { "ja-JP" }.into(),
                script: None,
                direction: TextDirection::LeftToRight,
                ruby: Vec::new(),
                voice: None,
            }],
            constraint: LayoutConstraint {
                rendering_preset: Default::default(),
                raster_scale: 1.0,
                max_width: width.max(1) as f32,
                max_height: None,
                max_lines: None,
                font_size: f32::from(font.size),
                line_height: (i32::from(font.size).saturating_add(font.line_spacing)).max(1) as f32,
                wrap,
                overflow: OverflowPolicy::Clip,
            },
            font_families: families.into_iter().map(str::to_owned).collect(),
            features: Vec::new(),
        };
        self.scene.layout_shared(&request).map_err(layout_error)
    }

    pub(crate) fn rasterize(
        &self,
        layout: Arc<TextLayoutResult>,
        origin: [i32; 2],
        spacing: [i32; 2],
    ) -> io::Result<NativeTextRaster> {
        // The layout is rasterized at 1×. The VM supplies integer pixel
        // offsets, so neither the origin nor tracking changes glyph phase.
        Ok(NativeTextRaster {
            layout,
            origin_carry: origin,
            tracking_carry: spacing,
        })
    }
}

fn layout_error(error: roukaku_media_core::MediaError) -> io::Error {
    let message = match error {
        roukaku_media_core::MediaError::Diagnostics(diagnostics) => {
            diagnostics.into_iter().next().map_or_else(
                || "Lucifen font layout failed".to_owned(),
                |first| format!("{}: {}", first.code, first.message),
            )
        }
        roukaku_media_core::MediaError::Message(message) => message,
    };
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::decode_ui_text;
    use encoding_rs::{GBK, SHIFT_JIS};

    #[test]
    fn legacy_ui_prompts_can_use_a_different_encoding_from_the_story() {
        let japanese = "画面を閉じます。\nよろしいですか？";
        let chinese = "结束游戏。\n是否？";
        let raw_japanese = SHIFT_JIS.encode(japanese).0;
        let raw_chinese = GBK.encode(chinese).0;
        assert_eq!(decode_ui_text(&raw_japanese, GBK), japanese);
        assert_eq!(decode_ui_text(&raw_japanese, SHIFT_JIS), japanese);
        assert_eq!(decode_ui_text(&raw_chinese, GBK), chinese);
        assert_eq!(decode_ui_text(&raw_chinese, SHIFT_JIS), chinese);
        assert_eq!(decode_ui_text(b"OK", GBK), "OK");
    }
}

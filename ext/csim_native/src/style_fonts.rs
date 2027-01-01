// The font metrics stylo asks for — `ex`, `ch`, `cap`, `ic`, and the ascent `font-size-adjust` and a `cap` with no cap
// height fall back on, and the line height `normal` is, which `lh` and `rlh` resolve against — read from the face the
// realm's JS side resolved the family to (`walk::SharedFaces`): its x-height, the advance of its `0`, its cap height,
// the advance of its `水`, and its ascent, descent and line gap. A face not resolved yet is the defaults (a line height
// of 0), noted for the next walk to name — and once it is told, the realm's styles are computed again (`learn_face`).

use style::device::servo::FontMetricsProvider;
use style::font_metrics::FontMetrics;
use style::values::computed::font::{GenericFontFamily, QueryFontMetricsFlags};
use style::values::computed::{CSSPixelLength, Length};

// What the relative units of a style's font are of: its size, and its line height and the metrics of its face as the style
// engine computes `lh`, `ex`, `ch`, `cap` and `ic` by, with their fallbacks (`cap` the ascent, `ic` 1em) — asked where a
// length is resolved out of the style engine, a canvas's `font` (canvas_state.rs `font_base`) and an SVG attribute's
// (svg_lengths.rs). None where the face is not told yet.
pub(crate) fn figures(faces: &crate::walk::SharedFaces, style: &style::properties::ComputedValues) -> Option<crate::cssom_decl::FontBase> {
    use style::values::computed::font::LineHeight;
    let font = style.get_font();
    faces.with(|faces| faces.for_metrics(crate::walk::face_key(font)))?;
    let size = font.font_size.computed_size();
    let provider = Metrics { faces: faces.clone() };
    let metrics = provider.query_font_metrics(false, font, size, QueryFontMetricsFlags::NEEDS_CH | QueryFontMetricsFlags::NEEDS_IC);
    let line = match font.line_height {
        LineHeight::Normal => provider.normal_line_height(font).unwrap_or(Length::new(0.0)),
        LineHeight::Number(number) => size * number.0,
        LineHeight::Length(length) => length.0,
    };
    let px = |length: Length| f64::from(length.px());
    Some(crate::cssom_decl::FontBase {
        size: px(size),
        line: px(line),
        ex: px(metrics.x_height_or_default(size)),
        ch: px(metrics.zero_advance_measure_or_default(size, false)),
        cap: px(metrics.cap_height_or_default()),
        ic: px(metrics.ic_width_or_default(size)),
        zoom: f64::from(style.effective_zoom.value()),
    })
}

// What a `line-height` of `normal` comes to in `font`, in zoomed px — None where its face is not told yet.
pub(crate) fn normal_line_height(faces: &crate::walk::SharedFaces, font: &style::properties::style_structs::Font) -> Option<Length> {
    Metrics { faces: faces.clone() }.normal_line_height(font)
}
// …those of the initial font, 16px of the standard one: what an image's document, which has no style here, is in.
pub(crate) fn initial_figures() -> Option<crate::cssom_decl::FontBase> {
    const SIZE: f64 = 16.0;
    let handle = crate::font::register_path(&crate::system_fonts::standard(crate::font_faces::Styling::REGULAR)?);
    crate::font::with_font(handle, |m| {
        let (vertical, _, ex) = m.face([None; 3])?;
        Some(crate::cssom_decl::FontBase {
            size: SIZE,
            line: crate::walk::normal_line_height(SIZE, vertical.asc, vertical.desc, vertical.gap),
            ex: ex * SIZE,
            ch: m.zero_advance() * SIZE,
            cap: m.cap_height().unwrap_or(vertical.asc) * SIZE,
            ic: m.ideographic_advance().unwrap_or(1.0) * SIZE,
            zoom: 1.0,
        })
    })?
}

#[derive(Debug)]
pub(crate) struct Metrics {
    pub(crate) faces: crate::walk::SharedFaces,
}

impl FontMetricsProvider for Metrics {
    fn query_font_metrics(
        &self,
        _vertical: bool,
        font: &style::properties::style_structs::Font,
        size: CSSPixelLength,
        _flags: QueryFontMetricsFlags,
    ) -> FontMetrics {
        let key = crate::walk::face_key(font);
        let Some(face) = self.faces.with(|faces| faces.for_metrics(key)) else { return FontMetrics::default() };
        let size = size.px();
        let face = face.varied(font, size);
        let (zero, cap, ic) = crate::font::with_font(face.handle, |m| (m.zero_advance(), m.cap_height(), m.ideographic_advance())).unwrap_or((0.5, None, None));
        let em = |v: f64| Length::new(v as f32 * size);
        FontMetrics {
            x_height: Some(em(face.xh)),
            zero_advance_measure: Some(em(zero)),
            cap_height: cap.map(em),
            ic_width: ic.map(em),
            ascent: em(face.asc),
            ..FontMetrics::default()
        }
    }

    // …a line box's own (`walk::normal_line_height`), as Chrome and Firefox resolve the units by.
    fn normal_line_height(&self, font: &style::properties::style_structs::Font) -> Option<Length> {
        let face = self.faces.with(|faces| faces.for_line_height(crate::walk::face_key(font)))?;
        let size = font.font_size.computed_size().px();
        let (face, size) = (face.varied(font, size), f64::from(size));
        Some(Length::new(crate::walk::normal_line_height(size, face.asc, face.desc, face.gap) as f32))
    }

    fn base_size_for_generic(&self, generic: GenericFontFamily) -> Length {
        Length::new(if generic == GenericFontFamily::Monospace { 13.0 } else { 16.0 })
    }
}

// The font metrics stylo asks for — `ex`, `ch`, `cap`, `ic`, and the ascent `font-size-adjust` and a `cap` with no cap
// height fall back on, and the line height `normal` is, which `lh` and `rlh` resolve against — read from the face the
// realm's JS side resolved the family to (`walk::SharedFaces`): its x-height, the advance of its `0`, its cap height,
// the advance of its `水`, and its ascent, descent and line gap. A face not resolved yet is the defaults (a line height
// of 0), noted for the next walk to name — and once it is told, the realm's styles are computed again (`learn_face`).

use style::device::servo::FontMetricsProvider;
use style::font_metrics::FontMetrics;
use style::values::computed::font::{GenericFontFamily, QueryFontMetricsFlags};
use style::values::computed::{CSSPixelLength, Length};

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
        let size = f64::from(font.font_size.computed_size().px());
        Some(Length::new(crate::walk::normal_line_height(size, face.asc, face.desc, face.gap) as f32))
    }

    fn base_size_for_generic(&self, generic: GenericFontFamily) -> Length {
        Length::new(if generic == GenericFontFamily::Monospace { 13.0 } else { 16.0 })
    }
}

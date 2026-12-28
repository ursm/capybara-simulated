// A glyph painted in its font's own colours: OpenType's `COLR` table, of version 0 (outlines one over another, each in a
// colour) or 1 (a graph of fills, gradients, transformations, clips and blended groups), in the colours of its `CPAL`'s first
// palette, `font-palette`'s `normal`. skrifa walks the graph, tiny-skia draws it (text.rs `Coloured`).
use resvg::tiny_skia;
use skrifa::color::{Brush, ColorGlyph, ColorPainter, ColorPalettes, ColorStop, CompositeMode, Extend, PaintCachedColorGlyph, PaintError, Transform as FontTransform};
use skrifa::instance::{LocationRef, Size};
use skrifa::metrics::BoundingBox;
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use tiny_skia::{BlendMode, FillRule, GradientStop, Mask, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Point, Rect, Shader, SpreadMode, Transform};

// The `CPAL` entry that is the text's own colour.
const FOREGROUND: u16 = 0xFFFF;

pub(crate) fn of<'a>(font: &FontRef<'a>, glyph: u32) -> Option<ColorGlyph<'a>> {
    font.color_glyphs().get(GlyphId::new(glyph))
}

// Paint the glyph onto `onto`, `to` mapping the font's units, y up, to its pixels; what is painted in the text's colour in
// `foreground`.
pub(crate) fn paint(font: &FontRef, location: LocationRef, glyph: &ColorGlyph, foreground: [u8; 3], to: Transform, onto: &mut Pixmap) {
    let palettes = ColorPalettes::new(font);
    let palette = palettes.get(0);
    let colors = palette.iter().flat_map(|p| p.colors()).map(|c| [c.red, c.green, c.blue, c.alpha]).collect();
    let Some(layer) = Pixmap::new(onto.width(), onto.height()) else { return };
    let mut painter = Painter {
        font,
        location,
        colors,
        foreground,
        transforms: vec![to],
        clips: vec![None],
        layers: vec![(layer, BlendMode::SourceOver)],
        referred: 0,
    };
    // (…a graph that fails part of the way, a cyclic one's say, is painted as far as it went, as Chrome has a glyph with a clip
    // box — it leaves out one with none, and Firefox leaves out what failed and goes on)
    let _ = glyph.paint(location, &mut painter);
    painter.clips.truncate(1);
    while painter.layers.len() > 1 {
        painter.pop_layer();
    }
    painter.pop_layer_onto(onto);
}

// How many glyphs a graph may refer to on its way: a small font's, each referring twice to the next, is of 2ⁿ. (One that doubles
// by its lists of layers is not counted: skrifa tells a painter nothing of those.)
const REFERENCES: u32 = 4096;
fn refer(referred: &mut u32) -> Result<PaintCachedColorGlyph, PaintError> {
    *referred += 1;
    if *referred > REFERENCES { Err(PaintError::DepthLimitExceeded) } else { Ok(PaintCachedColorGlyph::Unimplemented) }
}

// The box a glyph is painted within, where a version 1 one has one.
pub(crate) fn clip_box(location: LocationRef, glyph: &ColorGlyph) -> Option<BoundingBox> {
    glyph.bounding_box(location, Size::unscaled())
}
// The outlines it is painted in, each with where its units go in the glyph's.
pub(crate) fn outlines(location: LocationRef, glyph: &ColorGlyph) -> Vec<(GlyphId, Transform)> {
    let mut gathered = Gathered { transforms: vec![Transform::identity()], outlines: Vec::new(), referred: 0 };
    let _ = glyph.paint(location, &mut gathered);
    gathered.outlines
}
struct Gathered {
    transforms: Vec<Transform>,
    outlines: Vec<(GlyphId, Transform)>,
    referred: u32,
}
impl ColorPainter for Gathered {
    fn push_transform(&mut self, transform: FontTransform) {
        push(&mut self.transforms, transform);
    }
    fn pop_transform(&mut self) {
        self.transforms.pop();
    }
    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        self.outlines.push((glyph, last(&self.transforms)));
    }
    fn push_clip_box(&mut self, _: BoundingBox) {}
    fn pop_clip(&mut self) {}
    fn fill(&mut self, _: Brush<'_>) {}
    fn push_layer(&mut self, _: CompositeMode) {}
    fn paint_cached_color_glyph(&mut self, _: GlyphId) -> Result<PaintCachedColorGlyph, PaintError> {
        refer(&mut self.referred)
    }
}

fn last(transforms: &[Transform]) -> Transform {
    transforms.last().copied().unwrap_or_default()
}
fn push(transforms: &mut Vec<Transform>, t: FontTransform) {
    let to = last(transforms).pre_concat(transform(t));
    transforms.push(to);
}
fn transform(t: FontTransform) -> Transform {
    Transform::from_row(t.xx, t.yx, t.xy, t.yy, t.dx, t.dy)
}

struct Painter<'a> {
    font: &'a FontRef<'a>,
    location: LocationRef<'a>,
    colors: Vec<[u8; 4]>,
    foreground: [u8; 3],
    transforms: Vec<Transform>,
    // What is left to draw in by the clips pushed so far: none for all of it.
    clips: Vec<Option<Mask>>,
    // The groups open, each with how it goes onto the one under it.
    layers: Vec<(Pixmap, BlendMode)>,
    referred: u32,
}

impl Painter<'_> {
    fn outline(&self, glyph: GlyphId) -> Option<Path> {
        let mut pen = PathPen(PathBuilder::new());
        self.font.outline_glyphs().get(glyph)?.draw(DrawSettings::unhinted(Size::unscaled(), self.location), &mut pen).ok()?;
        pen.0.finish()
    }
    fn color(&self, index: u16, alpha: f32) -> tiny_skia::Color {
        let [r, g, b, a] = if index == FOREGROUND {
            let [r, g, b] = self.foreground;
            [r, g, b, 255]
        } else {
            self.colors.get(usize::from(index)).copied().unwrap_or([0; 4])
        };
        let mut color = tiny_skia::Color::from_rgba8(r, g, b, a);
        color.apply_opacity(alpha.clamp(0.0, 1.0));
        color
    }
    fn stops(&self, stops: &[ColorStop]) -> Vec<Stop> {
        stops.iter().map(|stop| (stop.offset, self.color(stop.palette_index, stop.alpha))).collect()
    }
    // The brush as a shader of the pixels, `to` mapping its units to them; None for one that paints nothing.
    fn shader(&self, brush: Brush<'_>, to: Transform) -> Option<Shader<'static>> {
        let point = |p: skrifa::raw::types::Point<f32>| Point::from_xy(p.x, p.y);
        match brush {
            Brush::Solid { palette_index, alpha } => Some(Shader::SolidColor(self.color(palette_index, alpha))),
            Brush::LinearGradient { p0, p1, color_stops, extend } => tiny_skia::LinearGradient::new(point(p0), point(p1), gradient(self.stops(color_stops)), spread(extend), to),
            Brush::RadialGradient { c0, r0, c1, r1, color_stops, extend } => {
                let mut stops = self.stops(color_stops);
                let (mut from, mut until) = ((c0.x, c0.y, r0), (c1.x, c1.y, r1));
                // (…from where a circle stops being none: skrifa's stops from 0 to 1 can begin short of that)
                if from.2 < 0.0 && until.2 > 0.0 {
                    from = cut(&mut stops, from, until);
                } else if until.2 < 0.0 && from.2 > 0.0 {
                    mirror(&mut stops);
                    until = cut(&mut stops, until, from);
                    mirror(&mut stops);
                }
                tiny_skia::RadialGradient::new(Point::from_xy(from.0, from.1), from.2, Point::from_xy(until.0, until.1), until.2, gradient(stops), spread(extend), to)
            }
            // (…its angles clockwise, where the font's y up has tiny-skia's go the other way)
            Brush::SweepGradient { c0, start_angle, end_angle, color_stops, extend } => {
                let to = to.pre_concat(Transform::from_row(1.0, 0.0, 0.0, -1.0, 0.0, 2.0 * c0.y));
                tiny_skia::SweepGradient::new(point(c0), start_angle, end_angle, gradient(self.stops(color_stops)), spread(extend), to)
            }
        }
    }
    // The topmost group drawn onto what is under it, through the clip.
    fn pop_layer_onto(&mut self, onto: &mut Pixmap) {
        if let Some((layer, blend_mode)) = self.layers.pop() {
            let clip = self.clips.last().and_then(|clip| clip.as_ref());
            onto.draw_pixmap(0, 0, layer.as_ref(), &PixmapPaint { blend_mode, ..PixmapPaint::default() }, Transform::identity(), clip);
        }
    }
    // The clip narrowed to `path`.
    fn clip(&mut self, path: Option<Path>) {
        let to = last(&self.transforms);
        let (width, height) = self.layers.first().map_or((1, 1), |(layer, _)| (layer.width(), layer.height()));
        let clip = match (self.clips.last().cloned().flatten(), path) {
            (Some(mut mask), Some(path)) => {
                mask.intersect_path(&path, FillRule::Winding, true, to);
                Some(mask)
            }
            (None, Some(path)) => Mask::new(width, height).map(|mut mask| {
                mask.fill_path(&path, FillRule::Winding, true, to);
                mask
            }),
            (_, None) => Mask::new(width, height),
        };
        self.clips.push(clip);
    }
}

// A stop of a gradient: where it is, 0 to 1, and its colour.
type Stop = (f32, tiny_skia::Color);

// The circles from where `from`, whose radius is below 0, comes to one on the way to `to` — the gradient's stops from there on,
// 0 to 1 again.
fn cut(stops: &mut Vec<Stop>, from: (f32, f32, f32), to: (f32, f32, f32)) -> (f32, f32, f32) {
    let at = -from.2 / (to.2 - from.2);
    let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let next = stops.iter().position(|stop| stop.0 > at).unwrap_or(stops.len());
    let color = match (next.checked_sub(1).map(|i| stops[i]), stops.get(next)) {
        (Some((a, under)), Some(&(b, over))) => {
            let channel = |of: fn(&tiny_skia::Color) -> f32| mix(of(&under), of(&over), (at - a) / (b - a));
            tiny_skia::Color::from_rgba(channel(|c| c.red()), channel(|c| c.green()), channel(|c| c.blue()), channel(|c| c.alpha())).unwrap_or(under)
        }
        (Some((_, only)), None) | (None, Some(&(_, only))) => only,
        (None, None) => return to,
    };
    stops.drain(..next);
    stops.iter_mut().for_each(|stop| stop.0 = (stop.0 - at) / (1.0 - at));
    stops.insert(0, (0.0, color));
    (mix(from.0, to.0, at), mix(from.1, to.1, at), 0.0)
}
fn mirror(stops: &mut [Stop]) {
    stops.reverse();
    stops.iter_mut().for_each(|stop| stop.0 = 1.0 - stop.0);
}
fn gradient(stops: Vec<Stop>) -> Vec<GradientStop> {
    stops.into_iter().map(|(at, color)| GradientStop::new(at, color)).collect()
}

impl ColorPainter for Painter<'_> {
    fn paint_cached_color_glyph(&mut self, _: GlyphId) -> Result<PaintCachedColorGlyph, PaintError> {
        refer(&mut self.referred)
    }
    fn push_transform(&mut self, transform: FontTransform) {
        push(&mut self.transforms, transform);
    }
    fn pop_transform(&mut self) {
        self.transforms.pop();
    }
    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        let outline = self.outline(glyph);
        self.clip(outline);
    }
    fn push_clip_box(&mut self, clip: BoundingBox) {
        self.clip(Rect::from_ltrb(clip.x_min, clip.y_min, clip.x_max, clip.y_max).map(PathBuilder::from_rect));
    }
    fn pop_clip(&mut self) {
        self.clips.pop();
    }
    fn fill(&mut self, brush: Brush<'_>) {
        let Some(shader) = self.shader(brush, last(&self.transforms)) else { return };
        let clip = self.clips.last().and_then(|clip| clip.as_ref());
        if let Some((layer, _)) = self.layers.last_mut() {
            if let Some(whole) = Rect::from_xywh(0.0, 0.0, layer.width() as f32, layer.height() as f32) {
                layer.fill_rect(whole, &Paint { shader, ..Paint::default() }, Transform::identity(), clip);
            }
        }
    }
    fn fill_glyph(&mut self, glyph: GlyphId, brush_transform: Option<FontTransform>, brush: Brush<'_>) {
        let to = last(&self.transforms);
        let Some(path) = self.outline(glyph).and_then(|path| path.transform(to)) else { return };
        let Some(shader) = self.shader(brush, brush_transform.map_or(to, |t| to.pre_concat(transform(t)))) else { return };
        let clip = self.clips.last().and_then(|clip| clip.as_ref());
        if let Some((layer, _)) = self.layers.last_mut() {
            layer.fill_path(&path, &Paint { shader, ..Paint::default() }, FillRule::Winding, Transform::identity(), clip);
        }
    }
    fn push_layer(&mut self, mode: CompositeMode) {
        let layer = self.layers.last().and_then(|(under, _)| Pixmap::new(under.width(), under.height()));
        self.layers.extend(layer.map(|layer| (layer, blend(mode))));
    }
    fn pop_layer(&mut self) {
        let Some((mut under, mode)) = self.layers.len().checked_sub(2).map(|at| self.layers.remove(at)) else { return };
        self.pop_layer_onto(&mut under);
        self.layers.push((under, mode));
    }
}

struct PathPen(PathBuilder);
impl OutlinePen for PathPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.0.quad_to(cx0, cy0, x, y);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.cubic_to(cx0, cy0, cx1, cy1, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

fn spread(extend: Extend) -> SpreadMode {
    match extend {
        Extend::Repeat => SpreadMode::Repeat,
        Extend::Reflect => SpreadMode::Reflect,
        _ => SpreadMode::Pad,
    }
}
fn blend(mode: CompositeMode) -> BlendMode {
    match mode {
        CompositeMode::Clear => BlendMode::Clear,
        CompositeMode::Src => BlendMode::Source,
        CompositeMode::Dest => BlendMode::Destination,
        CompositeMode::DestOver => BlendMode::DestinationOver,
        CompositeMode::SrcIn => BlendMode::SourceIn,
        CompositeMode::DestIn => BlendMode::DestinationIn,
        CompositeMode::SrcOut => BlendMode::SourceOut,
        CompositeMode::DestOut => BlendMode::DestinationOut,
        CompositeMode::SrcAtop => BlendMode::SourceAtop,
        CompositeMode::DestAtop => BlendMode::DestinationAtop,
        CompositeMode::Xor => BlendMode::Xor,
        CompositeMode::Plus => BlendMode::Plus,
        CompositeMode::Screen => BlendMode::Screen,
        CompositeMode::Overlay => BlendMode::Overlay,
        CompositeMode::Darken => BlendMode::Darken,
        CompositeMode::Lighten => BlendMode::Lighten,
        CompositeMode::ColorDodge => BlendMode::ColorDodge,
        CompositeMode::ColorBurn => BlendMode::ColorBurn,
        CompositeMode::HardLight => BlendMode::HardLight,
        CompositeMode::SoftLight => BlendMode::SoftLight,
        CompositeMode::Difference => BlendMode::Difference,
        CompositeMode::Exclusion => BlendMode::Exclusion,
        CompositeMode::Multiply => BlendMode::Multiply,
        CompositeMode::HslHue => BlendMode::Hue,
        CompositeMode::HslSaturation => BlendMode::Saturation,
        CompositeMode::HslColor => BlendMode::Color,
        CompositeMode::HslLuminosity => BlendMode::Luminosity,
        _ => BlendMode::SourceOver,
    }
}

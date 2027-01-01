// PAINTING an `<svg>` of the page (paint.rs): its content written out as an SVG document of its own, which the renderer
// that rasterises an SVG IMAGE (svg_image.rs: usvg and resvg) draws — one renderer for both. What it is handed is
// resolved: every element carries what the page's cascade computed for it (`fill`, `currentColor` and all, whether a
// style sheet, a `style` or a presentation attribute said so), its geometry is svg_geometry.rs's — the one
// `getBoundingClientRect` and a click go by — a `<use>` is the clone it makes, a text the outlines of its glyphs in the
// faces the layout measured, and the document's units are the picture's pixels. It is left with what is a renderer's:
// the paint servers, strokes, markers, clips, masks, filters and groups.
//
// And a `<mask>` or a `<filter>` a CSS box names is a document of its own too (`mask_document`, `filter_document`): what the
// painter masks the box's group by, and what draws the picture of that group through the filter.
//
// Not painted: a bitmap glyph (a colour emoji), the colours of a `COLR` one (its layers' outlines are filled as the text
// is), an `<image>` of another document's, a `mask-image` that is no `<mask>` inside the `<svg>`.

use std::cell::{Cell, RefCell};
use std::fmt::Write;
use std::rc::Rc;

use resvg::{tiny_skia, usvg};
use rustc_hash::FxHashMap;
use style::properties::ComputedValues;
use style::servo_arc::Arc;
use style::color::AbsoluteColor;
use style::values::computed::url::ComputedUrl;
use style::values::specified::text::TextDecorationLine;
use style_traits::ToCss;

use crate::canvas_path::Ring;
use crate::canvas_state::Color;
use crate::deep_stack::on_deep_stack;
use crate::dom::{NodeData, NodeId, RealmArena};
use crate::paint::effects::{function_step, Step};
use crate::sprites::{AskedFor, Held};
use crate::svg_geometry::{self as geometry, Affine, Kind, Placed, IDENTITY};
use crate::svg_lengths::{number, number_or_percentage, Lengths};
use crate::svg_stroke::{dash_unit, dashes};
use crate::svg_text_layout::{text_layout, Fragment};

// An `<svg>`'s content as a document in the picture's pixels, and the `<image>`s it draws, each a picture named
// `image:N` by its place among them (a `<foreignObject>`'s, `object:N`, the painter's — and, after those, the `masks` it is
// to paint).
pub(crate) struct Document {
    pub(crate) text: String,
    pub(crate) images: Vec<Shown>,
    pub(crate) masks: Vec<Masked>,
}
// An element masked by images, not by a `<mask>` alone (paint/masks.rs `svg_mask`): its style, the map from its user space to the
// picture, the size of its viewport, the boxes its `mask-clip` and `mask-origin` name (svg_geometry.rs `reference_boxes`), and the
// rectangle of the picture its mask is painted in.
pub(crate) struct Masked {
    pub(crate) el: NodeId,
    pub(crate) s: Arc<ComputedValues>,
    pub(crate) map: Affine,
    pub(crate) vp: [f64; 2],
    pub(crate) boxes: [[f64; 4]; 3],
    pub(crate) rect: [f64; 4],
}
// An `<image>` as it is drawn: in a rectangle of this size, `scale` pixels of the picture its units each, fitted as its
// `preserveAspectRatio` says.
#[derive(Clone, PartialEq)]
pub(crate) struct Shown {
    pub(crate) of: Source,
    pub(crate) size: [f64; 2],
    pub(crate) scale: [f64; 2],
    pub(crate) fit: Option<String>,
}
// …the image a page's element shows, or the one an element of a document apart from any page holds, if it does.
#[derive(Clone)]
pub(crate) enum Source {
    Element(NodeId),
    Held(Option<Held>),
}
impl PartialEq for Source {
    fn eq(&self, other: &Source) -> bool {
        match (self, other) {
            (Source::Element(a), Source::Element(b)) => a == b,
            (Source::Held(a), Source::Held(b)) => a.as_ref().map(|a| std::sync::Arc::as_ptr(&a.bitmap)) == b.as_ref().map(|b| std::sync::Arc::as_ptr(&b.bitmap)),
            _ => false,
        }
    }
}
// …and what is drawn there: pixels, as a PNG, or an SVG image's own document, made for that rectangle.
#[derive(Clone)]
pub(crate) enum Picture {
    Pixels(std::sync::Arc<Vec<u8>>),
    Document(usvg::Tree),
}
impl From<Picture> for usvg::ImageKind {
    fn from(picture: Picture) -> usvg::ImageKind {
        match picture {
            Picture::Pixels(png) => usvg::ImageKind::PNG(png),
            Picture::Document(tree) => usvg::ImageKind::SVG(tree),
        }
    }
}
// A `<foreignObject>` as the painter painted its content: its number, and where in the picture its pixels are.
pub(crate) type Objects = FxHashMap<NodeId, (usize, [f64; 4])>;

// The document of the outer `<svg>` `svg` (None: nothing to draw), whose viewport coordinates `page` maps to the
// picture, `size` pixels, `limit` of which (`[left, top, right, bottom]`) is shown; `clipped`, to its content box.
// Its own effects are its box's, the painter's (paint/effects.rs).
pub(crate) fn document(arena: &RealmArena, engine: &crate::style::StyleEngine, svg: NodeId, page: Affine, size: [f64; 2], limit: [f64; 4], clipped: bool, objects: &Objects) -> Option<Document> {
    let [x, y, w, h] = geometry::content_box(arena, svg)?;
    let page = geometry::then(&page, &geometry::translation(x, y));
    written(arena, engine, svg, objects, page, size, limit, |writer| {
        writer.painted = true;
        writer.outermost(svg, [w, h], clipped, 0.0)
    })
}
// …of an SVG image whose root is `svg`, `drawn` px large, in a picture `size` pixels: its content, over the background of its root
// and under that one's effects (svg_image.rs).
pub(crate) fn image_document(arena: &RealmArena, engine: &crate::style::StyleEngine, svg: NodeId, drawn: [f64; 2], size: [f64; 2]) -> Option<Document> {
    let page = [size[0] / drawn[0], 0.0, 0.0, size[1] / drawn[1], 0.0, 0.0];
    written(arena, engine, svg, &Objects::default(), page, size, [0.0, 0.0, size[0], size[1]], |writer| {
        let s = geometry::style(arena, svg).filter(|s| !s.get_box().display.is_none())?;
        let at = writer.filtered(&s, At { m: page, vp: drawn, reach: 0.0 });
        let effects = writer.effects(svg, &s, at);
        let (background, alpha) = color(&s, &s.get_background().background_color);
        let turned = geometry::declared_transform(arena, svg, arena.get(svg)?, &s, drawn);
        writer.affected(&IDENTITY, &effects, |writer| {
            if alpha > 0.0 && !geometry::invisible(&s) {
                let [w, h] = size;
                let _ = write!(writer.out, r#"<path d="M0 0H{w}V{h}H0Z" fill="{background}" fill-opacity="{alpha}"/>"#);
            }
            writer.page = geometry::then(&page, &turned);
            // (…the picture's edges are its own, but turned: the renderer cuts what a filter in a clipped group is of)
            writer.outermost(svg, drawn, turned != IDENTITY, at.reach);
        });
        Some(())
    })
}
// A document of `size` pixels, its body what `write` writes, None where it finds nothing to: a reference in it is one from
// `from`, `page` the map a stroke that does not scale is under, and `limit` what of it is shown.
#[allow(clippy::too_many_arguments)]
fn written(
    arena: &RealmArena,
    engine: &crate::style::StyleEngine,
    from: NodeId,
    objects: &Objects,
    page: Affine,
    size: [f64; 2],
    limit: [f64; 4],
    write: impl FnOnce(&mut Writer) -> Option<()>,
) -> Option<Document> {
    let mut writer = Writer::new(arena, from, objects, page, limit);
    geometry::with_instance_styles(engine, || on_deep_stack(|| write(&mut writer)))?;
    let [w, h] = size;
    let text = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}"><defs>{}</defs>{}</svg>"#, writer.defs, writer.out);
    Some(Document { text, images: writer.shared.images.take(), masks: writer.masks })
}

// A CSS box a `<mask>` or a `<filter>` applies to: the element, the map from its user space — from the top left corner of its
// border box, unzoomed — to a picture `size` pixels, the size of its border box there, which is its viewport, and its
// bounding box, `[left, top, right, bottom]`.
pub(crate) struct Applied {
    pub(crate) el: NodeId,
    pub(crate) map: Affine,
    pub(crate) rect: [f64; 2],
    pub(crate) bbox: [f64; 4],
    pub(crate) size: [f64; 2],
}
impl Applied {
    fn space(&self) -> Space {
        Space { bbox: Some(self.bbox), ..Space::of(self.rect) }
    }
    // A document whose body is `content` of the picture's pixels in a group of the attributes `effects` finds, of the resource `from`.
    fn document(&self, arena: &RealmArena, engine: &crate::style::StyleEngine, from: NodeId, content: &str, effects: impl FnOnce(&mut Writer) -> Option<String>) -> Option<Document> {
        let back = geometry::invert(&self.map)?;
        let [w, h] = self.size;
        written(arena, engine, from, &Objects::default(), self.map, self.size, [0.0, 0.0, w, h], |writer| {
            let effects = effects(writer)?;
            writer.group(&self.map, &effects, |writer| {
                let _ = write!(writer.out, r#"<g{}><{content} width="{w}" height="{h}"/></g>"#, transform("transform", &back));
            });
            Some(())
        })
    }
}
// What the `<mask>` `mask` shows of a box, as deep as its picture is: by the luminance or the alpha of its content as
// `by_alpha` says, else as its `mask-type` does. None for one that shows nothing.
pub(crate) fn mask_document(arena: &RealmArena, engine: &crate::style::StyleEngine, of: &Applied, mask: NodeId, by_alpha: Option<bool>) -> Option<Document> {
    of.document(arena, engine, mask, "rect", |writer| Some(format!("{}", mask_attribute(&writer.mask_element(mask, of.space(), by_alpha)?))))
}
// The picture `object:0` of a box and all it holds, drawn through the `<filter>` `filter` — its primitives in sRGB whatever they
// say, for a `backdrop-filter`'s (`srgb`).
pub(crate) fn filter_document(arena: &RealmArena, engine: &crate::style::StyleEngine, of: &Applied, filter: NodeId, srgb: bool) -> Option<Document> {
    of.document(arena, engine, filter, r#"image image-rendering="optimizeSpeed" href="object:0""#, |writer| {
        writer.srgb = srgb;
        Some(format!(r#" filter="url(#{})""#, writer.filter(filter, of.space(), &of.map, f64::INFINITY)?))
    })
}
// The rectangle `[x, y, w, h]` of its user space such a filter draws in.
pub(crate) fn filter_region(arena: &RealmArena, filter: NodeId, of: &Applied) -> Option<[f64; 4]> {
    Some(region(arena, arena.get(filter)?, geometry::style(arena, filter).as_deref(), "filterUnits", &of.space()).0)
}
// The rectangle a `<mask>` or a `<filter>` applies in, its `units` attribute naming what its lengths are of — a tenth past the
// bounding box each way where it gives none (CSS Masking 1 §7.1, Filter Effects 1 §9.1): in the user space where `space` has the
// bounding box; else as they are, and whether they are of that box.
fn region(arena: &RealmArena, n: &NodeData, s: Option<&ComputedValues>, units: &str, space: &Space) -> ([f64; 4], bool) {
    let boxed = n.plain_attr(units) != Some("userSpaceOnUse");
    let basis = if boxed { [1.0; 2] } else { space.vp };
    let length = |name: &str, k: usize, or: f64| geometry::attr_length(arena, n, s, name, basis[k]).unwrap_or(or * basis[k]);
    let own = [length("x", 0, -0.1), length("y", 1, -0.1), length("width", 0, 1.2), length("height", 1, 1.2)];
    match space.bbox.filter(|_| boxed) {
        Some([x0, y0, x1, y1]) => ([x0 + own[0] * (x1 - x0), y0 + own[1] * (y1 - y0), own[2] * (x1 - x0), own[3] * (y1 - y0)], false),
        None => (own, boxed),
    }
}

// Whether a `<filter>` is of a region of no width or height, which filters nothing (Chrome and Firefox).
pub(crate) fn undone(arena: &RealmArena, filter: NodeId) -> bool {
    let Some(n) = arena.get(filter) else { return false };
    let s = geometry::style(arena, filter);
    ["width", "height"].iter().any(|name| geometry::attr_length(arena, n, s.as_deref(), name, 1.0).is_some_and(|v| v <= 0.0))
}

// What of `document` falls in `limit` (`[left, top, right, bottom]`, whole pixels), rasterised: its left, top, width and
// height, and its RGBA pixels — None where nothing does. `images` and `objects` its pictures, None for one of nothing.
pub(crate) fn raster(document: &Document, limit: [f64; 4], images: &[Option<Picture>], objects: &[Option<Picture>]) -> Option<([f64; 4], Vec<u8>)> {
    let render = || {
        let tree = tree(&document.text, images, objects)?;
        let ink = tree.root().abs_layer_bounding_box();
        let (left, top) = (f64::from(ink.left()).floor().max(limit[0]), f64::from(ink.top()).floor().max(limit[1]));
        let (right, bottom) = (f64::from(ink.right()).ceil().min(limit[2]), f64::from(ink.bottom()).ceil().min(limit[3]));
        if !(right > left && bottom > top) {
            return None;
        }
        let pixmap = rendered(&tree, [left, top], [(right - left) as u32, (bottom - top) as u32])?;
        Some(([left, top, right - left, bottom - top], crate::image_decode::unpremultiplied(&pixmap)))
    };
    // (…a document the renderer cannot take draws nothing, the rest of the page as it is)
    on_deep_stack(|| std::panic::catch_unwind(std::panic::AssertUnwindSafe(render))).ok().flatten()
}
// The `w` × `h` pixels of `tree` from `(x, y)` on, drawn on more than those where the renderer loses some of them else.
pub(crate) fn rendered(tree: &usvg::Tree, [x, y]: [f64; 2], size: [u32; 2]) -> Option<tiny_skia::Pixmap> {
    let past = crate::svg_layers::past(tree, [x, y], size);
    let mut pixmap = tiny_skia::Pixmap::new(size[0] + past[0], size[1] + past[1])?;
    resvg::render(tree, tiny_skia::Transform::from_translate(-x as f32, -y as f32), &mut pixmap.as_mut());
    if past == [0; 2] { Some(pixmap) } else { pixmap.clone_rect(tiny_skia::IntRect::from_xywh(0, 0, size[0], size[1])?) }
}
// …the renderer's own of it.
pub(crate) fn tree(document: &str, images: &[Option<Picture>], objects: &[Option<Picture>]) -> Option<usvg::Tree> {
    let picture = |name: &str| -> Option<Picture> {
        let (kind, at) = name.split_once(':')?;
        (if kind == "image" { images } else { objects }).get(at.parse::<usize>().ok()?)?.clone()
    };
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver { resolve_string: Box::new(move |name, _| picture(name).map(Into::into)), ..Default::default() },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(document, &options).ok()?;
    let oversized = crate::svg_layers::oversized(&tree);
    if !oversized.is_empty() {
        // (…one the renderer has named anew, for one box of several, any of them; and one in an image leaves none the renderer can take)
        let less = Some(windowed(document, &oversized)).filter(|less| less != document).unwrap_or_else(|| document.replace(PATTERN, NO_PATTERN));
        return if less == document { None } else { self::tree(&less, images, objects) };
    }
    let regions = crate::svg_layers::inked(&tree, FUNCTION);
    if regions.is_empty() { Some(tree) } else { usvg::Tree::from_str(&cut(document, &regions), &options).ok() }
}
// The `document` with a tile of what is shown alone for each pattern in `windows`, and with none that has none, which then paints
// nothing.
fn windowed(document: &str, windows: &FxHashMap<String, Option<crate::svg_layers::Window>>) -> String {
    let mut out = String::with_capacity(document.len());
    let mut patterns = document.split(PATTERN);
    out.push_str(patterns.next().unwrap_or_default());
    for pattern in patterns {
        let id = pattern.split('"').next().unwrap_or_default();
        let Some(window) = windows.get(id) else {
            let _ = write!(out, "{PATTERN}{pattern}");
            continue;
        };
        let (tag, rest) = pattern.split_once('>').unwrap_or((pattern, ""));
        let (content, rest) = rest.split_once("</pattern>").unwrap_or((rest, ""));
        let quoted = |name: &str| tag.split_once(&format!(r#" {name}=""#)).and_then(|(_, rest)| rest.split('"').next());
        let given = |name: &str| quoted(name).map_or_else(String::new, |v| format!(r#" {name}="{v}""#));
        if let Some(crate::svg_layers::Window { at: [x, y], size: [w, h], corners: [across, down] }) = window {
            let _ = write!(out, r#"{PATTERN}{id}" patternUnits="userSpaceOnUse" x="{x}" y="{y}" width="{w}" height="{h}"{}>"#, given("patternTransform"));
            // (…each of the tiles in it a picture of its own, which cuts and fits what it holds as the tile does)
            let tile = format!(r#"{}{}{}{}"#, given("width"), given("height"), given("viewBox"), given("preserveAspectRatio"));
            for (left, top) in down.iter().flat_map(|&top| across.iter().map(move |&left| (left, top))) {
                let _ = write!(out, r#"<svg x="{}" y="{}"{tile}>{content}</svg>"#, left - x, top - y);
            }
        } else {
            let _ = write!(out, "{NO_PATTERN}{tag}>{content}");
        }
        let _ = write!(out, "</pattern>{rest}");
    }
    out
}
// What the start tag of a pattern starts with, before its id; and one nothing names.
const PATTERN: &str = r#"<pattern id=""#;
const NO_PATTERN: &str = r#"<pattern class=""#;
// The `document` with the region of each filter function in `regions` that one: the renderer runs a filter over all of its region,
// so one as large as what is shown for every element that has a function is what a picture would take its time for.
fn cut(document: &str, regions: &FxHashMap<String, [f64; 4]>) -> String {
    let start = format!(r#"<filter id="{FUNCTION}"#);
    let mut out = String::with_capacity(document.len());
    let mut rest = document;
    while let Some(at) = rest.find(&start) {
        let (before, filter) = rest.split_at(at);
        out.push_str(before);
        let end = filter.find('>').unwrap_or(filter.len());
        match filter.split('"').nth(1).and_then(|id| Some((id, *regions.get(id)?))) {
            Some((id, region)) => out.push_str(&function_tag(id, region)),
            None => out.push_str(&filter[..end]),
        }
        rest = &filter[end..];
    }
    out + rest
}
// The start tag of the `<filter>` a filter function is written as, but for its end; and what its id starts with, as no other's.
fn function_tag(id: &str, [x, y, w, h]: [f64; 4]) -> String {
    format!(r#"<filter id="{id}" filterUnits="userSpaceOnUse" x="{x}" y="{y}" width="{w}" height="{h}""#)
}
const FUNCTION: &str = "f";
// RGBA pixels as the PNG such a picture is, made for its speed.
pub(crate) fn png([w, h]: [u32; 2], rgba: &[u8]) -> Option<Picture> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::ImageEncoder;
    let mut out = Vec::new();
    PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::NoFilter).write_image(rgba, w, h, image::ExtendedColorType::Rgba8).ok()?;
    Some(Picture::Pixels(std::sync::Arc::new(out)))
}

// What a paint server or another resource is resolved in: the viewport its lengths' percentages are of; the box its
// bounding-box units are of, where it is not the drawn path's own; that box all the same, and the map from its user space to the
// picture, for a pattern whose tile may be cut to what is shown (`windowed`); the map from the user space it is of to the drawn
// path's, where they differ; and the axes the drawn path's is shown mirrored along.
#[derive(Clone, Copy)]
struct Space {
    vp: [f64; 2],
    bbox: Option<[f64; 4]>,
    tiled: Option<([f64; 4], Affine)>,
    m: Affine,
    mirrored: [bool; 2],
    form: Form,
}
// What a resource is written as, where that is not as its element says: a mask by its content's alpha or its luminance, a clip as a
// mask.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Form {
    Own,
    Alpha,
    Luminance,
    Clipping,
}
impl Space {
    fn of(vp: [f64; 2]) -> Space {
        Space { vp, bbox: None, tiled: None, m: IDENTITY, mirrored: [false; 2], form: Form::Own }
    }
    fn key(&self) -> SpaceKey {
        (self.vp.map(f64::to_bits), self.bbox.map(|b| b.map(f64::to_bits)), self.m.map(f64::to_bits), self.mirrored, self.form)
    }
}
type SpaceKey = ([u64; 2], Option<[u64; 4]>, [u64; 6], [bool; 2], Form);
// The axes `m` mirrors, where it turns and skews nothing.
fn mirrored(m: &Affine) -> [bool; 2] {
    let upright = m[1] == 0.0 && m[2] == 0.0;
    [upright && m[0] < 0.0, upright && m[3] < 0.0]
}

// Where an element is written: the map from its parent's user space to the picture, and the viewport its lengths'
// percentages are of — and how far past what is shown, in pixels, the filters it is in bring in what they draw.
#[derive(Clone, Copy)]
struct At {
    m: Affine,
    vp: [f64; 2],
    reach: f64,
}
// What a resource was written as: for which viewport, and for which box where its bounding-box units were resolved.
type Made = (NodeId, SpaceKey);
// The resources written of a document, and each one's id: None for one that is nothing.
type Written = FxHashMap<Made, Option<String>>;
// What a property's `url()` may name (svg_geometry.rs `with_resource`).
pub(crate) const FILTER: Kind = Kind::of(AskedFor::SameOrigin, &["filter"]);
// (…a CSS box's, or a `backdrop-filter`'s, in what is not displayed too: SVG 2, and Chrome, where Firefox applies none)
pub(crate) const BOX_FILTER: Kind = Kind { unrendered: true, ..FILTER };
pub(crate) const MASK: Kind = Kind::of(AskedFor::Cors, &["mask"]);
const CLIP_PATH: Kind = Kind::of(AskedFor::Cors, &["clipPath"]);
const MARKER: Kind = Kind::of(AskedFor::Cors, &["marker"]);
const SERVER: Kind = Kind::of(AskedFor::Cors, &["linearGradient", "radialGradient", "pattern"]);

struct Writer<'a> {
    arena: &'a RealmArena,
    svg: NodeId,
    objects: &'a Objects,
    // The map from the outer `<svg>`'s content box to the picture: what a stroke that does not scale is under.
    page: Affine,
    out: String,
    // The resources written so far, this document's.
    defs: String,
    made: Written,
    ids: usize,
    shared: Rc<Shared>,
    // What of the picture is shown, `[left, top, right, bottom]`.
    limit: [f64; 4],
    masks: Vec<Masked>,
    // Whether the painter paints what the document says it is to: only a page's own.
    painted: bool,
    // Whether a resource is being written, which is drawn wherever it is referenced.
    in_resource: bool,
    // Whether a filter's primitives are all of sRGB, whatever they say.
    srgb: bool,
}

// What the writers of a document and of the pieces of others in it share: the resources written of those, the last
// id one of them went to, and the images drawn.
#[derive(Default)]
struct Shared {
    made: RefCell<FxHashMap<crate::sprites::Asked, Written>>,
    ids: Cell<usize>,
    images: RefCell<Vec<Shown>>,
}

// …what one that wrote a piece of another document hands on.
struct Carried {
    out: String,
    defs: String,
    ids: usize,
}

impl<'a> Writer<'a> {
    fn new(arena: &'a RealmArena, svg: NodeId, objects: &'a Objects, page: Affine, limit: [f64; 4]) -> Self {
        Writer { arena, svg, objects, page, out: String::new(), defs: String::new(), made: Written::default(), ids: 0, shared: Rc::default(), limit, masks: Vec::new(), painted: false, in_resource: false, srgb: false }
    }
    // `content` written in a group of the transform `m` and the attributes `effects`.
    fn group(&mut self, m: &Affine, effects: &str, content: impl FnOnce(&mut Self)) {
        if *m == IDENTITY && effects.is_empty() {
            return content(self);
        }
        let _ = write!(self.out, "<g{}{effects}>", transform("transform", m));
        content(self);
        self.out.push_str("</g>");
    }
    // …the group of an element under its `effects`, each group's of them in the one before.
    fn affected(&mut self, m: &Affine, effects: &[String], content: impl FnOnce(&mut Self)) {
        let (outer, inner) = effects.split_first().map_or(("", &[][..]), |(outer, inner)| (outer.as_str(), inner));
        self.group(m, outer, |writer| {
            inner.iter().for_each(|effects| writer.out.extend(["<g", effects, ">"]));
            content(writer);
            inner.iter().for_each(|_| writer.out.push_str("</g>"));
        });
    }
    // The attribute that clips a group to `rect`.
    fn clipping(&mut self, rect: [f64; 4]) -> String {
        self.clipping_in(rect, "")
    }
    fn clipping_in(&mut self, [x, y, w, h]: [f64; 4], units: &str) -> String {
        let id = self.id();
        let _ = write!(self.defs, r#"<clipPath id="{id}"{units}><rect x="{x}" y="{y}" width="{w}" height="{h}"/></clipPath>"#);
        clip_attribute(&id)
    }
    // A rectangle that paints nothing and is of the bounding box of the group it is in.
    fn extent(&mut self, [x, y, w, h]: [f64; 4]) {
        let _ = write!(self.out, r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="none"/>"#);
    }
    fn children(&mut self, n: Option<&NodeData>, at: At) {
        for &c in n.iter().flat_map(|n| &n.children) {
            on_deep_stack(|| self.element(c, at, [None; 2]));
        }
    }

    // The content of the outermost `<svg>`, in its content box of `w` by `h` on `page`, `clipped` to it, what is within `reach` of what is
    // shown drawn: None where it has none.
    fn outermost(&mut self, svg: NodeId, [w, h]: [f64; 2], clipped: bool, reach: f64) -> Option<()> {
        let n = self.arena.get(svg).filter(|n| !geometry::viewbox_empty(n))?;
        let (m, vp) = geometry::root_map(self.arena, svg, w, h)?;
        let page = self.page;
        let before = std::mem::take(&mut self.out);
        self.children(Some(n), At { m: geometry::then(&page, &m), vp, reach });
        let content = std::mem::replace(&mut self.out, before);
        // (…a filter shows what it makes itself of what draws nothing, a hidden shape or an empty group)
        if !["<path", "<image", FILTERED].iter().any(|drawn| content.contains(drawn)) {
            return None;
        }
        let clip = if clipped { self.clipping([0.0, 0.0, w, h]) } else { String::new() };
        self.group(&page, &clip, |writer| writer.group(&m, "", |writer| writer.out.push_str(&content)));
        Some(())
    }

    // One element, in the painting order that is its place in the tree. `size` the `width` and `height` a `<use>` gives the
    // `<svg>` it references, over its own.
    fn element(&mut self, id: NodeId, at: At, size: [Option<f64>; 2]) {
        let arena = self.arena;
        let Some(n) = arena.get(id).filter(|n| geometry::is_svg(n) && !geometry::NOT_RENDERED.contains(&&*n.local_name)) else { return };
        let Some(s) = geometry::style(arena, id).filter(|s| !geometry::undisplayed(arena, id, n, Some(s))) else { return };
        // (…a container of `display: contents` is its children in its place, none of its own transform, viewport or
        // effects theirs: CSS Display 3 Appendix B)
        if geometry::boxless(&s) {
            return match &*n.local_name {
                "use" => self.instance(id, n, &s, at),
                _ => self.children(Some(n), at),
            };
        }
        let (own, vp) = geometry::into(arena, id, n, Some(&s), at.vp);
        let at = self.filtered(&s, At { m: geometry::then(&at.m, &own), vp, ..at });
        let effects = self.effects(id, &s, at);
        match &*n.local_name {
            "g" | "a" | "switch" => self.affected(&own, &effects, |w| w.children(Some(n), at)),
            "svg" => self.affected(&own, &effects, |w| w.viewport(n, &s, size, at)),
            "use" => self.affected(&own, &effects, |w| w.instance(id, n, &s, at)),
            "text" => self.affected(&own, &effects, |w| w.text(id, at)),
            // (…one that is hidden still of its bounding box, which a filter or a mask of it or of a group around it is of)
            tag if tag != "foreignObject" && geometry::disabled(arena, n, Some(&s), vp) => {}
            tag if tag != "foreignObject" && geometry::invisible(&s) => {
                let Some([x0, y0, x1, y1]) = geometry::shape(arena, n, Some(&s), vp).and_then(|shape| geometry::shape_bbox(&shape)) else { return };
                self.affected(&own, &effects, |w| w.extent([x0, y0, x1 - x0, y1 - y0]));
            }
            "image" => self.affected(&own, &effects, |w| w.image(id, n, &s, at)),
            // (…one of a `<use>`'s instance has no box, and so no content painted)
            "foreignObject" => {
                if geometry::in_use_instance() {
                    return;
                }
                let Some(&(object, [x, y, w, h])) = self.objects.get(&id) else { return };
                let Some(back) = geometry::invert(&at.m) else { return };
                self.affected(&own, &effects, |writer| {
                    let back = transform("transform", &back);
                    let _ = write!(writer.out, r#"<g{back}><image x="{x}" y="{y}" width="{w}" height="{h}" image-rendering="optimizeSpeed" href="object:{object}"/></g>"#);
                });
            }
            _ => {
                let Some(d) = geometry::equivalent_path(arena, n, Some(&s), vp).filter(|d| !d.is_empty()) else { return };
                self.affected(&own, &effects, |w| w.shape(n, &s, &d, at));
            }
        }
    }
    // The content of an `<svg>`, or of a `<symbol>`'s instance, in the viewport it establishes — of the `width` and `height`
    // its `<use>` gives it, where it does — which clips it unless its `overflow` is visible.
    fn viewport(&mut self, n: &NodeData, s: &ComputedValues, [width, height]: [Option<f64>; 2], at: At) {
        let [x, y, w, h] = geometry::inner_viewport(self.arena, n, Some(s), at.vp);
        let (w, h) = (width.unwrap_or(w), height.unwrap_or(h));
        if !(w > 0.0 && h > 0.0) || geometry::viewbox_empty(n) {
            return;
        }
        let (map, vp) = geometry::viewbox_map(n, w, h);
        let map = geometry::then(&geometry::translation(x, y), &map);
        let clip = if s.get_box().overflow_x == style::computed_values::overflow_x::T::Visible {
            String::new()
        } else {
            self.clipping([x, y, w, h])
        };
        let at = At { m: geometry::then(&at.m, &map), vp, ..at };
        self.group(&IDENTITY, &clip, |writer| writer.group(&map, "", |writer| writer.children(Some(n), at)));
    }
    // The instance a `<use>` makes of the element it references (svg_geometry.rs `instance_bbox`, which its bounding box
    // is of) — at its `x` and `y`, where it has a box of its own.
    fn instance(&mut self, id: NodeId, n: &NodeData, s: &Arc<ComputedValues>, at: At) {
        let arena = self.arena;
        let Placed { at: step, size } = Placed::of(arena, n, Some(s), at.vp);
        let at = At { m: geometry::then(&at.m, &step), ..at };
        if let Some((target, tn)) = geometry::use_target(arena, id, n).and_then(|t| Some((t, arena.get(t)?))) {
            geometry::expand_use(arena, id, Some(s), target, || self.group(&step, "", |w| w.instanced(target, tn, size, at)));
            return;
        }
        self.external(id, n, s, |w, target, tn| w.group(&step, "", |w| w.instanced(target, tn, size, at)));
    }
    // …the one a `<use>` makes of an element of another document, written by `write` with a writer of that document's, its
    // resources' ids following these.
    fn external(&mut self, id: NodeId, n: &NodeData, s: &Arc<ComputedValues>, write: impl Fn(&mut Writer, NodeId, &NodeData)) {
        let written = geometry::expand_external(self.arena, id, n, Some(s), |arena, target, tn| self.apart(arena, target, |w| write(w, target, tn)));
        if let Some((carried, ())) = written {
            self.carry_on(carried);
        }
    }
    // What `write` writes with a writer of the document of `from`, another's than this one's, which goes on from this one…
    fn apart<R>(&self, arena: &RealmArena, from: NodeId, write: impl FnOnce(&mut Writer) -> R) -> (Carried, R) {
        let objects = Objects::default();
        let of = arena.asked_as();
        // (…with none of what was written and dropped, the document asked again once a face it lacked had come: `Styled::with_faces`)
        if self.shared.ids.replace(self.ids) > self.ids {
            let kept = |name: &Option<String>| name.as_ref().is_none_or(|name| name[1..].parse().is_ok_and(|id: usize| id <= self.ids));
            self.shared.made.borrow_mut().values_mut().for_each(|made| made.retain(|_, name| kept(name)));
        }
        let made = self.shared.made.borrow_mut().remove(&of).unwrap_or_default();
        let mut writer = Writer {
            ids: self.ids,
            srgb: self.srgb,
            in_resource: self.in_resource,
            shared: self.shared.clone(),
            made,
            ..Writer::new(arena, from, &objects, self.page, self.limit)
        };
        let answer = write(&mut writer);
        let Writer { out, defs, made, ids, .. } = writer;
        self.shared.made.borrow_mut().insert(of, made);
        self.shared.ids.set(ids);
        (Carried { out, defs, ids }, answer)
    }
    // …and this one from there.
    fn carry_on(&mut self, Carried { out, defs, ids }: Carried) {
        self.out.push_str(&out);
        self.defs.push_str(&defs);
        self.ids = ids;
    }
    // …of `target`, a `<symbol>` or an `<svg>` in a viewport of the `size` its `<use>` gives it.
    fn instanced(&mut self, target: NodeId, tn: &NodeData, size: [Option<f64>; 2], at: At) {
        if &*tn.local_name != "symbol" {
            return self.element(target, at, size);
        }
        let arena = self.arena;
        let Some(ts) = geometry::style(arena, target) else { return };
        let (own, vp) = geometry::into(arena, target, tn, Some(&ts), at.vp);
        let at = self.filtered(&ts, At { m: geometry::then(&at.m, &own), vp, ..at });
        let effects = self.effects(target, &ts, at);
        self.affected(&own, &effects, |w| w.viewport(tn, &ts, size, at));
    }

    fn shape(&mut self, n: &NodeData, s: &ComputedValues, d: &str, at: At) {
        let d = escaped(d);
        let dash_unit = dash_unit(n, || geometry::path_length(&d));
        let mut markers = String::new();
        if matches!(&*n.local_name, "path" | "line" | "polyline" | "polygon") {
            let svg = s.get_inherited_svg();
            for (name, marker) in [("marker-start", &svg.marker_start), ("marker-mid", &svg.marker_mid), ("marker-end", &svg.marker_end)] {
                let style::values::computed::url::UrlOrNone::Url(url) = marker else { continue };
                if let Some(id) = self.resourced(url, MARKER, |w, marker, _| w.marker(marker, at)).flatten() {
                    let _ = write!(markers, r#" {name}="url(#{id})""#);
                }
            }
        }
        let hints = hints(s);
        let svg = s.get_inherited_svg();
        let served = [&svg.fill, &svg.stroke].iter().any(|paint| matches!(paint.kind, style::values::generics::svg::GenericSVGPaintKind::PaintServer(_)));
        let tiled = Some(()).filter(|_| served).and_then(|()| geometry::shape_bbox(&geometry::shape(self.arena, n, Some(s), at.vp)?));
        let own = Space { mirrored: mirrored(&at.m), tiled: tiled.map(|bbox| (bbox, at.m)), ..Space::of(at.vp) };
        let fill = self.fill(s, own);
        // (…a stroke that does not scale is one of the path as the outer `<svg>`'s content box has it, its paint that of the
        // path's own space: SVG 2 §8.12)
        let host = geometry::invert(&self.page).map(|back| geometry::then(&back, &at.m)).filter(|_| geometry::still_stroke(s));
        let host = host.and_then(|host| Some((host, geometry::invert(&host)?)));
        let space = host.map_or(own, |(m, _)| Space { bbox: tiled, m, ..Space::of(at.vp) });
        let (paint, line) = self.stroke(s, space, dash_unit);
        let Some((host, back)) = host.filter(|_| paint != NO_STROKE) else {
            let _ = write!(self.out, r#"<path d="{d}"{fill}{paint}{line}{hints}{markers}/>"#);
            return;
        };
        let filled = format!(r#"<path d="{d}"{fill}{NO_STROKE}{line}{hints}{markers}/>"#);
        let stroked = format!(r#"<path{} d="{}" fill="none"{paint}{line}{hints}/>"#, transform("transform", &back), geometry::mapped_path(&d, &host));
        // (…painted in the order `paint-order` names the two in, the fill first where it names neither)
        let under = stroke_under(s);
        self.out.push_str(if under { &stroked } else { &filled });
        self.out.push_str(if under { &filled } else { &stroked });
    }
    // An `<image>`, its picture in the rectangle its geometry gives as its `preserveAspectRatio` fits it.
    fn image(&mut self, id: NodeId, n: &NodeData, s: &ComputedValues, at: At) {
        use style::computed_values::image_rendering::T as Rendering;
        let Some([x0, y0, x1, y1]) = geometry::shape(self.arena, n, Some(s), at.vp).and_then(|shape| geometry::shape_bbox(&shape)).filter(|b| b[2] > b[0] && b[3] > b[1]) else { return };
        let rendering = if matches!(s.get_inherited_box().image_rendering, Rendering::Auto) { "" } else { r#" image-rendering="optimizeSpeed""# };
        let (w, h) = (x1 - x0, y1 - y0);
        let fit = n.plain_attr("preserveAspectRatio");
        let image = self.shown(id, [w, h], &at.m, fit.map(str::to_owned));
        let fit = fit.map_or_else(String::new, |v| format!(r#" preserveAspectRatio="{}""#, escaped(v)));
        let _ = write!(self.out, r#"<image x="{x0}" y="{y0}" width="{w}" height="{h}"{fit}{rendering} href="image:{image}"/>"#);
    }
    // A `<text>`: each fragment of its layout as its glyphs' outlines, filled and stroked as the element it is in is — one that
    // has colours of its own as its picture in place of each, what of it is in the text's colour in that paint's, black for a
    // paint server's, and all of it as clear as that is (Chrome; Firefox draws none of it, or less, but in a plain fill) — a
    // paint server's box the whole text's (SVG 2 §8.10: "the bounding box of the `text` element"), its em boxes and not its
    // ink, as a filter's and a mask's of it or of a group around it is. A `<tspan>`'s `opacity` is each fragment's (Chrome
    // and Firefox).
    fn text(&mut self, id: NodeId, at: At) {
        let arena = self.arena;
        let bbox = geometry::text_bbox(arena, id, None, at.vp);
        if let Some([x0, y0, x1, y1]) = bbox {
            self.extent([x0, y0, x1 - x0, y1 - y0]);
        }
        let space = Space { bbox, ..Space::of(at.vp) };
        for fragment in text_layout(arena, id, None, at.vp).iter().flatten() {
            let Some(s) = geometry::style(arena, fragment.owner).filter(|s| !fragment.hidden && !geometry::invisible(s)) else { continue };
            let (fill, (paint, line), hints) = (self.fill(&s, space), self.stroke(&s, space, 1.0), hints(&s));
            let svg = s.get_inherited_svg();
            let inks = [(&fill, &svg.fill, &svg.fill_opacity), (&paint, &svg.stroke, &svg.stroke_opacity)].map(|(written, paint, faded)| {
                let (color, alpha) = match &paint.kind {
                    style::values::generics::svg::GenericSVGPaintKind::Color(c) => {
                        let Color { rgb, a, .. } = Color::of(s.resolve_color(c));
                        (rgb, a)
                    }
                    _ => ([0; 3], 1.0),
                };
                (!written.contains(r#"="none""#)).then_some((color, alpha * opacity(faded)))
            });
            let scale = geometry::scale_of(&at.m);
            let foregrounds = inks.map(|ink| ink.map(|(color, _)| color));
            let Some(((rings, coloured), map)) = drawn(fragment, scale, |text, set, width| crate::text::lettering(text, set, width, foregrounds)) else { continue };
            let inside = std::iter::successors(Some(fragment.owner), |&at| arena.get(at)?.parent).take_while(|&at| at != id);
            let faded: f32 = inside.filter_map(|at| geometry::style(arena, at)).map(|s| s.get_effects().opacity).product();
            let faded = if faded == 1.0 { String::new() } else { format!(r#" opacity="{faded}""#) };
            // (…the shape of a glyph of colours of its own, whichever paint it is in: Chrome and Firefox)
            let shapes: Vec<_> = coloured.iter().filter_map(|(_, pictures)| pictures.iter().flatten().next()).collect();
            self.text_shadows(fragment, &s, (rings_path(&rings, scale, &map), &shapes, scale, &map), space, at, &faded);
            self.decorate(fragment, space, TextDecorationLine::UNDERLINE | TextDecorationLine::OVERLINE, &faded);
            if coloured.is_empty() {
                let _ = write!(self.out, r#"<path d="{}"{fill}{paint}{line}{hints}{faded}/>"#, rings_path(&rings, scale, &map));
            } else {
                // (…each glyph over the one before in either paint)
                let mut passes = [(0, format!("{fill}{hints}")), (1, format!(r#" fill="none"{paint}{line}{hints}"#))];
                if stroke_under(&s) {
                    passes.reverse();
                }
                let _ = write!(self.out, "<g{faded}>");
                for (pass, attributes) in passes {
                    let Some((_, alpha)) = inks[pass] else { continue };
                    let mut from = 0;
                    for (to, picture) in coloured.iter().map(|(after, pictures)| (*after, pictures[pass].as_ref())).chain([(rings.len(), None)]) {
                        if from < to {
                            let _ = write!(self.out, r#"<path d="{}"{attributes}/>"#, rings_path(&rings[from..to], scale, &map));
                            from = to;
                        }
                        if let Some(picture) = picture {
                            self.glyph_picture(picture, alpha, scale, &map);
                        }
                    }
                }
                self.out.push_str("</g>");
            }
            self.decorate(fragment, space, TextDecorationLine::LINE_THROUGH, &faded);
        }
    }
    // The shadows of a fragment of style `s`, the last its style names under the others: its glyphs' outlines `d`, the `shapes` of
    // those of colours of their own, on a line `map` maps from `size` times the text's, and the lines that decorate it, in the
    // shadow's colour where they are painted in any. What a shadow is off by and is blurred by is in CSS pixels whatever scales the
    // text, along the axes the text is transformed to and its glyphs are turned to by `rotate` (Chrome and Firefox) — but not by its
    // writing mode (Firefox's: an offset is physical, CSS Text Decoration 3 §4).
    fn text_shadows(&mut self, fragment: &Fragment, s: &ComputedValues, (d, shapes, size, map): (String, &[&crate::text::GlyphPicture], f64, &Affine), space: Space, at: At, faded: &str) {
        let shadows = &s.get_inherited_text().text_shadow.0;
        if shadows.is_empty() {
            return;
        }
        let scale = geometry::scale_of(&at.m);
        let (sin, cos) = (fragment.rotate - crate::svg_text_layout::line_turn(s)).to_radians().sin_cos();
        for shadow in shadows.iter().rev() {
            let [x, y] = [&shadow.horizontal, &shadow.vertical].map(|v| f64::from(v.px()) / scale);
            let (color, alpha) = color(s, &shadow.color);
            let sigma = f64::from(shadow.blur.0.px()) / 2.0 / scale;
            let blur = if sigma > 0.0 { self.unbounded(&format!(r#"<feGaussianBlur stdDeviation="{sigma}" color-interpolation-filters="sRGB"/>"#), &at.m, at.reach + 3.0 * sigma * scale) } else { None };
            let moved = transform("transform", &[1.0, 0.0, 0.0, 1.0, cos * x - sin * y, sin * x + cos * y]);
            let _ = write!(self.out, r#"<g opacity="{alpha}"{}><g{moved}{faded}>"#, blur.unwrap_or_default());
            let cast = |w: &mut Self, s: &ComputedValues, d: &str| {
                let svg = s.get_inherited_svg();
                let fill = if matches!(svg.fill.kind, style::values::generics::svg::GenericSVGPaintKind::None) { r#" fill="none""#.to_owned() } else { format!(r#" fill="{color}""#) };
                let (paint, line) = w.stroke(s, space, 1.0);
                let paint = if paint == NO_STROKE { paint } else { format!(r#" stroke="{color}""#) };
                let _ = write!(w.out, r#"<path d="{d}"{fill}{paint}{line}/>"#);
            };
            cast(self, s, &d);
            let ink = Color::of(s.resolve_color(&shadow.color)).rgb;
            for shape in shapes {
                self.glyph_picture(&shape.in_colour(ink), 1.0, size, map);
            }
            for (s, d) in self.lines(fragment, TextDecorationLine::UNDERLINE | TextDecorationLine::OVERLINE | TextDecorationLine::LINE_THROUGH) {
                cast(self, &s, &d);
            }
            self.out.push_str("</g></g>");
        }
    }
    // A glyph's picture, on a line `map` maps from `scale` times the text's size, as opaque as `alpha`.
    fn glyph_picture(&mut self, picture: &crate::text::GlyphPicture, alpha: f64, scale: f64, map: &Affine) {
        let Some(Picture::Pixels(png)) = png(picture.size, &picture.rgba) else { return };
        let [x, y, w, h] = picture.at;
        let place = transform("transform", &geometry::then(map, &[1.0 / scale, 0.0, 0.0, 1.0 / scale, 0.0, 0.0]));
        let png = crate::data_url::base64_encode(&png);
        let _ = write!(self.out, r#"<image x="{x}" y="{y}" width="{w}" height="{h}" opacity="{alpha}"{place} href="data:image/png;base64,{png}"/>"#);
    }
    // The lines among `which` that decorate a fragment, the outermost element's first, each filled and stroked as the element
    // that declares it is (SVG 2 §11.13). (Each a whole one, whatever its `text-decoration-style`, that skips no ink.)
    fn decorate(&mut self, fragment: &Fragment, space: Space, which: TextDecorationLine, faded: &str) {
        for (s, d) in self.lines(fragment, which) {
            let (fill, (paint, stroke)) = (self.fill(&s, space), self.stroke(&s, space, 1.0));
            let _ = write!(self.out, r#"<path d="{d}"{fill}{paint}{stroke}{faded}/>"#);
        }
    }
    fn lines(&self, fragment: &Fragment, which: TextDecorationLine) -> Vec<(Arc<ComputedValues>, String)> {
        let arena = self.arena;
        let mut out = Vec::new();
        let inside = std::iter::successors(Some(fragment.owner), |&at| arena.get(at)?.parent).take_while(|&at| at != self.svg);
        let styles: Vec<Arc<ComputedValues>> = inside.filter_map(|at| geometry::style(arena, at)).filter(|s| s.get_text().text_decoration_line.intersects(which)).collect();
        for s in styles.iter().rev() {
            for line in crate::paint::text::lines(arena, s, which) {
                // (…its figures those of the font as it is zoomed, where the text's space is not)
                let [top, bottom] = [line.top, line.top + line.thickness].map(|y| y / f64::from(s.effective_zoom.value()));
                let rect = Ring::from([(0.0, top), (fragment.advance, top), (fragment.advance, bottom), (0.0, bottom)]);
                out.push((s.clone(), rings_path(&[rect], 1.0, &fragment.map())));
            }
        }
        out
    }

    // ── what an element is painted with ─────────────────────────────────────────────────────────────────────────────

    // …its fill, a paint server's in `space`.
    fn fill(&mut self, s: &ComputedValues, space: Space) -> String {
        use style::values::generics::basic_shape::FillRule;
        let svg = s.get_inherited_svg();
        let rule = if svg.fill_rule == FillRule::Evenodd { r#" fill-rule="evenodd""# } else { "" };
        self.paint("fill", &svg.fill, opacity(&svg.fill_opacity), s, space) + rule
    }
    // …its stroke, and the figures of its line — a dash's in units of `dash_unit`.
    fn stroke(&mut self, s: &ComputedValues, space: Space, dash_unit: f64) -> (String, String) {
        let svg = s.get_inherited_svg();
        let width = 2.0 * geometry::half_stroke(s, space.vp);
        let paint = if width > 0.0 { self.paint("stroke", &svg.stroke, opacity(&svg.stroke_opacity), s, space) } else { NO_STROKE.to_owned() };
        let mut line = format!(r#" stroke-width="{width}""#);
        if paint == NO_STROKE {
            return (paint, line);
        }
        let cap = svg.clone_stroke_linecap().to_css_string();
        let _ = write!(line, r#" stroke-linecap="{cap}" stroke-linejoin="{}" stroke-miterlimit="{}""#, svg.clone_stroke_linejoin().to_css_string(), svg.stroke_miterlimit.0);
        if let Some((dashes, offset)) = dashes(s, space.vp, dash_unit) {
            let dashes: Vec<String> = dashes.iter().map(f64::to_string).collect();
            let _ = write!(line, r#" stroke-dasharray="{}" stroke-dashoffset="{offset}""#, dashes.join(" "));
        }
        (paint, line)
    }
    // …one of the two: a colour, or a paint server's reference — its fallback for a reference to none, or to a
    // pattern of no tile or nothing in one (Chrome and Firefox: "none" to SVG 2 §14.3), "none" with no fallback or a gradient
    // that paints nothing (§13.2).
    fn paint(&mut self, name: &str, paint: &style::values::computed::svg::SVGPaint, opacity: f64, s: &ComputedValues, space: Space) -> String {
        use style::values::generics::svg::{GenericSVGPaintFallback as Fallback, GenericSVGPaintKind as Kind};
        let colored = |c: &style::values::computed::Color| {
            let (color, alpha) = color(s, c);
            format!(r#" {name}="{color}" {name}-opacity="{}""#, alpha * opacity)
        };
        let none = format!(r#" {name}="none""#);
        match &paint.kind {
            Kind::Color(c) => colored(c),
            Kind::PaintServer(url) => {
                let server = self.resourced(url, SERVER, |w, server, n| (w.server(server, space), &*n.local_name != "pattern"));
                let (server, gradient) = server.unwrap_or_default();
                match (server, &paint.fallback) {
                    (Some(id), _) => format!(r#" {name}="url(#{id})" {name}-opacity="{opacity}""#),
                    (None, Fallback::Color(c)) if !gradient => colored(c),
                    (None, _) => none,
                }
            }
            // (…a marker's content's of the path it marks: SVG 2 §13.4)
            Kind::ContextFill => format!(r#" {name}="context-fill" {name}-opacity="{opacity}""#),
            Kind::ContextStroke => format!(r#" {name}="context-stroke" {name}-opacity="{opacity}""#),
            _ => none,
        }
    }
    // …and as a whole (its group's attributes): its opacity, blending, clip, mask and filters.
    fn effects(&mut self, id: NodeId, s: &Arc<ComputedValues>, at: At) -> Vec<String> {
        use style::computed_values::isolation::T as Isolation;
        use style::computed_values::mix_blend_mode::T as Blend;
        let mut out = String::new();
        let effects = s.get_effects();
        if effects.opacity != 1.0 {
            let _ = write!(out, r#" opacity="{}""#, effects.opacity);
        }
        if effects.mix_blend_mode != Blend::Normal {
            let _ = write!(out, r#" style="mix-blend-mode:{}""#, effects.mix_blend_mode.to_css_string());
        } else if s.get_box().isolation == Isolation::Isolate {
            out.push_str(r#" style="isolation:isolate""#);
        }
        let mut clip = self.clip_attribute_of(id, s, at.vp);
        let mask = self.mask(id, s, at);
        out.extend(clip.take_if(|clip| mask.is_none() || clip.starts_with(CLIP)));
        out.extend(mask.map(|mask| mask_attribute(&mask)));
        // (…each filter on what the one before it made, in a group of its own: the renderer takes several of one group to be of
        // one region)
        let mut filters = self.filters(id, s, at);
        // (…the last in the group of the rest, but where both clip it: a layer the fewer, which the renderer cuts each of)
        out.extend(filters.pop_if(|last| !(out.contains(CLIP) && last.contains(CLIP))));
        // (…and a clip written as a mask in one of its own where there is a mask too, a group having one)
        std::iter::once(out).chain(clip).chain(filters.into_iter().rev()).collect()
    }
    // The bounding box of the element `id`, `[left, top, right, bottom]` in its user space, where the renderer's own is another: that
    // of a shape with markers, or of what holds one, counts them.
    fn bbox_apart(&self, id: NodeId, vp: [f64; 2]) -> Option<[f64; 4]> {
        if marked(self.arena, id) { geometry::fill_box(self.arena, id, vp) } else { None }
    }

    // ── resources ───────────────────────────────────────────────────────────────────────────────────────────────────

    // What `write` writes of the resource a `url()` names, one of the `<svg>`'s tree or of another document: None for none.
    fn resourced<R>(&mut self, url: &ComputedUrl, of: Kind, write: impl Fn(&mut Writer, NodeId, &NodeData) -> R) -> Option<R> {
        if let Some((id, n)) = geometry::own_resource(self.arena, self.svg, url, of) {
            return Some(write(self, id, n));
        }
        let (carried, answer) = geometry::with_external(self.arena, self.svg, url, of, |arena, _, id, n| self.apart(arena, id, |w| write(w, id, n)))?;
        self.carry_on(carried);
        Some(answer)
    }
    fn id(&mut self) -> String {
        self.ids += 1;
        format!("r{}", self.ids)
    }
    // The resource `id` written into the definitions once for each space it is asked in: its id there — none for one that
    // `write` finds nothing in, or that comes back to itself, whatever the space it does so in.
    fn resource(&mut self, id: NodeId, space: Space, write: impl FnOnce(&mut Self, &str) -> Option<()>) -> Option<String> {
        if geometry::expanding(id) {
            return None;
        }
        let key = (id, space.key());
        if let Some(made) = self.made.get(&key) {
            return made.clone();
        }
        let name = self.id();
        let out = std::mem::take(&mut self.out);
        let outer = std::mem::replace(&mut self.in_resource, true);
        let written = geometry::expand(id, || write(self, &name));
        self.in_resource = outer;
        let resource = std::mem::replace(&mut self.out, out);
        let made = written.map(|()| {
            self.defs.push_str(&resource);
            name
        });
        self.made.insert(key, made.clone());
        made
    }

    // A paint server (SVG 2 §13): a gradient or a pattern, each attribute it has not the one's its `href` references
    // (`chain`). Its bounding-box units left to the renderer, or resolved where they are of a box the path drawn has not.
    fn server(&mut self, id: NodeId, space: Space) -> Option<String> {
        let chain = self.chain(id);
        let arena = self.arena;
        let attr = |name: &str| chain.iter().find_map(|&(_, n)| n.plain_attr(name));
        let tag = &*arena.get(id)?.local_name;
        let units = if tag == "pattern" { "patternUnits" } else { "gradientUnits" };
        let boxed = attr(units) != Some("userSpaceOnUse");
        let Space { vp, bbox, tiled, m, mirrored: shown, .. } = space;
        let tiles = tag == "pattern";
        let content_boxed = tiles && attr("patternContentUnits") == Some("objectBoundingBox") && attr("viewBox").is_none();
        let s = geometry::style(arena, id);
        let [fx, fy, fr] = if boxed { [1.0; 3] } else { [vp[0], vp[1], geometry::diagonal(vp)] };
        let lengths = Lengths::new(arena, s.as_deref());
        let length = |name: &str, basis: f64, or: f64| attr(name).and_then(|v| lengths.px(v, basis)).unwrap_or(or * basis);
        // (…the transform of the first of them that has one, its attribute's or a rule's)
        let declared = || {
            let declared = chain.iter().find_map(|&(server, n)| {
                let s = geometry::style(arena, server).filter(|s| crate::geometry::has_transform(s.get_box()))?;
                Some(geometry::declared_transform(arena, server, n, &s, vp))
            });
            declared.unwrap_or(IDENTITY)
        };
        // (…of a tile that may be too large for an image alone, by a margin: the renderer's own box is a little other than this one, and
        // a definition is written for each)
        let large = |[x0, y0, x1, y1]: [f64; 4], shown: &Affine| {
            let m = geometry::then(shown, &declared());
            let [w, h] = if boxed { [x1 - x0, y1 - y0] } else { [1.0; 2] };
            let area = length("width", fx, 0.0) * w * length("height", fy, 0.0) * h * m[0].hypot(m[1]) * m[2].hypot(m[3]);
            area > crate::image_decode::MAX_AREA as f64 / 16.0
        };
        let bbox = bbox.or_else(|| tiled.filter(|(bbox, shown)| tiles && (boxed || content_boxed) && large(*bbox, shown)).map(|(bbox, _)| bbox));
        let bbox = bbox.filter(|b| (boxed || content_boxed) && b[2] > b[0] && b[3] > b[1]);
        self.resource(id, Space { bbox, ..space }, |w, name| {
            let declared = declared();
            let to_box = bbox.map_or(IDENTITY, |[x0, y0, x1, y1]| [x1 - x0, 0.0, 0.0, y1 - y0, x0, y0]);
            let of_box = if boxed && bbox.is_none() { "objectBoundingBox" } else { "userSpaceOnUse" };
            if tiles {
                let own = geometry::then(&m, &declared);
                let [x, y, width, height] = [length("x", fx, 0.0), length("y", fy, 0.0), length("width", fx, 0.0), length("height", fy, 0.0)];
                let ([x, y], [width, height]) = if boxed { (geometry::apply(&to_box, x, y), [width * to_box[0], height * to_box[3]]) } else { ([x, y], [width, height]) };
                if !(width > 0.0 && height > 0.0) {
                    return None;
                }
                let mut fit = String::new();
                for name in ["viewBox", "preserveAspectRatio", "patternContentUnits"].into_iter().take(if bbox.is_some() { 2 } else { 3 }) {
                    if let Some(v) = attr(name) {
                        let _ = write!(fit, r#" {name}="{}""#, escaped(v));
                    }
                }
                let (content, cn) = *chain.iter().find(|(_, n)| n.children.iter().any(|&c| arena.is_element(c)))?;
                if chain.iter().find(|(_, n)| n.plain_attr("viewBox").is_some()).is_some_and(|(_, n)| geometry::viewbox_empty(n)) {
                    return None;
                }
                let vp = attr("viewBox").map(geometry::numbers).filter(|v| v.len() == 4).map_or(vp, |v| [v[2], v[3]]);
                // (…a tile shown mirrored drawn mirrored, for the renderer to place its pixels and not to resample them, which
                // blurs its edges: of the user space's units alone, those of a box or a `viewBox` not turning with it)
                let turned = mirrored(&own);
                let flip = [0, 1].map(|k| of_box == "userSpaceOnUse" && fit.is_empty() && !content_boxed && shown[k] != turned[k]);
                let sign = flip.map(|flip| if flip { -1.0 } else { 1.0 });
                let (x, y) = (if flip[0] { -x - width } else { x }, if flip[1] { -y - height } else { y });
                let own = transform("patternTransform", &geometry::then(&own, &[sign[0], 0.0, 0.0, sign[1], 0.0, 0.0]));
                // (…its content of the tile's own corner, in units of the box where it is of that)
                let mirror = [sign[0], 0.0, 0.0, sign[1], if flip[0] { width } else { 0.0 }, if flip[1] { height } else { 0.0 }];
                let _ = write!(w.out, r#"{PATTERN}{name}" patternUnits="{of_box}" x="{x}" y="{y}" width="{width}" height="{height}"{own}{fit}>"#);
                let content_m = if content_boxed && bbox.is_some() { geometry::then(&mirror, &[to_box[0], 0.0, 0.0, to_box[3], 0.0, 0.0]) } else { mirror };
                geometry::expand(content, || w.group(&content_m, "", |w| w.children(Some(cn), At { m: w.page, vp, reach: MOST_REACH })));
                w.out.push_str("</pattern>");
                return Some(());
            }
            let own = transform("gradientTransform", &geometry::then(&geometry::then(&m, &to_box), &declared));
            let spread = attr("spreadMethod").map_or_else(String::new, |v| format!(r#" spreadMethod="{}""#, escaped(v)));
            let _ = write!(w.out, r#"<{tag} id="{name}" gradientUnits="{of_box}"{own}{spread}"#);
            if tag == "linearGradient" {
                let line = [length("x1", fx, 0.0), length("y1", fy, 0.0), length("x2", fx, 1.0), length("y2", fy, 0.0)];
                let _ = write!(w.out, r#" x1="{}" y1="{}" x2="{}" y2="{}">"#, line[0], line[1], line[2], line[3]);
            } else {
                let (cx, cy, r) = (length("cx", fx, 0.5), length("cy", fy, 0.5), length("r", fr, 0.5));
                let focus = |name: &str, basis: f64, or: f64| if attr(name).is_some() { length(name, basis, 0.0) } else { or };
                let (x, y) = (focus("fx", fx, cx), focus("fy", fy, cy));
                let _ = write!(w.out, r#" cx="{cx}" cy="{cy}" r="{r}" fx="{x}" fy="{y}" fr="{}">"#, length("fr", fr, 0.0));
            }
            let stops = |n: &NodeData| -> Vec<NodeId> { n.children.iter().copied().filter(|&c| arena.get(c).is_some_and(|n| geometry::is_svg(n) && &*n.local_name == "stop")).collect() };
            let stops = chain.iter().map(|(_, n)| stops(n)).find(|stops| !stops.is_empty())?;
            for (stop, s) in stops.into_iter().filter_map(|stop| Some((arena.get(stop)?, geometry::style(arena, stop)?))) {
                let offset = stop.plain_attr("offset").and_then(number_or_percentage).unwrap_or(0.0);
                let svg = s.get_svg();
                let (color, alpha) = color(&s, &svg.stop_color);
                let _ = write!(w.out, r#"<stop offset="{offset}" stop-color="{color}" stop-opacity="{}"/>"#, alpha * f64::from(svg.stop_opacity));
            }
            let _ = write!(w.out, "</{tag}>");
            Some(())
        })
    }
    // …the elements `id` takes what it has not from: itself, then each its `href` references of its kind.
    fn chain(&self, id: NodeId) -> Vec<(NodeId, &'a NodeData)> {
        let pattern = |n: &NodeData| &*n.local_name == "pattern";
        let mut chain: Vec<(NodeId, &NodeData)> = self.arena.get(id).map(|n| (id, n)).into_iter().collect();
        while let Some(&(last, n)) = chain.last() {
            let next = n.svg_href().and_then(|href| geometry::resource(self.arena, last, href)).filter(|next| chain.iter().all(|(id, _)| id != next));
            let Some((next, nn)) = next.and_then(|next| Some((next, self.arena.get(next)?))) else { break };
            if pattern(nn) != pattern(n) || !matches!(&*nn.local_name, "linearGradient" | "radialGradient" | "pattern") {
                break;
            }
            chain.push((next, nn));
        }
        chain
    }

    // A `<marker>` (SVG 2 §13.7).
    fn marker(&mut self, id: NodeId, at: At) -> Option<String> {
        let (arena, n) = (self.arena, self.arena.get(id)?);
        self.resource(id, Space::of(at.vp), |w, name| {
            let s = geometry::style(arena, id)?;
            let length = |name: &str, basis: f64, or: f64| geometry::attr_length(arena, n, Some(&s), name, basis).unwrap_or(or);
            let (width, height) = (length("markerWidth", at.vp[0], 3.0), length("markerHeight", at.vp[1], 3.0));
            if !(width > 0.0 && height > 0.0) || geometry::viewbox_empty(n) {
                return None;
            }
            let (_, vp) = geometry::viewbox_map(n, width, height);
            let place = |name: &str, k: usize| match n.plain_attr(name) {
                Some("left" | "top") => 0.0,
                Some("center") => vp[k] / 2.0,
                Some("right" | "bottom") => vp[k],
                _ => length(name, vp[k], 0.0),
            };
            let _ = write!(w.out, r#"<marker id="{name}" markerWidth="{width}" markerHeight="{height}" refX="{}" refY="{}""#, place("refX", 0), place("refY", 1));
            for name in ["markerUnits", "orient", "viewBox", "preserveAspectRatio"] {
                if let Some(v) = n.plain_attr(name) {
                    let _ = write!(w.out, r#" {name}="{}""#, escaped(v));
                }
            }
            w.out.push_str(if s.get_box().overflow_x == style::computed_values::overflow_x::T::Visible { r#" overflow="visible">"# } else { ">" });
            w.children(Some(n), At { m: at.m, vp, reach: MOST_REACH });
            w.out.push_str("</marker>");
            Some(())
        })
    }

    // The mask of an element (CSS Masking 1 §7): the `<mask>` its `mask-image` names, by the luminance or the alpha of its
    // content as its `mask-mode` or else its `mask-type` says — or, of images, a picture the painter paints.
    fn mask(&mut self, id: NodeId, s: &Arc<ComputedValues>, at: At) -> Option<String> {
        use style::computed_values::mask_mode::single_value::T as Mode;
        use style::values::computed::Image;
        let layers = &s.get_svg().mask_image.0;
        if layers.iter().all(|image| matches!(image, Image::None)) {
            return None;
        }
        if let [image @ Image::Url(_)] = &layers[..] {
            let by_alpha = match s.get_svg().mask_mode.0[0] {
                Mode::MatchSource => None,
                mode => Some(mode == Mode::Alpha),
            };
            let space = Space { bbox: self.bbox_apart(id, at.vp), ..Space::of(at.vp) };
            if let Some(written) = self.mask_named(image, space, by_alpha) {
                return written;
            }
        }
        if self.painted && !self.in_resource {
            return self.painted_mask(id, s, at);
        }
        layers.iter().find_map(|image| self.mask_named(image, Space::of(at.vp), None))?
    }
    // …the `<mask>` an `image` of its names, where it does.
    fn mask_named(&mut self, image: &style::values::computed::Image, space: Space, by_alpha: Option<bool>) -> Option<Option<String>> {
        let style::values::generics::image::GenericImage::Url(url) = image else { return None };
        self.resourced(url, MASK, |w, id, _| w.mask_element(id, space, by_alpha))
    }
    // …the painter's: None for no image, or one alone that has none to show (Chrome and Firefox, where §7.1 has it a transparent black
    // one, as it is to a CSS box, and among others).
    fn painted_mask(&mut self, id: NodeId, s: &Arc<ComputedValues>, At { m, vp, .. }: At) -> Option<String> {
        let svg = s.get_svg();
        if matches!(&svg.mask_image.0[..], [image] if !crate::paint::masks_svg(self.arena, image)) {
            return None;
        }
        let name = self.id();
        // (…that of what has no box nothing: Chrome and Firefox)
        let Some(boxes) = geometry::reference_boxes(self.arena, id, vp) else {
            let _ = write!(self.defs, r#"<mask id="{name}"/>"#);
            return Some(name);
        };
        let [left, top, right, bottom] = self.limit;
        let reach = if svg.mask_clip.0.contains(&style::values::specified::background::BackgroundClip::NoClip) {
            Some(self.limit)
        } else {
            let corners = boxes.iter().flat_map(|&[x, y, w, h]| [[x, y], [x + w, y], [x, y + h], [x + w, y + h]]);
            let shown = geometry::union_points(corners.map(|[x, y]| geometry::apply(&m, x, y)));
            shown.map(|[x0, y0, x1, y1]| [x0.floor().max(left), y0.floor().max(top), x1.ceil().min(right), y1.ceil().min(bottom)])
        };
        // (…one with nothing of it shown masks all)
        let picture = geometry::invert(&m).zip(reach.filter(|[x0, y0, x1, y1]| x1 > x0 && y1 > y0)).map(|(back, [x0, y0, x1, y1])| (back, [x0, y0, x1 - x0, y1 - y0]));
        let region = picture.map_or([0.0, 0.0, 1.0, 1.0], |(back, [x, y, w, h])| crate::paint::transformed_bounds(&back, [x - 1.0, y - 1.0, w + 2.0, h + 2.0]));
        let _ = write!(self.defs, r#"<mask id="{name}"{} style="mask-type:alpha">"#, mask_region(region));
        if let Some((back, rect @ [x, y, w, h])) = picture {
            let (at, back) = (self.objects.len() + self.masks.len(), transform("transform", &back));
            let _ = write!(self.defs, r#"<g{back}><image x="{x}" y="{y}" width="{w}" height="{h}" image-rendering="optimizeSpeed" href="object:{at}"/></g>"#);
            self.masks.push(Masked { el: id, s: s.clone(), map: m, vp, boxes, rect });
        }
        self.defs.push_str("</mask>");
        Some(name)
    }
    // …in `space`, whose bounding box its units are resolved in where it has one; by its content's alpha or not as
    // `by_alpha` says, where that is said.
    fn mask_element(&mut self, id: NodeId, space: Space, by_alpha: Option<bool>) -> Option<String> {
        use style::computed_values::mask_type::T as MaskType;
        let (arena, n) = (self.arena, self.arena.get(id)?);
        let form = by_alpha.map_or(Form::Own, |alpha| if alpha { Form::Alpha } else { Form::Luminance });
        self.resource(id, Space { form, ..space }, |w, name| {
            let s = geometry::style(arena, id)?;
            let vp = geometry::content_viewport(arena, id, || space.vp);
            let ([x, y, width, height], boxed) = region(arena, n, Some(&s), "maskUnits", &space);
            let content = n.plain_attr("maskContentUnits") == Some("objectBoundingBox");
            let to_box = space.bbox.filter(|_| content).map_or(IDENTITY, |[x0, y0, x1, y1]| [x1 - x0, 0.0, 0.0, y1 - y0, x0, y0]);
            let content = content && space.bbox.is_none();
            let named = |boxed: bool| if boxed { "objectBoundingBox" } else { "userSpaceOnUse" };
            let alpha = by_alpha.unwrap_or(s.get_svg().mask_type == MaskType::Alpha);
            let kind = if alpha { r#" style="mask-type:alpha""# } else { "" };
            let own = w.mask(id, &s, At { m: w.page, vp, reach: MOST_REACH }).map_or_else(String::new, |own| mask_attribute(&own));
            let _ = write!(
                w.out,
                r#"<mask id="{name}" maskUnits="{}" maskContentUnits="{}" x="{x}" y="{y}" width="{width}" height="{height}"{kind}{own}>"#,
                named(boxed),
                named(content)
            );
            w.group(&to_box, "", |w| w.children(Some(n), At { m: geometry::then(&w.page, &to_box), vp, reach: MOST_REACH }));
            w.out.push_str("</mask>");
            Some(())
        })
    }

    // The clip of an element (CSS Masking 1 §5): the `<clipPath>` its `clip-path` names, or its basic shape's region.
    fn clip(&mut self, id: NodeId, s: &ComputedValues, vp: [f64; 2]) -> Option<String> {
        use style::values::computed::basic_shape::ClipPath;
        match &s.get_svg().clip_path {
            ClipPath::None => None,
            ClipPath::Url(url) => {
                let bbox = self.bbox_apart(id, vp);
                self.resourced(url, CLIP_PATH, |w, clip, _| w.clip_path(clip, Space { bbox, ..Space::of(vp) }))?
            }
            _ => {
                let (d, nonzero) = geometry::clip_outline(self.arena, id, s, vp)?;
                let name = self.id();
                let rule = if nonzero { "" } else { r#" clip-rule="evenodd""# };
                let _ = write!(self.defs, r#"<clipPath id="{name}"><path d="{d}"{rule}/></clipPath>"#);
                Some(name)
            }
        }
    }
    // …the attribute that clips a group of it so. A `<clipPath>` of several children, one clipped itself, is written as a mask: the
    // renderer has what two of them hold outside of it.
    fn clip_attribute_of(&mut self, id: NodeId, s: &ComputedValues, vp: [f64; 2]) -> Option<String> {
        use style::values::computed::basic_shape::ClipPath;
        if let ClipPath::Url(url) = &s.get_svg().clip_path {
            if self.resourced(url, CLIP_PATH, |w, _, n| overlaps(w.arena, n)) == Some(true) {
                let space = Space { bbox: geometry::fill_box(self.arena, id, vp), form: Form::Clipping, ..Space::of(vp) };
                return self.resourced(url, CLIP_PATH, |w, clip, _| w.clip_path(clip, space))?.map(|mask| mask_attribute(&mask));
            }
        }
        self.clip(id, s, vp).map(|clip| clip_attribute(&clip))
    }
    fn clip_path(&mut self, id: NodeId, space: Space) -> Option<String> {
        let (arena, n) = (self.arena, self.arena.get(id)?);
        self.resource(id, space, |w, name| {
            let vp = geometry::content_viewport(arena, id, || space.vp);
            let s = geometry::style(arena, id)?;
            let mut m = geometry::element_transform(arena, id, n, Some(&s), vp);
            let mut units = "";
            if n.plain_attr("clipPathUnits") == Some("objectBoundingBox") {
                match space.bbox {
                    Some([x0, y0, x1, y1]) => m = geometry::then(&m, &[x1 - x0, 0.0, 0.0, y1 - y0, x0, y0]),
                    None => units = r#" clipPathUnits="objectBoundingBox""#,
                }
            }
            let m = transform("transform", &m);
            let own = w.clip(id, &s, vp).map_or_else(String::new, |own| clip_attribute(&own));
            let (open, close) = if space.form == Form::Clipping {
                let region = mask_region(around(space.bbox.unwrap_or_default()));
                (format!(r#"<mask id="{name}"{region} style="mask-type:alpha"><g{m}{own}>"#), "</g></mask>")
            } else {
                (format!(r#"<clipPath id="{name}"{m}{units}{own}>"#), "</clipPath>")
            };
            w.out.push_str(&open);
            for &c in &n.children {
                w.clip_child(c, &IDENTITY, vp);
            }
            w.out.push_str(close);
            Some(())
        })
    }
    // …one child of a `<clipPath>`, the area of its shape or its text, or of the one a `<use>` of it names (`clip_child_region`,
    // the hit test's).
    fn clip_child(&mut self, id: NodeId, m: &Affine, vp: [f64; 2]) {
        use style::values::generics::basic_shape::FillRule;
        let arena = self.arena;
        let Some(n) = arena.get(id).filter(|n| geometry::is_svg(n)) else { return };
        let Some(s) = geometry::style(arena, id).filter(|s| !geometry::undisplayed(arena, id, n, Some(s)) && !geometry::invisible(s)) else { return };
        let (own, vp) = geometry::into(arena, id, n, Some(&s), vp);
        let m = geometry::then(m, &own);
        let d = match &*n.local_name {
            "use" => {
                let [x, y] = geometry::use_origin(arena, n, Some(&s), vp);
                let step = geometry::then(&m, &geometry::translation(x, y));
                let plain = |t: &NodeData| &*t.local_name != "use";
                match geometry::use_target(arena, id, n) {
                    Some(target) if arena.get(target).is_some_and(plain) => {
                        geometry::expand_use(arena, id, Some(&s), target, || self.clip_child(target, &step, vp));
                    }
                    Some(_) => {}
                    None => self.external(id, n, &s, |w, target, tn| if plain(tn) { w.clip_child(target, &step, vp) }),
                }
                return;
            }
            "text" => {
                let fragments = text_layout(arena, id, None, vp).unwrap_or_default();
                fragments.iter().filter(|f| !f.hidden).filter_map(|f| glyphs(f, geometry::scale_of(&geometry::then(&self.page, &m)))).collect()
            }
            "image" | "foreignObject" => return,
            _ => escaped(&geometry::equivalent_path(arena, n, Some(&s), vp).unwrap_or_default()),
        };
        let clip = self.clip(id, &s, vp).map_or_else(String::new, |clip| clip_attribute(&clip));
        let rule = if s.get_inherited_svg().clip_rule == FillRule::Evenodd { r#" clip-rule="evenodd" fill-rule="evenodd""# } else { "" };
        let _ = write!(self.out, r#"<path d="{d}"{}{rule}{clip}/>"#, transform("transform", &m));
    }

    // The attributes of an element's filters (Filter Effects 1), each of a group round the one before: each function as computed,
    // each `<filter>` it names copied — none of them where it names one that is none: "the whole filter chain is ignored". An
    // offset is written `turned`: the renderer filters the picture upright, whatever the user space's map to it, `m`, makes of
    // its axes.
    fn filters(&mut self, id: NodeId, s: &ComputedValues, At { m, vp, reach }: At) -> Vec<String> {
        use style::values::generics::effects::GenericFilter as Filter;
        let mut out: Vec<String> = Vec::new();
        let filters = &s.get_effects().filter.0;
        for filter in filters.iter() {
            match filter {
                Filter::Url(url) => {
                    // (…which the renderer places a subregion in units of wrong)
                    let boxed = self.resourced(url, FILTER, |w, _, n| n.plain_attr("primitiveUnits") == Some("objectBoundingBox") || by_region(w.arena, n));
                    let bbox = if boxed == Some(true) { geometry::fill_box(self.arena, id, vp) } else { self.bbox_apart(id, vp) };
                    let written = self.resourced(url, FILTER, |w, id, _| {
                        let name = if undone(w.arena, id) { None } else { w.filter(id, Space { bbox, ..Space::of(vp) }, &m, reach) }?;
                        // (…upright, and so is the region it cuts by: one turned is cut again)
                        let [_, b, c, ..] = turned(&m);
                        let clip = if b != 0.0 || c != 0.0 { w.region_clip(id, vp) } else { String::new() };
                        Some(filter_attribute(&name) + &clip)
                    });
                    let Some(written) = written else { return Vec::new() };
                    out.extend(written);
                }
                Filter::DropShadow(shadow) => {
                    let (color, alpha) = color(s, &shadow.color);
                    let [dx, dy] = geometry::apply(&turned(&m), f64::from(shadow.horizontal.px()), f64::from(shadow.vertical.px()));
                    let id = self.id();
                    let shadow = cast(&id, "", [dx, dy], &shadow.blur.0.px().to_string(), &format!(r#"flood-color="{color}" flood-opacity="{alpha}""#), "sRGB", "");
                    out.extend(self.unbounded(&shadow, &m, reach));
                }
                Filter::Blur(sigma) => out.extend(self.unbounded(&format!(r#"<feGaussianBlur stdDeviation="{}" color-interpolation-filters="sRGB"/>"#, sigma.0.px()), &m, reach)),
                function => {
                    let Some(Step::Colors { matrix, alpha }) = function_step(function, &IDENTITY, &AbsoluteColor::BLACK) else { continue };
                    let values = color_matrix(matrix, [0.0, 0.0, 0.0, alpha, 0.0]);
                    out.extend(self.unbounded(&format!(r#"<feColorMatrix values="{values}" color-interpolation-filters="sRGB"/>"#), &m, reach));
                }
            }
        }
        out
    }
    // A filter function as the `<filter>` of the `primitives` it is, its region what may show: as far as what is shown goes in the
    // user space `m` maps to the picture, and `reach` past that — of which `tree` takes what there is something in. (The renderer's
    // own of a function goes by the box round the element, its stroke out of it.)
    fn unbounded(&mut self, primitives: &str, m: &Affine, reach: f64) -> Option<String> {
        let region = self.within(m, reach)?;
        let id = format!("{FUNCTION}{}", self.id());
        self.defs.extend([&*function_tag(&id, region), ">", primitives, "</filter>"]);
        Some(filter_attribute(&id))
    }
    // The attribute that clips a group to the region of the `<filter>` `id`.
    fn region_clip(&mut self, id: NodeId, vp: [f64; 2]) -> String {
        let (rect, boxed) = self.arena.get(id).map_or_else(Default::default, |n| region(self.arena, n, geometry::style(self.arena, id).as_deref(), "filterUnits", &Space::of(vp)));
        self.clipping_in(rect, if boxed { r#" clipPathUnits="objectBoundingBox""# } else { "" })
    }
    // The rectangle of the user space `m` maps to the picture that is within `reach` pixels of what is shown.
    fn within(&self, m: &Affine, reach: f64) -> Option<[f64; 4]> {
        let [left, top, right, bottom] = self.limit;
        Some(crate::paint::transformed_bounds(&geometry::invert(m)?, [left - reach, top - reach, right - left + 2.0 * reach, bottom - top + 2.0 * reach]))
    }
    // Where what an element of style `s` that is `at` holds is: its filters bring in what is further out.
    fn filtered(&self, s: &ComputedValues, at: At) -> At {
        use style::values::generics::effects::GenericFilter as Filter;
        let filters = &s.get_effects().filter.0;
        if filters.is_empty() {
            return at;
        }
        let reach_of = |url| geometry::with_resource(self.arena, self.svg, url, FILTER, |arena, _, _, n| filter_reach(arena, n).0);
        let elements = filters.iter().filter_map(|filter| if let Filter::Url(url) = filter { reach_of(url) } else { None });
        // (…how far in the picture a length is at most, whichever way it goes)
        let [a, b, c, d, ..] = at.m;
        let (squares, area) = (a * a + b * b + c * c + d * d, a * d - b * c);
        let scale = ((squares + (squares * squares - 4.0 * area * area).max(0.0).sqrt()) / 2.0).sqrt();
        let own = crate::canvas_filter::reach(filters) + elements.sum::<f64>();
        let reach = if own > 0.0 { at.reach + own * scale } else { at.reach };
        At { reach: if reach < MOST_REACH { reach } else { MOST_REACH }, ..at }
    }
    // The `<filter>` `id`, its primitives as written, but for the colours the cascade gives them — and, where `space` has the
    // bounding box, for the lengths that are of it. Its region goes no further than `reach` past what is shown, all it can bring in,
    // but where what it draws goes by how large that is.
    fn filter(&mut self, id: NodeId, space: Space, m: &Affine, reach: f64) -> Option<String> {
        let (arena, n) = (self.arena, self.arena.get(id)?);
        let turned = turned(m);
        // (…no further than any picture goes, which the renderer's whole numbers hold)
        const FAR: f64 = 1e6;
        let (r, boxed) = region(arena, n, geometry::style(arena, id).as_deref(), "filterUnits", &space);
        let r = crate::intersection::intersect(r, [-FAR, -FAR, 2.0 * FAR, 2.0 * FAR]).unwrap_or(r);
        let near = if boxed || self.in_resource || reach.is_infinite() || filter_reach(arena, n).1 { None } else { self.within(m, reach).and_then(|near| crate::intersection::intersect(r, near)) };
        let near = near.filter(|near| *near != r && near[2] > 0.0 && near[3] > 0.0);
        // (…one so cut the picture's from there)
        let bbox = near.map(|[x, y, w, h]| [x, y, x + w, y + h]).or(space.bbox);
        self.resource(id, Space { m: if by_region(arena, n) { *m } else { turned }, bbox, ..space }, |w, name| {
            let [x, y, width, height] = near.unwrap_or(r);
            let units = if boxed { "objectBoundingBox" } else { "userSpaceOnUse" };
            let _ = write!(w.out, r#"<filter id="{name}" filterUnits="{units}" x="{x}" y="{y}" width="{width}" height="{height}""#);
            let own_units = n.plain_attr("primitiveUnits") == Some("objectBoundingBox");
            let of_box = space.bbox.filter(|_| own_units);
            if let Some(units) = n.plain_attr("primitiveUnits").filter(|_| of_box.is_none()) {
                let _ = write!(w.out, r#" primitiveUnits="{}""#, escaped(units));
            }
            w.out.push('>');
            w.primitives(n, &Filtering { turned, scale: stretch(m), of_box, basis: if own_units { [1.0; 2] } else { space.vp }, region: [x, y, width, height], boxed, vp: space.vp });
            w.out.push_str("</filter>");
            Some(())
        })
    }
    // The primitives of a `<filter>`, or the children of one.
    fn primitives(&mut self, n: &NodeData, of: &Filtering) {
        let Filtering { turned, of_box, basis, .. } = *of;
        let of_filter = &*n.local_name == "filter";
        const RESOLVED: [&str; 7] = ["id", "class", "style", "flood-color", "flood-opacity", "lighting-color", "color-interpolation-filters"];
        let arena = self.arena;
        let child = |&c: &NodeId| Some((c, arena.get(c).filter(|n| geometry::is_svg(n) && n.local_name.starts_with("fe") && n.local_name.bytes().all(|b| b.is_ascii_alphanumeric()))?));
        let chain: Vec<_> = if of_filter { shown_primitives(arena, n) } else { n.children.iter().filter_map(child).collect() };
        let tainted = if of_filter { tainted(arena, &chain) } else { Vec::new() };
        for (at, &(id, n)) in chain.iter().enumerate() {
            let s = geometry::style(arena, id);
            // (…a displacement by what may tell what is on the page passes its input through: §15.2)
            let withheld = &*n.local_name == "feDisplacementMap" && of_filter && input(&chain, at, n.plain_attr("in2")).is_none_or(|map| tainted[map]);
            let tag = if withheld { "feOffset" } else { &*n.local_name };
            let size = of_box.map_or([1.0; 2], |[x0, y0, x1, y1]| [x1 - x0, y1 - y0]);
            let offset = |or: f64| {
                let by = |name: &str, k: usize| n.plain_attr(name).and_then(number).unwrap_or(or) * size[k];
                geometry::apply(&turned, by("dx", 0), by("dy", 1))
            };
            // An attribute's value as the document has it, where it has one there.
            let lengths = Lengths::new(arena, s.as_deref());
            let value = |key: &str| n.plain_attr(key).and_then(|v| primitive_value(tag, key, v, of_box, basis, &lengths));
            let written = |keys: &[&str]| keys.iter().filter_map(|&key| Some(format!(r#" {key}="{}""#, value(key)?))).collect::<String>();
            let (flood, space) = s.as_ref().map_or_else(Default::default, |s| {
                use style::computed_values::color_interpolation_filters::T as ColorInterpolation;
                let svg = s.get_svg();
                let (flood, alpha) = color(s, &svg.flood_color);
                // (…`auto` for the platform's: linear)
                let srgb = self.srgb || s.get_inherited_svg().clone_color_interpolation_filters() == ColorInterpolation::Srgb;
                (format!(r#"flood-color="{flood}" flood-opacity="{}""#, alpha * f64::from(svg.flood_opacity)), if srgb { "sRGB" } else { "linearRGB" })
            });
            if tag == "feDropShadow" {
                let name = self.id();
                let deviation = value("stdDeviation").unwrap_or_else(|| "2".to_owned());
                self.out.push_str(&cast(&name, &written(&["in"]), offset(2.0), &deviation, &flood, space, &written(&["x", "y", "width", "height", "result"])));
                continue;
            }
            if of_filter && self.composed(tag, n, &chain[..at], &written, of, space) {
                continue;
            }
            let bounded = tag == "feOffset" && of_filter && SUBREGION.iter().any(|name| n.plain_attr(name).is_some());
            let _ = write!(self.out, "<{tag}");
            let moved = (turned != IDENTITY || of_box.is_some()) && tag == "feOffset";
            if moved {
                let [dx, dy] = offset(0.0);
                let _ = write!(self.out, r#" dx="{dx}" dy="{dy}""#);
            }
            let colors = if tag == "feColorMatrix" { color_matrix_values(n) } else { None };
            if let Some(values) = &colors {
                let _ = write!(self.out, r#" values="{values}""#);
            }
            for (key, value) in &n.attributes {
                let plain = key.starts_with(|c: char| c.is_ascii_alphabetic()) && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') && !matches!(key.as_str(), "xmlns" | "href");
                if !plain || RESOLVED.contains(&key.as_str()) || (moved && matches!(key.as_str(), "dx" | "dy")) || (bounded && (SUBREGION.contains(&key.as_str()) || key == "result")) || (colors.is_some() && matches!(key.as_str(), "type" | "values")) {
                    continue;
                }
                if let Some(value) = primitive_value(tag, key, value, of_box, basis, &lengths) {
                    let _ = write!(self.out, r#" {key}="{value}""#);
                }
            }
            // (…rounded where it has no such term of its own: `HALF_STEP`)
            let term = if tag.starts_with("feFunc") { match n.plain_attr("type") { Some("linear") => Some("intercept"), Some("gamma") => Some("offset"), _ => None } } else { None };
            if let Some(term) = term.filter(|term| n.plain_attr(term).is_none()) {
                let _ = write!(self.out, r#" {term}="{HALF_STEP}""#);
            }
            if let Some(s) = &s {
                let _ = write!(self.out, r#" {flood} lighting-color="{}" color-interpolation-filters="{space}""#, color(s, &s.get_svg().lighting_color).0);
            }
            if tag == "feImage" {
                let side = |key: &str, k: usize| value(key).and_then(|v| v.parse::<f64>().ok()).filter(|v| *v > 0.0).unwrap_or(of.region[k + 2]);
                self.fe_image(id, n, s.as_ref(), [side("width", 0), side("height", 1)], of.vp);
            }
            self.out.push('>');
            on_deep_stack(|| self.primitives(n, of));
            let _ = write!(self.out, "</{tag}>");
            if bounded {
                self.bound(&written, space);
            }
        }
    }
    // The result of the `<feOffset>` just written in the subregion `own` names, which the renderer clips none to.
    fn bound(&mut self, own: &dyn Fn(&[&str]) -> String, space: &str) {
        let _ = write!(self.out, r#"<feMerge{}{} color-interpolation-filters="{space}"><feMergeNode/></feMerge>"#, own(&SUBREGION), own(&["result"]));
    }
    // The primitive `n`, a `tag`, written as several where the renderer has it something else, and whether it is: `own` writes those of
    // its attributes it is given the names of, `before` are the primitives before it, and `space` its colour space.
    fn composed(&mut self, tag: &str, n: &NodeData, before: &[(NodeId, &NodeData)], own: &dyn Fn(&[&str]) -> String, of: &Filtering, space: &str) -> bool {
        match tag {
            "feMorphology" => self.morphology(n, own, of, space),
            "feConvolveMatrix" => self.convolution(n, own, space),
            "feDisplacementMap" => self.turned_displacement(n, before, own, of, space),
            _ => false,
        }
    }
    // The renderer's window of a morphology is a pixel short of the last column and row of it: two of its, one after the other, are as
    // wide as one of a whole number of pixels each way, a pixel off. What is outside of the filter's region it leaves out, where that
    // is transparent: nothing of what is eroded is as near its edges.
    fn morphology(&mut self, n: &NodeData, own: &dyn Fn(&[&str]) -> String, of: &Filtering, space: &str) -> bool {
        let size = of.of_box.map_or([1.0; 2], |[x0, y0, x1, y1]| [x1 - x0, y1 - y0]);
        let radii = geometry::numbers(n.plain_attr("radius").unwrap_or("0"));
        let Some((&rx, &ry)) = radii.first().zip(radii.last()) else { return false };
        let radii = [rx * size[0], ry * size[1]].map(|r| r.max(0.0));
        // (…each way of the picture: the other's, of what is turned on its side)
        let on_side = of.turned[0].abs() < of.turned[1].abs();
        let along: [f64; 2] = std::array::from_fn(|k| (radii[if on_side { 1 - k } else { k }] * of.scale[k]).round());
        if of.boxed || along == [0.0; 2] || along.iter().any(|&r| r > MOST_REACH) {
            return false;
        }
        let operators = ["erode", "dilate"];
        let erodes = n.plain_attr("operator") != Some("dilate");
        let own_operator = usize::from(!erodes);
        // (…and one of no radius one way, which it has none of, the other way round after a pixel wider: what that is of the one is
        // back as it was, but for what is a pixel wide)
        let passes = if along.contains(&0.0) {
            [(own_operator, along.map(|r| r + 1.0)), (1 - own_operator, [1.0; 2])]
        } else {
            [1.0, 2.0].map(|more: f64| (own_operator, along.map(|r| ((r + more) / 2.0).floor())))
        };
        let [first, second] = passes.map(|(operator, reach)| {
            let radius: [f64; 2] = std::array::from_fn(|k| (reach[k] - 0.5) / of.scale[k]);
            let operator = operators[operator];
            format!(r#"<feMorphology operator="{operator}" radius="{} {}" color-interpolation-filters="{space}""#, radius[0], radius[1])
        });
        let [dx, dy] = of.scale.map(|scale| -1.001 / scale);
        let _ = write!(self.out, r#"<feOffset dx="{dx}" dy="{dy}" color-interpolation-filters="{space}"{}/>{first}/>{second}{}"#, own(&["in"]), own(&SUBREGION));
        let result = own(&["result"]);
        if erodes {
            let [x, y, w, h] = of.region;
            // (…a hair less, the renderer taking whole pixels of it)
            let [rx, ry]: [f64; 2] = std::array::from_fn(|k| {
                let k = if on_side { 1 - k } else { k };
                (along[k] + 1e-3) / of.scale[k]
            });
            let (width, height) = (w - 2.0 * rx, h - 2.0 * ry);
            let _ = if width > 0.0 && height > 0.0 {
                write!(self.out, r#"/><feMerge x="{}" y="{}" width="{width}" height="{height}"{result} color-interpolation-filters="{space}"><feMergeNode/></feMerge>"#, x + rx, y + ry)
            } else {
                write!(self.out, r#"/><feFlood flood-opacity="0"{result}/>"#)
            };
        } else {
            let _ = write!(self.out, "{result}/>");
        }
        true
    }
    // A convolution of a `divisor` of 0, for which it has its default, and of a `bias`, which is added to each premultiplied component
    // (Chrome and Firefox; the renderer adds as much of it as the pixel is opaque, and Filter Effects 1 §9.9 too).
    fn convolution(&mut self, n: &NodeData, own: &dyn Fn(&[&str]) -> String, space: &str) -> bool {
        let number_of = |name: &str| n.plain_attr(name).and_then(number);
        let bias = number_of("bias").filter(|&bias| bias != 0.0 && n.plain_attr("preserveAlpha") != Some("true"));
        if bias.is_none() && number_of("divisor") != Some(0.0) {
            return false;
        }
        let divisor = if number_of("divisor") == Some(0.0) { "" } else { "divisor" };
        let keys = ["in", "order", "kernelMatrix", divisor, "targetX", "targetY", "edgeMode", "preserveAlpha"];
        let (kept, sub) = (own(&keys), own(&SUBREGION));
        let result = own(&["result"]);
        let _ = match bias {
            None => write!(self.out, r#"<feConvolveMatrix{kept}{sub}{} color-interpolation-filters="{space}"{result}/>"#, own(&["bias"])),
            Some(bias) => {
                let (name, bias) = (self.id(), bias + HALF_STEP);
                write!(
                    self.out,
                    r#"<feConvolveMatrix{kept}{sub} color-interpolation-filters="{space}" result="{name}"/><feComposite in="{name}" in2="{name}" operator="arithmetic" k2="1" k4="{bias}"{sub} color-interpolation-filters="{space}"{result}/>"#
                )
            }
        };
        true
    }
    // A displacement of a negative `scale` is one of its opposite by the map's inverse: over black, a transparent pixel of it holding
    // none of a colour.
    fn turned_displacement(&mut self, n: &NodeData, before: &[(NodeId, &NodeData)], own: &dyn Fn(&[&str]) -> String, of: &Filtering, space: &str) -> bool {
        let Some(scale) = n.plain_attr("scale").and_then(number).filter(|scale| *scale < 0.0) else { return false };
        let selectors = ["xChannelSelector", "yChannelSelector"].map(|name| n.plain_attr(name).filter(|c| ["R", "G", "B"].contains(c)).unwrap_or("A"));
        let name = self.id();
        // (…what neither names being the primitive before)
        let known = |key: &str| {
            let named = n.plain_attr(key).map(str::trim)?;
            let found = matches!(named, "SourceGraphic" | "SourceAlpha") || before.iter().any(|(_, n)| n.plain_attr("result").is_some_and(|result| result.trim() == named));
            found.then(|| escaped(named))
        };
        let [taken, map] = ["in", "in2"].map(|key| known(key).unwrap_or_else(|| format!("{name}-before")));
        let space = format!(r#"color-interpolation-filters="{space}""#);
        let _ = write!(self.out, r#"<feOffset dx="0" dy="0" {space} result="{name}-before"/>"#);
        if selectors.contains(&"A") {
            let _ = write!(self.out, r#"<feOffset in="{map}" dx="0" dy="0" {space}/>"#);
        } else {
            let _ = write!(self.out, r##"<feFlood flood-color="#000" {space} result="{name}-black"/><feMerge {space}><feMergeNode in="{name}-black"/><feMergeNode in="{map}"/></feMerge>"##);
        }
        let mut inverse = selectors.map(|c| format!(r#"<feFunc{c} type="table" tableValues="{} {HALF_STEP}"/>"#, 1.0 + HALF_STEP)).to_vec();
        inverse.dedup();
        let (sub, scale) = (own(&["x", "y", "width", "height", "result"]), written_scale(-scale, of.of_box));
        let _ = write!(
            self.out,
            r#"<feComponentTransfer {space} result="{name}">{}</feComponentTransfer><feDisplacementMap in="{taken}" in2="{name}" scale="{scale}" xChannelSelector="{}" yChannelSelector="{}" {space}{sub}/>"#,
            inverse.concat(),
            selectors[0],
            selectors[1]
        );
        true
    }
    // What a `<feImage>` of a subregion `size` is of: the element of its document its `href` names, drawn as a `<use>` of it is
    // (Filter Effects 1 §9.13; Chrome — Firefox has no element's), else an image.
    fn fe_image(&mut self, id: NodeId, n: &NodeData, s: Option<&Arc<ComputedValues>>, size: [f64; 2], vp: [f64; 2]) {
        use style::computed_values::image_rendering::T as Rendering;
        let arena = self.arena;
        let Some(href) = n.svg_href() else { return };
        if geometry::own_fragment(arena, id, href).is_some() {
            let shown = geometry::referenced(arena, id, href).filter(|&target| !crate::content_visibility::skipped_apart(arena, target, id) && !crate::rendered::skips(arena, target));
            let name = shown.and_then(|target| {
                let at = At { m: self.page, vp, reach: MOST_REACH };
                self.resource(id, Space::of(vp), |w, name| {
                    let _ = write!(w.out, r#"<g id="{name}">"#);
                    geometry::expand_use(arena, id, s, target, || w.element(target, at, [None; 2]))?;
                    w.out.push_str("</g>");
                    Some(())
                })
            });
            if let Some(name) = name {
                let _ = write!(self.out, r##" href="#{name}""##);
            }
            return;
        }
        let image = self.shown(id, size, &self.page.clone(), n.plain_attr("preserveAspectRatio").map(str::to_owned));
        let rendering = if s.is_none_or(|s| matches!(s.get_inherited_box().image_rendering, Rendering::Auto)) { "" } else { r#" image-rendering="optimizeSpeed""# };
        let _ = write!(self.out, r#"{rendering} href="image:{image}""#);
    }
    // The place among the images the document draws of what the element `el` shows, in a rectangle of `size` that `m` maps to the
    // picture, fitted as `fit` says.
    fn shown(&mut self, el: NodeId, size: [f64; 2], m: &Affine, fit: Option<String>) -> usize {
        let of = self.arena.sprites.held.as_ref().map_or(Source::Element(el), |held| Source::Held(held.get(&el).cloned()));
        let shown = Shown { of, size, scale: crate::canvas::axes_scale(m), fit };
        let mut images = self.shared.images.borrow_mut();
        images.iter().position(|image| *image == shown).unwrap_or_else(|| {
            images.push(shown);
            images.len() - 1
        })
    }
}

// Half a step of a colour's, which the renderer drops the rest of a step of: added to what it computes, it rounds.
const HALF_STEP: f64 = 0.5 / 255.0;
// The `values` of a `<feColorMatrix>` that has the renderer round: rows of what a colour takes of red, green, blue and one, and
// alpha's of what it takes of all five.
fn color_matrix(colors: [[f64; 4]; 3], alpha: [f64; 5]) -> String {
    let rows = colors.into_iter().map(|[r, g, b, by]| [r, g, b, 0.0, by]).chain([alpha]);
    matrix_values(rows.flatten())
}
fn matrix_values(values: impl Iterator<Item = f64>) -> String {
    values.enumerate().map(|(k, v)| if k % 5 == 4 { v + HALF_STEP } else { v }.to_string()).collect::<Vec<_>>().join(" ")
}
// …of the `<feColorMatrix>` `n`, whatever its `type` (Filter Effects 1 §9.6): None for one that changes nothing.
fn color_matrix_values(n: &NodeData) -> Option<String> {
    use style::values::computed::effects::Filter;
    let list = geometry::numbers(n.plain_attr("values").unwrap_or(""));
    let function = |f: Filter| match function_step(&f, &IDENTITY, &AbsoluteColor::BLACK) {
        Some(Step::Colors { matrix, alpha }) => Some(color_matrix(matrix, [0.0, 0.0, 0.0, alpha, 0.0])),
        _ => None,
    };
    match n.plain_attr("type") {
        Some("saturate") => function(Filter::Saturate((list.first().copied().unwrap_or(1.0).max(0.0) as f32).into())),
        Some("hueRotate") => function(Filter::HueRotate(style::values::computed::Angle::from_degrees(list.first().copied().unwrap_or(0.0) as f32))),
        Some("luminanceToAlpha") => Some(color_matrix([[0.0; 4]; 3], [0.2125, 0.7154, 0.0721, 0.0, 0.0])),
        _ => (list.len() == 20).then(|| matrix_values(list.into_iter())),
    }
}

// Whether a `<filter>` is written for its region, and how many pixels a unit is there (`Writer::morphology`, `Writer::fe_image`).
fn by_region(arena: &RealmArena, n: &NodeData) -> bool {
    n.children.iter().any(|&c| arena.get(c).is_some_and(|n| matches!(&*n.local_name, "feMorphology" | "feImage")))
}
// What a `<filter>`'s primitives are resolved by: what an offset is `turned` by, the box its lengths are of where that is a box,
// else what a percentage is of (`basis`); how many pixels a unit each way is; its region `[x, y, w, h]`, which is of its box where
// that is `boxed`, and the viewport its `<feImage>`s' elements are drawn in.
struct Filtering {
    turned: Affine,
    scale: [f64; 2],
    of_box: Option<[f64; 4]>,
    basis: [f64; 2],
    region: [f64; 4],
    boxed: bool,
    vp: [f64; 2],
}

// The most pixels past the picture a filter brings in what it draws from.
const MOST_REACH: f64 = 1024.0;
// How far, in its user space, the `<filter>` `n` can move or spread what it draws, infinite for one that may take it from anywhere
// — it repeats a part of it, or is of lengths of a box — and whether what it draws goes by how large its region is.
fn filter_reach(arena: &RealmArena, n: &NodeData) -> (f64, bool) {
    if n.plain_attr("primitiveUnits") == Some("objectBoundingBox") {
        return (f64::INFINITY, true);
    }
    let (mut reach, mut by_region) = (0.0, false);
    let primitives: Vec<&NodeData> = n.children.iter().filter_map(|&c| arena.get(c)).filter(|n| is_primitive(n)).collect();
    // (…one of the whole region has nothing to repeat)
    let part = |n: &NodeData| SUBREGION.iter().any(|name| n.plain_attr(name).is_some());
    let repeats = primitives.iter().any(|n| part(n));
    for n in primitives {
        let most = |name: &str| n.plain_attr(name).map(geometry::numbers).unwrap_or_default().into_iter().fold(0.0, |most: f64, v| most.max(v.abs()));
        reach += match &*n.local_name {
            "feImage" => {
                by_region = true;
                0.0
            }
            "feTile" if repeats => {
                by_region = true;
                f64::INFINITY
            }
            "feOffset" => most("dx").max(most("dy")),
            "feGaussianBlur" => crate::canvas::filter_reach(most("stdDeviation")),
            "feDropShadow" => {
                let or = |name: &str| if n.plain_attr(name).is_some() { most(name) } else { 2.0 };
                or("dx").max(or("dy")) + crate::canvas::filter_reach(or("stdDeviation"))
            }
            "feMorphology" => most("radius"),
            "feDisplacementMap" => most("scale"),
            "feConvolveMatrix" => if n.plain_attr("order").is_some() { most("order") } else { 3.0 },
            _ => 0.0,
        };
    }
    (reach, by_region)
}

// Whether `n` is a filter primitive (Filter Effects 1 §9).
pub(crate) fn is_primitive(n: &NodeData) -> bool {
    const PRIMITIVES: [&str; 17] = [
        "feBlend", "feColorMatrix", "feComponentTransfer", "feComposite", "feConvolveMatrix", "feDiffuseLighting", "feDisplacementMap", "feDropShadow",
        "feFlood", "feGaussianBlur", "feImage", "feMerge", "feMorphology", "feOffset", "feSpecularLighting", "feTile", "feTurbulence",
    ];
    geometry::is_svg(n) && PRIMITIVES.contains(&&*n.local_name)
}
// The primitives of the `<filter>` `n` its result is made of.
// (…one of `display: none` none of them — but a `<feMergeNode>` one still: Chrome, and Firefox but for what takes its
// result after it)
fn shown_primitives<'a>(arena: &'a RealmArena, n: &'a NodeData) -> Vec<(NodeId, &'a NodeData)> {
    let displayed = |id: NodeId| !geometry::style(arena, id).is_some_and(|s| s.get_box().clone_display().is_none());
    in_result(arena, n.children.iter().filter_map(|&c| Some((c, arena.get(c)?))).filter(|&(c, n)| is_primitive(n) && displayed(c)).collect())
}
// Those of the `primitives` of a filter the last one's result is made of, itself with them: an image in another is in nothing
// drawn. (…an `in` that names no result before it is of the one before, as an absent one is)
fn in_result<'a>(arena: &'a RealmArena, primitives: Vec<(NodeId, &'a NodeData)>) -> Vec<(NodeId, &'a NodeData)> {
    let mut reached = vec![false; primitives.len()];
    if let Some(last) = reached.last_mut() {
        *last = true;
    }
    for at in (0..primitives.len()).rev() {
        let n = primitives[at].1;
        if !reached[at] || matches!(&*n.local_name, "feFlood" | "feImage" | "feTurbulence") {
            continue;
        }
        for from in inputs(arena, n).into_iter().filter_map(|named| input(&primitives, at, named)) {
            reached[from] = true;
        }
    }
    primitives.into_iter().zip(reached).filter_map(|(primitive, reached)| reached.then_some(primitive)).collect()
}
// What a filter primitive that takes any names its inputs.
fn inputs<'a>(arena: &'a RealmArena, n: &'a NodeData) -> Vec<Option<&'a str>> {
    match &*n.local_name {
        "feMerge" => n.children.iter().filter_map(|&c| arena.get(c)).map(|node| node.plain_attr("in")).collect(),
        "feBlend" | "feComposite" | "feDisplacementMap" => vec![n.plain_attr("in"), n.plain_attr("in2")],
        _ => vec![n.plain_attr("in")],
    }
}
// Which of the `primitives` the one at `at` takes for an input of the name `named`: None for the source graphic.
fn input(primitives: &[(NodeId, &NodeData)], at: usize, named: Option<&str>) -> Option<usize> {
    if matches!(named.map(str::trim), Some("SourceGraphic" | "SourceAlpha")) {
        return None;
    }
    let result = named.and_then(|name| primitives[..at].iter().rposition(|(_, n)| n.plain_attr("result").is_some_and(|result| result.trim() == name.trim())));
    result.or(at.checked_sub(1))
}
// Whether the colour the filter primitive `id` is of is `currentcolor`, or made of it: a visited link's, for all a page is told.
fn of_current_color(arena: &RealmArena, id: NodeId, n: &NodeData) -> bool {
    let color: fn(&ComputedValues) -> &style::values::computed::Color = match &*n.local_name {
        "feFlood" | "feDropShadow" => |s| &s.get_svg().flood_color,
        "feDiffuseLighting" | "feSpecularLighting" => |s| &s.get_svg().lighting_color,
        _ => return false,
    };
    geometry::style(arena, id).is_some_and(|s| !color(&s).is_absolute())
}
// …and whether one is that the result of the `<filter>` `filter` is made of.
pub(crate) fn shows_current_color(arena: &RealmArena, filter: NodeId) -> bool {
    arena.get(filter).is_some_and(|n| shown_primitives(arena, n).into_iter().any(|(id, n)| of_current_color(arena, id, n)))
}
// Whether each of a filter's `primitives` is "tainted" (Filter Effects 1 §15.1): of a colour that is of `currentcolor`, of an element of
// the page, or of an image it may not read — one it may is not, whatever the text says (Chrome 159 and Firefox 162, 2026-12-30) — or
// taking one that is, which the source graphic always is (Firefox; Chrome, only one of such a filter before it).
fn tainted(arena: &RealmArena, primitives: &[(NodeId, &NodeData)]) -> Vec<bool> {
    let mut tainted: Vec<bool> = Vec::with_capacity(primitives.len());
    for (at, &(id, n)) in primitives.iter().enumerate() {
        let takes = || inputs(arena, n).into_iter().any(|named| input(primitives, at, named).is_none_or(|from| tainted[from]));
        let own = match &*n.local_name {
            "feFlood" => of_current_color(arena, id, n),
            "feImage" => n.svg_href().is_some_and(|href| geometry::own_fragment(arena, id, href).is_some()) || arena.fe_image_taints(id),
            "feTurbulence" => false,
            _ => of_current_color(arena, id, n) || takes(),
        };
        tainted.push(own);
    }
    tainted
}

// The value `value` of the attribute `key` of a filter primitive as the document has it — a length resolved, of `of_box` where
// that is a box, a percentage else of `basis`: None for one that is no length of a box.
fn primitive_value(tag: &str, key: &str, value: &str, of_box: Option<[f64; 4]>, basis: [f64; 2], lengths: &Lengths) -> Option<String> {
    // (…the renderer multiplies a displacement by its scale twice: a negative one is written apart, `turned_displacement`)
    if tag == "feDisplacementMap" && key == "scale" {
        return Some(geometry::numbers(value).first().map_or(0.0, |&scale| written_scale(scale, of_box)).to_string());
    }
    // (…rounded: `HALF_STEP`)
    if tag.starts_with("feFunc") && matches!(key, "tableValues" | "intercept" | "offset") {
        return Some(geometry::numbers(value).iter().map(|v| (v + HALF_STEP).to_string()).collect::<Vec<_>>().join(" "));
    }
    let Some([x0, y0, x1, y1]) = of_box else {
        // (…the renderer having neither a font's or the viewport's unit nor the viewport)
        let own = match key {
            "x" | "width" => lengths.px(value, basis[0]),
            "y" | "height" => lengths.px(value, basis[1]),
            _ => None,
        };
        return Some(own.map_or_else(|| escaped(value), |px| px.to_string()));
    };
    let size = [x1 - x0, y1 - y0];
    let length = |k: usize| lengths.px(value, 1.0).map(|v| v * size[k]);
    match key {
        "x" => length(0).map(|x| (x0 + x).to_string()),
        "y" => length(1).map(|y| (y0 + y).to_string()),
        "width" => length(0).map(|w| w.to_string()),
        "height" => length(1).map(|h| h.to_string()),
        "dx" | "dy" | "stdDeviation" | "radius" => {
            let numbers = geometry::numbers(value);
            Some(format!("{} {}", numbers.first()? * size[0], numbers.last()? * size[1]))
        }
        _ => Some(escaped(value)),
    }
}
// The `scale` of a displacement as the renderer is to have it, which multiplies by it twice: of a box, of its width
// (Chrome and Firefox).
fn written_scale(scale: f64, of_box: Option<[f64; 4]>) -> f64 {
    let size = of_box.map_or(1.0, |[left, _, right, _]| right - left);
    (scale * size).max(0.0).sqrt()
}
// The primitives a drop shadow is (Filter Effects 1 §9.12: feDropShadow) — written out, as the renderer
// takes the colour of its own for one of linearRGB, in sRGB too. `input` what it is of, `sub` its subregion and its result, as
// attributes; `id` a name no other's is.
fn cast(id: &str, input: &str, [dx, dy]: [f64; 2], deviation: &str, flood: &str, space: &str, sub: &str) -> String {
    let space = format!(r#"color-interpolation-filters="{space}""#);
    format!(
        r##"<feOffset{input} {space} result="{id}-of"/><feGaussianBlur stdDeviation="{deviation}" {space}/><feOffset dx="{dx}" dy="{dy}" {space} result="{id}-cast"/><feFlood {flood} {space}/><feComposite in2="{id}-cast" operator="in" {space} result="{id}-shadow"/><feMerge{sub} {space}><feMergeNode in="{id}-shadow"/><feMergeNode in="{id}-of"/></feMerge>"##
    )
}

const SUBREGION: [&str; 4] = ["x", "y", "width", "height"];
// The region `[x, y, w, h]` of a mask.
fn mask_region([x, y, w, h]: [f64; 4]) -> String {
    format!(r#" maskUnits="userSpaceOnUse" x="{x}" y="{y}" width="{w}" height="{h}""#)
}
// …of one that is of no region, past anything drawn of an element of the bounding box `[left, top, right, bottom]`: no further, as
// the renderer holds a rectangle's pixels in 32 bits.
fn around([x0, y0, x1, y1]: [f64; 4]) -> [f64; 4] {
    let far = 1000.0 + 10.0 * (x1 - x0).max(y1 - y0);
    [x0 - far, y0 - far, x1 - x0 + 2.0 * far, y1 - y0 + 2.0 * far]
}
// Whether an element is drawn with markers, or holds one that is — or a `<use>`, which may.
fn marked(arena: &RealmArena, id: NodeId) -> bool {
    use style::values::generics::url::UrlOrNone;
    let Some(n) = arena.get(id) else { return false };
    match &*n.local_name {
        "use" => true,
        "path" | "line" | "polyline" | "polygon" => geometry::style(arena, id).is_some_and(|s| {
            let svg = s.get_inherited_svg();
            [&svg.marker_start, &svg.marker_mid, &svg.marker_end].iter().any(|marker| !matches!(marker, UrlOrNone::None))
        }),
        _ => geometry::renders_children(n) && n.children.iter().any(|&c| on_deep_stack(|| marked(arena, c))),
    }
}
// Whether a `<clipPath>` holds several children, one of them clipped itself.
fn overlaps(arena: &RealmArena, clip: &NodeData) -> bool {
    let clipped = |&&c: &&NodeId| geometry::style(arena, c).is_some_and(|s| crate::clip_path::clips(&s));
    clip.children.iter().filter(|&&c| arena.get(c).is_some_and(geometry::is_svg)).count() > 1 && clip.children.iter().any(|c| clipped(&c))
}
// The attribute that filters a group by the `<filter>` `name`.
const FILTERED: &str = r#" filter=""#;
fn filter_attribute(name: &str) -> String {
    format!(r#"{FILTERED}url(#{name})""#)
}
// …that masks it by the `<mask>` `name`.
fn mask_attribute(name: &str) -> String {
    format!(r#" mask="url(#{name})""#)
}
// …that clips it to the `<clipPath>` `name`.
const CLIP: &str = " clip-path=";
fn clip_attribute(name: &str) -> String {
    format!(r#"{CLIP}"url(#{name})""#)
}

const NO_STROKE: &str = r#" stroke="none""#;

// The order an element's fill, stroke and markers are painted in, and how its edges are.
fn hints(s: &ComputedValues) -> String {
    use style::computed_values::shape_rendering::T as Rendering;
    let svg = s.get_inherited_svg();
    let mut out = String::new();
    let order = svg.paint_order.to_css_string();
    if order != "normal" {
        let _ = write!(out, r#" paint-order="{order}""#);
    }
    match svg.shape_rendering {
        Rendering::Auto => {}
        Rendering::Optimizespeed => out.push_str(r#" shape-rendering="optimizeSpeed""#),
        Rendering::Crispedges => out.push_str(r#" shape-rendering="crispEdges""#),
        Rendering::Geometricprecision => out.push_str(r#" shape-rendering="geometricPrecision""#),
    }
    out
}
// A computed colour as the document writes it, and its alpha.
fn color(s: &ComputedValues, color: &style::values::computed::Color) -> (String, f64) {
    let Color { rgb: [r, g, b], a, .. } = Color::of(s.resolve_color(color));
    (format!("rgb({r},{g},{b})"), a)
}
fn opacity(opacity: &style::values::computed::svg::SVGOpacity) -> f64 {
    match opacity {
        style::values::generics::svg::GenericSVGOpacity::Opacity(o) => f64::from(*o),
        _ => 1.0,
    }
}
// Whether what is painted in style `s` has its stroke under its fill.
pub(crate) fn stroke_under(s: &ComputedValues) -> bool {
    let order = s.get_inherited_svg().paint_order.to_css_string();
    order.find("stroke").is_some_and(|stroke| order.find("fill").is_none_or(|fill| stroke < fill))
}
// What a map does to an offset beside the scale the renderer gives it (tiny-skia's `get_scale`): its turn, its mirroring and
// its skew — the identity where it has none.
fn turned(m @ &[a, b, c, d, ..]: &Affine) -> Affine {
    let [x, y] = stretch(m);
    if (b == 0.0 && c == 0.0 && a > 0.0 && d > 0.0) || x == 0.0 || y == 0.0 {
        return IDENTITY;
    }
    [a / x, b / y, c / x, d / y, 0.0, 0.0]
}
// …and that scale.
fn stretch(&[a, b, c, d, ..]: &Affine) -> [f64; 2] {
    [a.hypot(c), b.hypot(d)]
}
// …a transform, nothing for the identity.
fn transform(name: &str, m: &Affine) -> String {
    let [a, b, c, d, e, f] = *m;
    if *m == IDENTITY { String::new() } else { format!(r#" {name}="matrix({a} {b} {c} {d} {e} {f})""#) }
}
// …text in an attribute: a form feed, white space to SVG and no character of XML's, a space; another XML has none of, an
// error to every grammar, one that is it still.
pub(crate) fn escaped(text: &str) -> String {
    let forbidden = |c: char| (c < ' ' && !matches!(c, '\t' | '\n' | '\r')) || matches!(c, '\u{fffe}' | '\u{ffff}');
    text.replace('\u{c}', " ").replace(forbidden, "\u{fffd}").replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;")
}
// The outlines of rings, each point divided by `scale` and under `m`.
fn rings_path(rings: &[Ring], scale: f64, m: &Affine) -> String {
    let mut out = String::new();
    for ring in rings {
        for (i, &(x, y)) in ring.iter().enumerate() {
            let [x, y] = geometry::apply(m, x / scale, y / scale);
            let _ = write!(out, "{}{x} {y}", if i == 0 { 'M' } else { 'L' });
        }
        out.push('Z');
    }
    out
}
// How a text fragment's glyphs are drawn: `draw` its text, set as it is at the size it is drawn at (`scale`), so that their
// curves are as fine as the picture shows them, how wide it is there, and the map from there to the text's user space. None
// for a fragment of white space, or squeezed to nothing.
fn drawn<R>(fragment: &Fragment, scale: f64, draw: impl FnOnce(&str, &crate::text::Set, f64) -> R) -> Option<(R, Affine)> {
    let text = String::from_utf16_lossy(&fragment.chars);
    if text.trim().is_empty() || fragment.face.handle < 0 || fragment.stretch == 0.0 {
        return None;
    }
    let [letter, word] = fragment.spacing.map(|v| v * scale);
    let handle = if fragment.upright { crate::font::register_upright(fragment.face.handle) } else { fragment.face.handle };
    let set = crate::text::Set { handle, size: fragment.size * scale, kerning: true, rtl: fragment.rtl, letter, word };
    // (…as wide as its glyphs are: one upright in a vertical line, whose advance is down it, has a width of its own)
    let across = || crate::font::width_across(fragment.face.handle, &fragment.chars, fragment.size);
    let width = if fragment.upright { across()? } else { fragment.advance / fragment.stretch };
    let draw = std::panic::AssertUnwindSafe(|| draw(&text, &set, width * scale));
    let drawn = crate::font::probing(|| std::panic::catch_unwind(draw)).ok()?;
    let mut map = geometry::then(&fragment.map(), &[fragment.stretch, 0.0, 0.0, 1.0, 0.0, 0.0]);
    if fragment.upright {
        // (…turned back about the middle of its em box, which is on the line's central baseline)
        let middle = crate::paint::text::EM_MIDDLE * fragment.size;
        let central = (fragment.asc - fragment.desc) / 2.0;
        map = geometry::then(&map, &[0.0, -1.0, 1.0, 0.0, fragment.advance / fragment.stretch / 2.0 + middle, width / 2.0 - central]);
    }
    Some((drawn, map))
}
// …the outlines of all of it, as path data: what it clips to.
fn glyphs(fragment: &Fragment, scale: f64) -> Option<String> {
    let (rings, map) = drawn(fragment, scale, crate::text::rings)?;
    Some(rings_path(&rings, scale, &map))
}

#[cfg(test)]
mod tests {
    use super::*;

    // The regions, `[left, top, right, bottom]`, of the filter functions of a 100 × 100 picture of `content`, `f1` of the
    // primitives `first` and `f2` a colour's, each as large as what is shown and more.
    fn regions(first: &str, content: &str) -> Vec<[i32; 4]> {
        let whole = |id: &str, primitives: &str| function_tag(id, [-500.0, -500.0, 1100.0, 1100.0]) + ">" + primitives + "</filter>";
        let filters = whole("f1", first) + &whole("f2", COLORS);
        let text = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>{filters}</defs>{content}</svg>"#);
        let tree = tree(&text, &[], &[]).unwrap();
        let mut filters: Vec<_> = tree.filters().iter().map(|filter| (filter.id().to_owned(), filter.rect())).collect();
        filters.sort_by(|a, b| a.0.cmp(&b.0));
        filters.iter().map(|(_, r)| [r.left(), r.top(), r.right(), r.bottom()].map(|side| side.round() as i32)).collect()
    }
    const COLORS: &str = r#"<feColorMatrix type="saturate" values="0"/>"#;
    const LINE: &str = r#"<path d="M20 50H80" stroke="red" stroke-width="40"/>"#;

    // (…a tenth and two pixels round the 60 × 40 the line's stroke is)
    #[test]
    fn a_colour_function_is_of_what_its_element_paints() {
        let line = [12, 24, 88, 76];
        let filtered = format!(r#"<g filter="url(#f1)">{LINE}</g>"#);
        assert_eq!(regions(COLORS, &filtered), [line]);
        assert_eq!(regions(COLORS, &format!(r#"<g transform="translate(9 9) scale(2)">{filtered}</g>"#)), [[13, 25, 87, 75]]);
        for (resource, by) in [("mask", "mask"), (r#"pattern width="100" height="100" patternUnits="userSpaceOnUse""#, "fill")] {
            let tag = resource.split(' ').next().unwrap();
            assert_eq!(regions(COLORS, &format!(r#"<{resource} id="m">{filtered}</{tag}><rect width="90" height="90" {by}="url(#m)"/>"#)), [line], "{tag}");
        }
        // (…nothing in it, or nothing where it is shown: next to nothing)
        for empty in ["", r#"<rect x="900" width="9" height="9"/>"#] {
            assert_eq!(regions(COLORS, &format!(r#"<g filter="url(#f1)">{empty}</g>{LINE}"#)), [[-500, -500, -499, -499]]);
        }
    }

    #[test]
    fn a_blur_and_a_shadow_are_of_that_and_what_they_spread_it_over() {
        let inside = format!(r#"<g filter="url(#f2)"><g filter="url(#f1)">{LINE}</g></g>"#);
        assert_eq!(regions(r#"<feGaussianBlur stdDeviation="5"/>"#, &inside)[0], [-6, 6, 106, 94]);
        assert_eq!(regions(&cast("s", "", [100.0, 0.0], "0", r#"flood-color="red""#, "sRGB", ""), &inside), [[2, 24, 198, 76]; 2]);
    }
}

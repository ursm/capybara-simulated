// The images CSS names, as the painter draws them: what each URL obtained (subresource_obtain.rs `fetchCssImages`), kept
// as it came and decoded the first time a screenshot shows it — a `data:` URL's, which nothing fetches, likewise — and
// what a layer of a background or a border's image is painted with (`Brush`), laid over the plane (`Tile`).

use std::collections::HashMap;
use std::sync::Arc;

use style::properties::ComputedValues;
use style::values::computed::Image as CssImage;

use crate::canvas::{Blending, Blurred, Gradient, Image, Paint, Past, Rgb, Stop};
use crate::dom::{NaturalSize, RealmArena};
use crate::image_decode::{Bitmap, Decoded};
use crate::image_requests::{Mode, ANONYMOUS, NO_CORS};
use crate::svg_image::Vector;

// Each URL's, those asked for with CORS — a mask's, a float's shape — apart from the others: another origin may let the one be
// seen and not the other.
#[derive(Default)]
pub(crate) struct Pictures([HashMap<String, Picture>; 2]);
struct Picture {
    bytes: Vec<u8>,
    // …the CORS mode they came under, and whether they taint a canvas: what an image element asking under it shows too. None
    // for those that are CSS's alone.
    shared: Option<(Mode, bool)>,
    // …decoded: None before a screenshot showed it, and for bytes that are no image a none inside.
    decoded: Option<Option<Arc<Bitmap>>>,
    // …and made smaller, `[w, h]` pixels: the last asked for.
    shrunk: Option<([u32; 2], Arc<Bitmap>)>,
}
impl Pictures {
    // `url` obtained `bytes`, which `shared` says an image element may show.
    pub(crate) fn obtained(&mut self, mode: Mode, url: String, bytes: Vec<u8>, shared: Option<(Mode, bool)>) {
        self.under(mode).insert(url, Picture { bytes, shared, decoded: None, shrunk: None });
    }
    // …or it is `bitmap`, which an image element of the document has.
    pub(crate) fn had(&mut self, mode: Mode, url: String, bitmap: Bitmap) {
        let bitmap = bitmap.in_srgb().viewed(&url);
        self.under(mode).insert(url, Picture { bytes: Vec::new(), shared: None, decoded: Some(Some(Arc::new(bitmap))), shrunk: None });
    }
    // The image `url` obtained under the CORS mode `mode`, decoded for an image element, and whether it is tainted.
    pub(crate) fn shared(&self, url: &str, mode: Mode) -> Option<(Bitmap, bool)> {
        let picture = self.0[usize::from(mode != NO_CORS)].get(url)?;
        let (_, tainted) = picture.shared.filter(|&(under, _)| under == mode)?;
        match crate::image_decode::decode(&picture.bytes, None) {
            Decoded::Bitmap(bitmap) => Some((bitmap, tainted)),
            Decoded::Broken => None,
        }
    }
    // The document of the image `url` obtained under `mode`, where that is an SVG one.
    pub(crate) fn source(&mut self, mode: Mode, url: &str) -> Option<String> {
        Some(self.decoded(mode, url)?.vector.as_ref()?.source.clone())
    }
    // Whether it obtained anything.
    pub(crate) fn has(&self, mode: Mode, url: &str) -> bool {
        self.0[usize::from(mode != NO_CORS)].contains_key(url)
    }
    fn under(&mut self, mode: Mode) -> &mut HashMap<String, Picture> {
        &mut self.0[usize::from(mode != NO_CORS)]
    }
    fn held(&mut self, mode: Mode, url: &str) -> Option<&mut Picture> {
        if !self.has(mode, url) {
            let (_, bytes) = url.starts_with("data:").then(|| crate::data_url::process(url)).flatten()?;
            self.obtained(mode, url.to_owned(), bytes, None);
        }
        self.under(mode).get_mut(url)
    }
    fn decoded(&mut self, mode: Mode, url: &str) -> Option<Arc<Bitmap>> {
        let picture = self.held(mode, url)?;
        let bytes = &picture.bytes;
        picture
            .decoded
            .get_or_insert_with(|| match crate::image_decode::decode(bytes, None) {
                Decoded::Bitmap(bitmap) => Some(Arc::new(bitmap.in_srgb().viewed(url))),
                Decoded::Broken => None,
            })
            .clone()
    }
    // …as it is drawn (`Drawn::of`).
    fn at(&mut self, mode: Mode, url: &str, size: [f64; 2], scale: [f64; 2], crisp: bool) -> Option<Drawn> {
        let whole = self.decoded(mode, url)?;
        let picture = self.under(mode).get_mut(url)?;
        Drawn::of(&whole, size, scale, crisp, &mut picture.shrunk)
    }
}

// An image as it is drawn at a size: its pixels, or an SVG image's document, drawn as they are asked for — in so many pixels a px.
pub(super) enum Drawn {
    Pixels(Arc<Bitmap>),
    Document(Arc<Vector>, [f64; 2]),
}
impl Drawn {
    // `whole` at `size` CSS px, `scale` pixels of the canvas each: a raster one made as much smaller — but where its pixels are to
    // show (`crisp`) — which `shrunk` keeps, and one drawn larger than it is as it is. None for one of nothing.
    fn of(whole: &Arc<Bitmap>, size: [f64; 2], scale: [f64; 2], crisp: bool, shrunk: &mut Option<([u32; 2], Arc<Bitmap>)>) -> Option<Drawn> {
        if let Some(vector) = &whole.vector {
            return Some(Drawn::Document(vector.clone(), scale));
        }
        if whole.rgba.is_empty() {
            return None;
        }
        let pixels @ [w, h]: [u32; 2] = std::array::from_fn(|k| (size[k] * scale[k]).round().clamp(1.0, f64::from(u32::MAX)) as u32);
        if crisp || (w >= whole.width && h >= whole.height) {
            return Some(Drawn::Pixels(whole.clone()));
        }
        if shrunk.as_ref().is_none_or(|(at, _)| *at != pixels) {
            *shrunk = Some((pixels, Arc::new(whole.shrunk(w, h))));
        }
        shrunk.as_ref().map(|(_, bitmap)| Drawn::Pixels(bitmap.clone()))
    }
}

// What of an image shows: a computed `<image>` narrowed to what draws it.
pub(super) enum Source<'a> {
    Url(&'a str, Mode),
    Gradient(&'a style::values::computed::image::Gradient),
    Color(&'a style::values::computed::Color),
}
// …and the px of the image a CSS px is — an `image-set()`'s candidate's resolution, else 1. None for one that draws nothing:
// `none`, a `paint()`, a `cross-fade()`, which neither engine draws unprefixed. A URL's is what it obtained under the CORS mode
// `mode`.
pub(super) fn source(image: &CssImage, mode: Mode) -> Option<(Source<'_>, f64)> {
    match image {
        CssImage::Url(url) => Some((Source::Url(url.url()?.as_str(), mode), 1.0)),
        CssImage::Gradient(gradient) => Some((Source::Gradient(gradient), 1.0)),
        CssImage::Image(color) => Some((Source::Color(color), 1.0)),
        CssImage::ImageSet(set) => {
            let item = set.items.get(set.selected_index)?;
            let (source, density) = source(&item.image, mode)?;
            Some((source, density * f64::from(item.resolution.dppx())))
        }
        _ => None,
    }
}
// The natural size of `image`: None for one that draws nothing, or has not come.
pub(crate) fn natural_size(arena: &RealmArena, image: &CssImage) -> Option<NaturalSize> {
    let (source, density) = source(image, NO_CORS)?;
    source.natural(arena, density)
}
// Whether a mask of `image` alone masks an SVG element: one that is no image, or has none to show, leaves it as it is.
pub(crate) fn masks_svg(arena: &RealmArena, image: &CssImage) -> bool {
    source(image, ANONYMOUS).is_some_and(|(source, density)| source.natural(arena, density).is_some())
}
// …as a box that shows it is sized by it (content_images.rs): None for a gradient too.
pub(crate) fn content_size(arena: &RealmArena, image: &CssImage) -> Option<NaturalSize> {
    picture_size(arena, image, NO_CORS)
}
// …and whether `image`, a mask's, is one a URL names, which has come.
pub(crate) fn is_mask_picture(arena: &RealmArena, image: &CssImage) -> bool {
    picture_size(arena, image, ANONYMOUS).is_some()
}
fn picture_size(arena: &RealmArena, image: &CssImage, mode: Mode) -> Option<NaturalSize> {
    let (source, density) = source(image, mode)?;
    matches!(source, Source::Url(..)).then(|| source.natural(arena, density)).flatten()
}
impl Source<'_> {
    // Its natural size: none for a gradient or a colour, which have none; None for a URL that obtained no image.
    pub(super) fn natural(&self, arena: &RealmArena, density: f64) -> Option<NaturalSize> {
        match self {
            Source::Url(url, mode) => {
                let n = arena.css_images.borrow_mut().pictures.decoded(*mode, url)?.natural;
                Some(NaturalSize { width: n.width.map(|w| w / density), height: n.height.map(|h| h / density), view_box: n.view_box })
            }
            _ => Some(NaturalSize { width: None, height: None, view_box: None }),
        }
    }
    // The brush it is drawn with at `size`, on a canvas of `scale` pixels a px each way: None for one that paints nothing.
    pub(super) fn brush(&self, arena: &RealmArena, s: &ComputedValues, size: [f64; 2], scale: [f64; 2]) -> Option<Brush> {
        match self {
            Source::Url(url, mode) => {
                let crisp = is_crisp(s);
                Some(Brush::drawn(arena.css_images.borrow_mut().pictures.at(*mode, url, size, scale, crisp)?, size, crisp))
            }
            Source::Gradient(gradient) => Brush::gradient(gradient, s, size),
            Source::Color(color) => Brush::solid(color, s),
        }
    }
}

// The image a float's `shape-outside` names (float_shapes.rs): the one its URL obtained with CORS, or none for one that is drawn of
// what its style says, a gradient.
pub(crate) struct ShapePicture(Option<Arc<Bitmap>>);
impl ShapePicture {
    // None for one that has not come, or is no image.
    pub(crate) fn of(arena: &RealmArena, image: &CssImage) -> Option<ShapePicture> {
        match source(image, ANONYMOUS)?.0 {
            Source::Url(url, mode) => arena.css_images.borrow_mut().pictures.decoded(mode, url).map(|bitmap| ShapePicture(Some(bitmap))),
            _ => Some(ShapePicture(None)),
        }
    }
    pub(crate) fn same(&self, o: &ShapePicture) -> bool {
        match (&self.0, &o.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        }
    }
    // The document of an SVG one, which is drawn before it has pixels.
    pub(crate) fn vector(&self) -> Option<&Arc<Vector>> {
        self.0.as_ref()?.vector.as_ref()
    }
    // Which of its pixels, stretched to `size` — `image`, in an element of style `s`, and `drawn` an SVG one's — are more opaque
    // than `threshold`: None for one that has none.
    pub(crate) fn opaque(&self, image: &CssImage, s: &ComputedValues, drawn: Option<&Arc<Bitmap>>, size: [f64; 2], threshold: f64) -> Option<Opaque> {
        let bitmap = drawn.or(self.0.as_ref());
        let brush = match (source(image, ANONYMOUS)?.0, bitmap) {
            (Source::Url(..), None) => None,
            (Source::Url(..), Some(bitmap)) => (!bitmap.rgba.is_empty()).then(|| Brush::drawn(Drawn::Pixels(bitmap.clone()), size, true)),
            (Source::Gradient(gradient), _) => Brush::gradient(gradient, s, size),
            (Source::Color(color), _) => Brush::solid(color, s),
        }?;
        let paint = brush.paint(bitmap.map(|bitmap| &**bitmap))?;
        let grid = size.map(|n| n.round().clamp(1.0, MOST_SHAPE_PIXELS) as usize);
        let [w, h] = [0, 1].map(|k| size[k] / grid[k] as f64);
        let alpha = |i: usize, j: usize| paint.alpha((i as f64 + 0.5) * w, (j as f64 + 0.5) * h);
        let bits = (0..grid[1]).flat_map(|j| (0..grid[0]).map(move |i| (i, j))).map(|(i, j)| alpha(i, j) > threshold).collect();
        Some(Opaque { grid, bits })
    }
}
// The most pixels across and down a shape is taken of: a larger one's stand for more than a px each.
const MOST_SHAPE_PIXELS: f64 = 2048.0;
// …the pixels, row by row.
pub(crate) struct Opaque {
    pub(crate) grid: [usize; 2],
    pub(crate) bits: Vec<bool>,
}
impl Opaque {
    pub(crate) fn at(&self, i: usize, j: usize) -> bool {
        self.bits[j * self.grid[0] + i]
    }
}

// Whether an image in a box of style `s` is to show its pixels.
fn is_crisp(s: &ComputedValues) -> bool {
    use style::computed_values::image_rendering::T as ImageRendering;
    matches!(s.get_inherited_box().image_rendering, ImageRendering::Pixelated | ImageRendering::CrispEdges)
}

// What a shape is filled with, but a plain colour: an image drawn at a size, or the depth of a blurred box in a colour —
// or how far it is from it (`inset`).
pub(super) enum Brush {
    Solid(crate::canvas_state::Color),
    Gradient { kind: Gradient, stops: Vec<Stop>, repeats: bool },
    Bitmap { drawn: Drawn, pixels: [u32; 2], size: [f64; 2], crisp: bool, past: [Past; 2] },
    Blurred { mask: Blurred, at: [f64; 2], inset: bool, color: crate::canvas_state::Color },
}
// …the rectangle `size` of it from its point `from` on, `scale` of its px a px, laid at `at` and every `step` from there on
// an axis it repeats on.
pub(super) struct Tile {
    pub(super) brush: Brush,
    pub(super) from: [f64; 2],
    pub(super) scale: [f64; 2],
    pub(super) at: [f64; 2],
    pub(super) size: [f64; 2],
    pub(super) step: [Option<f64>; 2],
}

fn rgb(c: &crate::canvas_state::Color) -> Rgb {
    let [r, g, b] = c.rgb.map(f64::from);
    Rgb { r, g, b }
}
impl Brush {
    // The image `bitmap`, in a box of style `s`, at `size` on a canvas of `scale` pixels a px each way: None for one of nothing.
    pub(super) fn image(bitmap: &Arc<Bitmap>, s: &ComputedValues, size: [f64; 2], scale: [f64; 2]) -> Option<Brush> {
        let crisp = is_crisp(s);
        Some(Brush::drawn(Drawn::of(bitmap, size, scale, crisp, &mut None)?, size, crisp))
    }
    // …a gradient's, over a box of `size`, and a plain colour's.
    fn gradient(gradient: &style::values::computed::image::Gradient, s: &ComputedValues, size: [f64; 2]) -> Option<Brush> {
        let (kind, stops, repeats) = super::gradients::gradient(gradient, s, size)?;
        (!stops.is_empty()).then_some(Brush::Gradient { kind, stops, repeats })
    }
    fn solid(color: &style::values::computed::Color, s: &ComputedValues) -> Option<Brush> {
        let c = crate::canvas_state::Color::of(s.resolve_color(color));
        (c.a > 0.0).then_some(Brush::Solid(c))
    }
    fn drawn(drawn: Drawn, size: [f64; 2], crisp: bool) -> Brush {
        let pixels = match &drawn {
            Drawn::Pixels(bitmap) => [bitmap.width, bitmap.height],
            Drawn::Document(vector, scale) => vector.pixels(size, *scale),
        };
        Brush::Bitmap { drawn, pixels, size, crisp, past: pixels.map(|n| Past::Held(0, n as usize)) }
    }
    // The brush where its image is laid again right beside itself on the axes `again` says, whose two edges then meet; and
    // where only its columns or rows from the first to the second of `part`, in px of its size, are of the picture.
    pub(super) fn meeting(mut self, again: [bool; 2]) -> Brush {
        if let Brush::Bitmap { pixels, past, .. } = &mut self {
            for (k, n) in pixels.iter().copied().enumerate().filter(|&(k, _)| again[k]) {
                past[k] = Past::Around(n as usize);
            }
        }
        self
    }
    pub(super) fn parted(mut self, part: [[f64; 2]; 2]) -> Brush {
        if let Brush::Bitmap { pixels, past, size, .. } = &mut self {
            for (k, n) in pixels.iter().copied().enumerate() {
                let at = |v: f64| v / size[k] * f64::from(n);
                let first = (at(part[k][0]) + 1e-6).floor().min(f64::from(n - 1)) as usize;
                past[k] = Past::Held(first, ((at(part[k][1]) - 1e-6).ceil() as usize).clamp(first + 1, n as usize));
            }
        }
        self
    }
    // The pixels of its image, where it is one.
    pub(super) fn bitmap(&self, scope: &mut v8::PinScope<'_, '_>) -> Option<Arc<Bitmap>> {
        match self {
            Brush::Bitmap { drawn: Drawn::Pixels(bitmap), .. } => Some(bitmap.clone()),
            Brush::Bitmap { drawn: Drawn::Document(vector, scale), size, .. } => vector.drawn(scope, *size, *scale),
            _ => None,
        }
    }
    // What it paints with, `bitmap` those pixels: None for an image that has none.
    fn paint<'a>(&'a self, bitmap: Option<&'a Bitmap>) -> Option<Paint<'a>> {
        Some(match self {
            Brush::Solid(c) => Paint::Solid { col: rgb(c), a: c.a },
            Brush::Gradient { kind, stops, repeats } => Paint::Gradient { kind: *kind, stops: stops.clone(), blending: Blending::Css { repeats: *repeats } },
            Brush::Bitmap { size: [w, h], crisp, past, .. } => {
                let bitmap = bitmap?;
                Paint::Image(Image { smooth: !crisp, past: *past, ..Image::whole(&bitmap.rgba, [bitmap.width, bitmap.height], [0.0, 0.0, *w, *h]) })
            }
            Brush::Blurred { mask, at, inset, color } => Paint::Blurred { mask, at: *at, inset: *inset, col: rgb(color), a: color.a },
        })
    }
}
impl Tile {
    pub(super) fn paint<'a>(&'a self, bitmap: Option<&'a Bitmap>) -> Option<Paint<'a>> {
        Some(Paint::Tiled { paint: Box::new(self.brush.paint(bitmap)?), from: self.from, scale: self.scale, at: self.at, size: self.size, step: self.step })
    }
}

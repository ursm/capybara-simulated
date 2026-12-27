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

// Each URL's.
#[derive(Default)]
pub(crate) struct Pictures(HashMap<String, Picture>);
struct Picture {
    bytes: Vec<u8>,
    // …decoded: None before a screenshot showed it, and for bytes that are no image a none inside.
    decoded: Option<Option<Arc<Bitmap>>>,
    // …and made smaller, `[w, h]` pixels: the last asked for.
    shrunk: Option<([u32; 2], Arc<Bitmap>)>,
}
impl Pictures {
    // `url` obtained `bytes`.
    pub(crate) fn obtained(&mut self, url: String, bytes: Vec<u8>) {
        self.0.insert(url, Picture { bytes, decoded: None, shrunk: None });
    }
    // Whether it obtained anything.
    pub(crate) fn has(&self, url: &str) -> bool {
        self.0.contains_key(url)
    }
    fn held(&mut self, url: &str) -> Option<&mut Picture> {
        if !self.0.contains_key(url) {
            let (_, bytes) = url.starts_with("data:").then(|| crate::data_url::process(url)).flatten()?;
            self.obtained(url.to_owned(), bytes);
        }
        self.0.get_mut(url)
    }
    fn decoded(&mut self, url: &str) -> Option<Arc<Bitmap>> {
        let picture = self.held(url)?;
        let bytes = &picture.bytes;
        picture
            .decoded
            .get_or_insert_with(|| match crate::image_decode::decode(bytes, None) {
                Decoded::Bitmap(bitmap) => Some(Arc::new(bitmap.in_srgb())),
                Decoded::Broken => None,
            })
            .clone()
    }
    // …as it is drawn at `size` CSS px, `scale` pixels of the canvas each: an SVG image rendered there, a raster one made as
    // much smaller — but where its pixels are to show (`crisp`) — and one drawn larger than it is as it is.
    fn at(&mut self, url: &str, size: [f64; 2], scale: [f64; 2], crisp: bool) -> Option<Arc<Bitmap>> {
        let whole = self.decoded(url)?;
        if let Some(vector) = &whole.vector {
            return vector.drawn(size, scale);
        }
        if whole.rgba.is_empty() {
            return None;
        }
        let pixels @ [w, h]: [u32; 2] = std::array::from_fn(|k| (size[k] * scale[k]).round().clamp(1.0, f64::from(u32::MAX)) as u32);
        if crisp || (w >= whole.width && h >= whole.height) {
            return Some(whole);
        }
        let picture = self.0.get_mut(url)?;
        if let Some((_, shrunk)) = picture.shrunk.as_ref().filter(|(at, _)| *at == pixels) {
            return Some(shrunk.clone());
        }
        let shrunk = Arc::new(whole.shrunk(w, h));
        picture.shrunk = Some((pixels, shrunk.clone()));
        Some(shrunk)
    }
}

// What of an image shows: a computed `<image>` narrowed to what draws it.
pub(super) enum Source<'a> {
    Url(&'a str),
    Gradient(&'a style::values::computed::image::Gradient),
    Color(&'a style::values::computed::Color),
}
// …and the px of the image a CSS px is — an `image-set()`'s candidate's resolution, else 1. None for one that draws nothing:
// `none`, a `paint()`, a `cross-fade()`, which neither engine draws unprefixed.
pub(super) fn source(image: &CssImage) -> Option<(Source<'_>, f64)> {
    match image {
        CssImage::Url(url) => Some((Source::Url(url.url()?.as_str()), 1.0)),
        CssImage::Gradient(gradient) => Some((Source::Gradient(gradient), 1.0)),
        CssImage::Image(color) => Some((Source::Color(color), 1.0)),
        CssImage::ImageSet(set) => {
            let item = set.items.get(set.selected_index)?;
            let (source, density) = source(&item.image)?;
            Some((source, density * f64::from(item.resolution.dppx())))
        }
        _ => None,
    }
}
// The natural size of `image`: None for one that draws nothing, or has not come.
pub(crate) fn natural_size(arena: &RealmArena, image: &CssImage) -> Option<NaturalSize> {
    let (source, density) = source(image)?;
    source.natural(arena, density)
}
// …as a box that shows it is sized by it (content_images.rs): None for a gradient too.
pub(crate) fn content_size(arena: &RealmArena, image: &CssImage) -> Option<NaturalSize> {
    let (source, density) = source(image)?;
    matches!(source, Source::Url(_)).then(|| source.natural(arena, density)).flatten()
}
impl Source<'_> {
    // Its natural size: none for a gradient or a colour, which have none; None for a URL that obtained no image.
    pub(super) fn natural(&self, arena: &RealmArena, density: f64) -> Option<NaturalSize> {
        match self {
            Source::Url(url) => {
                let n = arena.css_images.borrow_mut().pictures.decoded(url)?.natural;
                Some(NaturalSize { width: n.width.map(|w| w / density), height: n.height.map(|h| h / density), view_box: n.view_box })
            }
            _ => Some(NaturalSize { width: None, height: None, view_box: None }),
        }
    }
    // The brush it is drawn with at `size`, on a canvas of `scale` pixels a px each way: None for one that paints nothing.
    pub(super) fn brush(&self, arena: &RealmArena, s: &ComputedValues, size: [f64; 2], scale: [f64; 2]) -> Option<Brush> {
        match self {
            Source::Url(url) => {
                use style::computed_values::image_rendering::T as ImageRendering;
                let crisp = matches!(s.get_inherited_box().image_rendering, ImageRendering::Pixelated | ImageRendering::CrispEdges);
                let bitmap = arena.css_images.borrow_mut().pictures.at(url, size, scale, crisp)?;
                let past = [Past::Held(0, bitmap.width as usize), Past::Held(0, bitmap.height as usize)];
                Some(Brush::Bitmap { bitmap, size, crisp, past })
            }
            Source::Gradient(gradient) => {
                let (kind, stops, repeats) = super::gradients::gradient(gradient, s, size)?;
                (!stops.is_empty()).then_some(Brush::Gradient { kind, stops, repeats })
            }
            Source::Color(color) => {
                let c = crate::canvas_state::Color::of(s.resolve_color(color));
                (c.a > 0.0).then_some(Brush::Solid(c))
            }
        }
    }
}

// What a shape is filled with, but a plain colour: an image drawn at a size, or the depth of a blurred box in a colour —
// or how far it is from it (`inset`).
pub(super) enum Brush {
    Solid(crate::canvas_state::Color),
    Gradient { kind: Gradient, stops: Vec<Stop>, repeats: bool },
    Bitmap { bitmap: Arc<Bitmap>, size: [f64; 2], crisp: bool, past: [Past; 2] },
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
    // The brush where its image is laid again right beside itself on the axes `again` says, whose two edges then meet; and
    // where only its columns or rows from the first to the second of `part`, in px of its size, are of the picture.
    pub(super) fn meeting(mut self, again: [bool; 2]) -> Brush {
        if let Brush::Bitmap { bitmap, past, .. } = &mut self {
            for (k, n) in [bitmap.width, bitmap.height].into_iter().enumerate().filter(|&(k, _)| again[k]) {
                past[k] = Past::Around(n as usize);
            }
        }
        self
    }
    pub(super) fn parted(mut self, part: [[f64; 2]; 2]) -> Brush {
        if let Brush::Bitmap { bitmap, past, size, .. } = &mut self {
            for (k, n) in [bitmap.width, bitmap.height].into_iter().enumerate() {
                let at = |v: f64| v / size[k] * f64::from(n);
                let first = (at(part[k][0]) + 1e-6).floor().min(f64::from(n - 1)) as usize;
                past[k] = Past::Held(first, ((at(part[k][1]) - 1e-6).ceil() as usize).clamp(first + 1, n as usize));
            }
        }
        self
    }
    pub(super) fn paint(&self) -> Paint<'_> {
        match self {
            Brush::Solid(c) => Paint::Solid { col: rgb(c), a: c.a },
            Brush::Gradient { kind, stops, repeats } => Paint::Gradient { kind: *kind, stops: stops.clone(), blending: Blending::Css { repeats: *repeats } },
            Brush::Bitmap { bitmap, size: [w, h], crisp, past } => {
                Paint::Image(Image { smooth: !crisp, past: *past, ..Image::whole(&bitmap.rgba, [bitmap.width, bitmap.height], [0.0, 0.0, *w, *h]) })
            }
            Brush::Blurred { mask, at, inset, color } => Paint::Blurred { mask, at: *at, inset: *inset, col: rgb(color), a: color.a },
        }
    }
}
impl Tile {
    pub(super) fn paint(&self) -> Paint<'_> {
        Paint::Tiled { paint: Box::new(self.brush.paint()), from: self.from, scale: self.scale, at: self.at, size: self.size, step: self.step }
    }
}

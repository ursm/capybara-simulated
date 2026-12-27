// An SVG image: a document no page holds, in an arena and with a style engine of its own, which svg_paint.rs writes out as it
// does an `<svg>` of the page — so a style sheet of it, its units and its media queries (of the size it is drawn at) are what
// they are there. It is an image: it loads nothing (`<image href>` to a file or a URL draws nothing; a `data:` one does), and
// its text is set in the system's faces. Its animations are at their start.
//
// Not painted: a `<foreignObject>`, which takes a layout, and the box of its root but for the background colour.

use std::sync::{Arc, Mutex, PoisonError};

use resvg::{tiny_skia, usvg};
use web_atoms::ns;

use crate::dom::{NaturalSize, NodeData, NodeId, NodeKind, RealmArena};
use crate::image_decode::{decode, fits, svg_natural_size, unpremultiplied, Bitmap, Decoded};
use crate::sheet_owners::{associates_sheet, pi_attributes, style_is_css};
use crate::sheets::SheetSource;
use crate::sprites::Held;
use crate::style::{Screen, StyleEngine};
use crate::svg_geometry as geometry;
use crate::svg_lengths::Lengths;
use crate::svg_paint::{rendered, Document, Picture, Shown};

// An SVG image's document, and the picture last drawn of it: at which size, in px, and in how many pixels.
pub(crate) struct Vector {
    pub(crate) source: String,
    pub(crate) natural: NaturalSize,
    drawn: Mutex<Option<([f64; 2], [u32; 2], Arc<Bitmap>)>>,
}
// The most pixels such a picture has as it is shown: one drawn larger — behind the whole of a tall page — is enlarged from
// them.
const MOST_RENDERED: f64 = (1u32 << 24) as f64;
impl Vector {
    pub(crate) fn of(source: String, natural: NaturalSize) -> Arc<Vector> {
        Arc::new(Vector { source, natural, drawn: Mutex::default() })
    }
    // Drawn at `size` px, `scale` pixels each, sharp however it is scaled — of `MOST_RENDERED` pixels at the most, or as many as
    // its own size where that has more, its bitmap saying how many: None for one of no area, or that the renderer cannot take.
    pub(crate) fn drawn(&self, size: [f64; 2], scale: [f64; 2]) -> Option<Arc<Bitmap>> {
        let pixels: [f64; 2] = std::array::from_fn(|k| (size[k] * scale[k]).round().max(1.0));
        let (width, height) = self.natural.concrete();
        let own = if fits(width as u32, height as u32) { width * height } else { 0.0 };
        let over = (pixels[0] * pixels[1] / own.max(MOST_RENDERED)).sqrt().max(1.0);
        self.picture(size, pixels.map(|n| ((n / over) as u32).max(1)))
    }
    // What `[x, y, w, h]` of it holds as it is drawn at `size` px, `scale` pixels each: of an image too large to be drawn whole.
    pub(crate) fn part(&self, size: [f64; 2], scale: [f64; 2], [x, y, w, h]: [f64; 4]) -> Option<Bitmap> {
        let [width, height] = [w * scale[0], h * scale[1]].map(|n| (n.round() as u32).max(1));
        // (…each axis scaled to whole pixels)
        let by = [f64::from(width) / w, f64::from(height) / h];
        let rgba = fits(width, height).then(|| contained(|| self.raster(size, [size[0] * by[0], size[1] * by[1]], [x * by[0], y * by[1]], [width, height])))??;
        Some(Bitmap { rgba, ..Bitmap::undrawable(width, height) })
    }
    // …in as many as it is asked for, whose bytes a script reads: none for more than an image is decoded to.
    pub(crate) fn exact(&self, size: [f64; 2], scale: [f64; 2]) -> Option<Arc<Bitmap>> {
        let pixels = std::array::from_fn(|k| ((size[k] * scale[k]).round() as u32).max(1));
        fits(pixels[0], pixels[1]).then(|| self.picture(size, pixels)).flatten()
    }
    fn picture(&self, size: [f64; 2], pixels: [u32; 2]) -> Option<Arc<Bitmap>> {
        if [self.natural.width, self.natural.height].contains(&Some(0.0)) {
            return None;
        }
        let mut drawn = self.drawn.lock().unwrap_or_else(PoisonError::into_inner);
        if !drawn.as_ref().is_some_and(|(at, of, _)| *at == size && *of == pixels) {
            let rgba = contained(|| self.raster(size, pixels.map(f64::from), [0.0; 2], pixels))?;
            let [width, height] = pixels;
            let made = Bitmap { width, height, natural: self.natural, rgba, rgba_p3: None, display_p3: false, orientation: 1, vector: None };
            *drawn = Some((size, pixels, Arc::new(made)));
        }
        drawn.as_ref().map(|(.., bitmap)| bitmap.clone())
    }
    // …at its concrete size: what an ImageBitmap is made of, `scale` pixels each.
    pub(crate) fn whole(&self, scale: [f64; 2]) -> Option<Arc<Bitmap>> {
        let (width, height) = self.natural.concrete();
        self.exact([width, height], scale)
    }
    // Whether it has both of its natural dimensions.
    pub(crate) fn is_sized(&self) -> bool {
        self.natural.width.is_some() && self.natural.height.is_some()
    }
    // …as an SVG `<image>` of `size` shows it: by that one's `preserveAspectRatio`, in place of its own (SVG 2 §12.3; Firefox,
    // where Chrome goes by its own) — which one of no `viewBox` has no use for.
    pub(crate) fn shown(&self, size: [f64; 2], fit: &str) -> Option<usvg::Tree> {
        contained(|| self.tree(size, size, Some(fit)))
    }
    // The `w` × `h` pixels from `(x, y)` on of what it draws at `size` px in a picture of `whole` pixels.
    fn raster(&self, size: [f64; 2], whole: [f64; 2], at: [f64; 2], [w, h]: [u32; 2]) -> Option<Vec<u8>> {
        let drawn = self.tree(size, whole, None).map_or_else(|| tiny_skia::Pixmap::new(w, h), |tree| rendered(&tree, at, [w, h]));
        drawn.as_ref().map(unpremultiplied)
    }
    // What it draws at `size` px, as a tree of `pixels`: `size` is the root's viewport, whatever `width` and `height` the document
    // gives it, so its `viewBox` and its `preserveAspectRatio` — `fit`, where one is given — place the drawing in it, and a
    // percentage resolves against it; one of no `viewBox` is stretched from the size it has, on each axis it has one (Chrome
    // and Firefox).
    fn tree(&self, size: [f64; 2], pixels: [f64; 2], fit: Option<&str>) -> Option<usvg::Tree> {
        // (…in place of the root's own attributes)
        let mut given: Vec<(&str, String)> = Vec::new();
        let document = parsed(&self.source)?;
        if document.root_element().attribute("viewBox").is_some_and(geometry::view_box_empty) {
            return None;
        }
        if self.natural.view_box.is_none() {
            let own = [self.natural.width.unwrap_or(size[0]), self.natural.height.unwrap_or(size[1])];
            given.push(("viewBox", format!("0 0 {} {}", own[0], own[1])));
        }
        if let Some(fit) = if self.natural.view_box.is_none() { Some("none") } else { fit } {
            given.push(("preserveAspectRatio", fit.to_owned()));
        }
        let mut styled = Styled::of(&document, &given, size);
        let Document { text, images } = styled.with_faces(|arena, engine, root| crate::svg_paint::image_document(arena, engine, root, size, pixels))?;
        let images: Vec<Option<Picture>> = images.iter().map(Shown::held_picture).collect();
        crate::svg_paint::tree(&text, &images, &[])
    }
}
// The natural size of an SVG image.
pub(crate) fn natural_size(doc: &roxmltree::Document<'_>) -> NaturalSize {
    let root = doc.root_element();
    let of = |lengths: &Lengths| svg_natural_size(|name| root.attribute(name), lengths);
    // (…one in units of its font, which its style sheets may set, with it styled)
    let relative = |name: &str| root.attribute(name).is_some_and(|v| ["em", "ex", "ch", "cap", "ic", "lh"].iter().any(|unit| v.to_ascii_lowercase().contains(unit)));
    if !relative("width") && !relative("height") {
        return of(&Lengths::default());
    }
    Styled::of(doc, &[], [0.0; 2]).with_faces(|arena, _, root| of(&Lengths::new(arena, geometry::style(arena, root).as_deref())))
}

// An SVG image's document made, with the engine of its styles, shown in a viewport of its own.
pub(crate) struct Styled {
    pub(crate) arena: RealmArena,
    engine: StyleEngine,
    pub(crate) root: NodeId,
}
impl Styled {
    // …the attributes `given` in place of its root's own of those names.
    pub(crate) fn of(parsed: &roxmltree::Document<'_>, given: &[(&str, String)], viewport: [f64; 2]) -> Styled {
        Styled::showing(parsed, given, viewport, |_| None)
    }
    // …and the images `held` has by their `href`s, beside those that hold themselves (a `data:` URL's).
    pub(crate) fn showing(parsed: &roxmltree::Document<'_>, given: &[(&str, String)], viewport: [f64; 2], held: impl Fn(&str) -> Option<Held>) -> Styled {
        let mut arena = RealmArena::default();
        arena.style_lock = crate::style::StyleLock::of_images();
        let doc = arena.create(NodeData::of_kind(NodeKind::Document, Vec::new()), None);
        arena.set_realm_document(arena.cur(), doc);
        let mut sheets = Vec::new();
        for pi in parsed.root().children().filter_map(|child| child.pi()) {
            let mut n = NodeData::of_kind(NodeKind::ProcessingInstruction, pi.value.unwrap_or_default().encode_utf16().collect());
            n.local_name = pi.target.into();
            let id = arena.create(n, Some(doc));
            sheets.extend(linked_sheet(&arena, id));
        }
        let mut images = Vec::new();
        let root = build(&mut arena, doc, parsed.root_element(), given, &mut sheets, &mut images);
        let mut shown = rustc_hash::FxHashMap::default();
        for id in images {
            let Some(n) = arena.get(id) else { continue };
            let Some(image) = n.svg_href().and_then(|href| holding(href).or_else(|| held(href).filter(|_| &*n.local_name == "image"))) else { continue };
            arena.set_natural_size(id, Some(image.bitmap.natural));
            shown.insert(id, image);
        }
        arena.sprites.held = Some(shown);
        let screen = Screen { viewport: (viewport[0] as f32, viewport[1] as f32), touch: false };
        let mut engine = StyleEngine::for_document(None, &arena, URL, false, false, screen);
        let lock = arena.style_lock.0.clone();
        let ids: Vec<u32> = sheets.iter().map(|source| arena.sheets.make(&lock, source, false).0).collect();
        engine.set_sheets(doc, &ids.iter().filter_map(|&id| arena.sheets.get(id)).collect::<Vec<_>>());
        Styled { arena, engine, root }
    }
    // What `ask` answers of it as it is styled — and again once a face it went without is told (font_resolve.rs
    // `with_style_faces`, a page's).
    pub(crate) fn with_faces<R>(&mut self, ask: impl Fn(&RealmArena, &StyleEngine, NodeId) -> R) -> R {
        let Styled { arena, engine, root } = self;
        loop {
            engine.flush(arena, 0.0);
            let answer = ask(arena, engine, *root);
            let missing = arena.faces.with(|faces| faces.metrics_missing().to_vec());
            if missing.is_empty() {
                return answer;
            }
            for (family, styling) in missing {
                let face = crate::walk_ops::measuring_face(crate::font_resolve::system_face(&family, styling));
                let told = arena.faces.with(|faces| faces.learn((family, styling), face));
                if told.root_line {
                    engine.root_line_told(arena);
                }
                if told.restyle {
                    engine.faces_told();
                }
            }
        }
    }
}
// The sheet an `<?xml-stylesheet?>` associates, whose URL holds it.
fn linked_sheet(arena: &RealmArena, id: NodeId) -> Option<SheetSource> {
    let attributes = pi_attributes(arena.get(id).filter(|_| associates_sheet(arena, id))?)?;
    let get = |name: &str| attributes.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    let (_, css) = crate::data_url::process(get("href")?)?;
    Some(sheet(String::from_utf8_lossy(&css).into_owned(), get("media")))
}
fn sheet(css: String, media: Option<&str>) -> SheetSource {
    SheetSource { css, base: URL.to_owned(), media: media.unwrap_or_default().to_owned(), constructed: false, located: false }
}
// The URL such a document has: no other's, so that a `#id` is of it alone.
const URL: &str = "about:blank";

// `draw`, for which a document the renderer cannot take draws nothing, the rest of the page as it is.
fn contained<R>(draw: impl FnOnce() -> Option<R>) -> Option<R> {
    crate::deep_stack::on_deep_stack(|| std::panic::catch_unwind(std::panic::AssertUnwindSafe(draw))).ok().flatten()
}

// The image a URL holds itself.
fn holding(href: &str) -> Option<Held> {
    let Decoded::Bitmap(bitmap) = decode(&crate::data_url::process(href.trim())?.1, None) else { return None };
    Some(Held { bitmap: bitmap.into(), tainted: false })
}
impl Held {
    // The picture of it in a rectangle of `size`, fitted as `fit` says.
    pub(crate) fn picture(&self, size: [f64; 2], fit: Option<&str>) -> Option<Picture> {
        let bitmap = &self.bitmap;
        match &bitmap.vector {
            Some(vector) => vector.shown(size, fit.unwrap_or_default()).map(Picture::Document),
            None if bitmap.rgba.is_empty() => None,
            None => crate::svg_paint::png([bitmap.width, bitmap.height], &bitmap.rgba),
        }
    }
}

// `text` as the SVG document it is: one whose root is of SVG's namespace.
pub(crate) fn parsed(text: &str) -> Option<roxmltree::Document<'_>> {
    let options = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    roxmltree::Document::parse_with_options(text, options).ok().filter(|doc| doc.root_element().has_tag_name((&*ns!(svg), "svg")))
}
// `element` and all it holds, made in `arena` as a child of `parent`, the attributes `given` in place of its own of those names;
// and the style sheets among them, and the elements that show an image.
fn build(arena: &mut RealmArena, parent: NodeId, element: roxmltree::Node<'_, '_>, given: &[(&str, String)], sheets: &mut Vec<SheetSource>, images: &mut Vec<NodeId>) -> NodeId {
    let mut n = NodeData::of_kind(NodeKind::Element, Vec::new());
    n.local_name = element.tag_name().name().into();
    n.ns = element.tag_name().namespace().unwrap_or_default().into();
    n.attributes = given.iter().map(|(name, value)| ((*name).to_owned(), value.clone())).collect();
    for a in element.attributes().filter(|a| a.namespace().is_some() || given.iter().all(|(name, _)| *name != a.name())) {
        let Some(ns) = a.namespace() else {
            n.attributes.push((a.name().to_owned(), a.value().to_owned()));
            continue;
        };
        let key = format!("{}:{}", element.lookup_prefix(ns).unwrap_or_default(), a.name());
        n.attributes.push((key.clone(), a.value().to_owned()));
        n.attr_ns.push((key, ns.to_owned(), a.name().to_owned()));
    }
    if n.ns == ns!(svg) && &*n.local_name == "style" && style_is_css(&n) {
        let css = element.children().filter_map(|c| c.text().filter(|_| c.is_text())).collect();
        sheets.push(sheet(css, n.plain_attr("media")));
    }
    let shows = n.ns == ns!(svg) && matches!(&*n.local_name, "image" | "feImage");
    let id = arena.create(n, Some(parent));
    if shows {
        images.push(id);
    }
    for child in element.children() {
        if child.is_element() {
            crate::deep_stack::on_deep_stack(|| build(arena, id, child, &[], sheets, images));
        } else if let Some(text) = child.text().filter(|_| child.is_text()) {
            arena.create(NodeData::of_kind(NodeKind::Text, text.encode_utf16().collect()), Some(id));
        }
    }
    id
}

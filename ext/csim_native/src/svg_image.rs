// An SVG image: a document no page holds, in an arena and with a style engine of its own, which svg_paint.rs writes out as it
// does an `<svg>` of the page — so a style sheet of it, its units and its media queries (of the size it is drawn at) are what
// they are there. It is an image: it loads nothing (`<image href>` to a file or a URL draws nothing; a `data:` one does), and
// its text is set in the system's faces and in those its `@font-face`s hold themselves. Its animations are at their start.
//
// One with CSS boxes in it — a `<foreignObject>`'s content, borders and the like of its root — is laid out as a page is
// (walk_ops.rs `lay_out_apart`), and painted by the page's painter (paint.rs).

use std::sync::{Arc, Mutex, PoisonError};

use resvg::usvg;
use web_atoms::ns;

use crate::dom::{DocumentTarget, NaturalSize, NodeData, NodeId, NodeKind, RealmArena};
use crate::font_faces::{FaceRecord, FaceSource};
use crate::image_decode::{decode, fits, svg_natural_size, unpremultiplied, Bitmap, Decoded};
use crate::sheet_owners::{associates_sheet, pi_attributes, style_is_css};
use crate::sheets::SheetSource;
use crate::sprites::Held;
use crate::style::{Screen, StyleEngine};
use crate::svg_geometry as geometry;
use crate::svg_lengths::Lengths;
use crate::svg_paint::{rendered, Document, Picture, Shown};
use crate::svg_view::View;
use crate::walk::FaceKey;

// An SVG image's document, and the picture last drawn of it: at which size, in px, and in how many pixels.
pub(crate) struct Vector {
    pub(crate) source: String,
    pub(crate) natural: NaturalSize,
    // …as the fragment of its URL asks for it to be shown.
    view: View,
    drawn: Mutex<Option<([f64; 2], [u32; 2], Arc<Bitmap>)>>,
}
// The most pixels such a picture has as it is shown: one drawn larger — behind the whole of a tall page — is enlarged from
// them.
const MOST_RENDERED: f64 = (1u32 << 24) as f64;
impl Vector {
    pub(crate) fn of(source: String, natural: NaturalSize) -> Arc<Vector> {
        Arc::new(Vector { source, natural, view: View::default(), drawn: Mutex::default() })
    }
    // …as the URL `url` has it shown: none for one that is what it is already.
    pub(crate) fn viewed(&self, url: &str) -> Option<Arc<Vector>> {
        let fragment = url.split_once('#').map_or("", |(_, fragment)| fragment);
        if fragment.is_empty() && self.view.is_whole() {
            return None;
        }
        let document = parsed(&self.source)?;
        let view = View::of(document.root_element(), natural_size(&document, &View::default()), fragment);
        if view == self.view {
            return None;
        }
        Some(Arc::new(Vector { source: self.source.clone(), natural: natural_size(&document, &view), view, drawn: Mutex::default() }))
    }
    // Drawn at `size` px, `scale` pixels each, sharp however it is scaled — of `MOST_RENDERED` pixels at the most, or as many as
    // its own size where that has more, its bitmap saying how many: None for one of no area, or that the renderer cannot take.
    pub(crate) fn drawn(&self, scope: &mut v8::PinScope<'_, '_>, size: [f64; 2], scale: [f64; 2]) -> Option<Arc<Bitmap>> {
        self.picture(scope, size, self.pixels(size, scale))
    }
    // …those pixels.
    pub(crate) fn pixels(&self, size: [f64; 2], scale: [f64; 2]) -> [u32; 2] {
        let pixels: [f64; 2] = std::array::from_fn(|k| (size[k] * scale[k]).round().max(1.0));
        let (width, height) = self.natural.concrete();
        let own = if fits(width as u32, height as u32) { width * height } else { 0.0 };
        let over = (pixels[0] * pixels[1] / own.max(MOST_RENDERED)).sqrt().max(1.0);
        pixels.map(|n| ((n / over) as u32).max(1))
    }
    // What `[x, y, w, h]` of it holds as it is drawn at `size` px, `scale` pixels each: of an image too large to be drawn whole.
    pub(crate) fn part(&self, scope: &mut v8::PinScope<'_, '_>, size: [f64; 2], scale: [f64; 2], [x, y, w, h]: [f64; 4]) -> Option<Bitmap> {
        let [width, height] = [w * scale[0], h * scale[1]].map(|n| (n.round() as u32).max(1));
        // (…each axis scaled to whole pixels)
        let by = [f64::from(width) / w, f64::from(height) / h];
        let rgba = fits(width, height).then(|| self.raster(scope, size, [size[0] * by[0], size[1] * by[1]], [x * by[0], y * by[1]], [width, height]))??;
        Some(Bitmap { rgba, ..Bitmap::undrawable(width, height) })
    }
    // …in as many as it is asked for, whose bytes a script reads: none for more than an image is decoded to.
    pub(crate) fn exact(&self, scope: &mut v8::PinScope<'_, '_>, size: [f64; 2], scale: [f64; 2]) -> Option<Arc<Bitmap>> {
        let pixels = std::array::from_fn(|k| ((size[k] * scale[k]).round() as u32).max(1));
        fits(pixels[0], pixels[1]).then(|| self.picture(scope, size, pixels)).flatten()
    }
    fn picture(&self, scope: &mut v8::PinScope<'_, '_>, size: [f64; 2], pixels: [u32; 2]) -> Option<Arc<Bitmap>> {
        if [self.natural.width, self.natural.height].contains(&Some(0.0)) {
            return None;
        }
        let last = || self.drawn.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((.., bitmap)) = last().as_ref().filter(|(at, of, _)| *at == size && *of == pixels) {
            return Some(bitmap.clone());
        }
        let rgba = self.raster(scope, size, pixels.map(f64::from), [0.0; 2], pixels)?;
        let [width, height] = pixels;
        let made = Arc::new(Bitmap { natural: self.natural, rgba, ..Bitmap::undrawable(width, height) });
        *last() = Some((size, pixels, made.clone()));
        Some(made)
    }
    // …at its concrete size: what an ImageBitmap is made of, `scale` pixels each.
    pub(crate) fn whole(&self, scope: &mut v8::PinScope<'_, '_>, scale: [f64; 2]) -> Option<Arc<Bitmap>> {
        let (width, height) = self.natural.concrete();
        self.exact(scope, [width, height], scale)
    }
    // Whether it has both of its natural dimensions.
    pub(crate) fn is_sized(&self) -> bool {
        self.natural.width.is_some() && self.natural.height.is_some()
    }
    // …as an SVG `<image>` shows it: by that one's `preserveAspectRatio`, in place of its own (SVG 2 §12.3; Firefox, where Chrome
    // goes by its own) — which one of no `viewBox` has no use for.
    pub(crate) fn shown(&self, scope: &mut v8::PinScope<'_, '_>, shown: &Shown) -> Option<Picture> {
        let size = shown.size;
        let mut styled = self.styled(size, Some(shown.fit.as_deref().unwrap_or_default()))?;
        if !styled.boxed() {
            return Drawing::of(&mut styled, size, size)?.tree(scope).map(Picture::Document);
        }
        let pixels = self.pixels(size, shown.scale);
        let list = styled.list(size, pixels.map(f64::from), [0.0; 2], pixels)?;
        crate::svg_paint::png(pixels, &list.pixels(scope, f64::from(pixels[0]), f64::from(pixels[1]))?)
    }
    // The `w` × `h` pixels from `(x, y)` on of what it draws at `size` px in a picture of `whole` pixels.
    fn raster(&self, scope: &mut v8::PinScope<'_, '_>, size: [f64; 2], whole: [f64; 2], at: [f64; 2], [w, h]: [u32; 2]) -> Option<Vec<u8>> {
        let nothing = || vec![0; w as usize * h as usize * 4];
        let Some(mut styled) = self.styled(size, None) else { return Some(nothing()) };
        if styled.boxed() {
            return Some(styled.list(size, whole, at, [w, h]).and_then(|list| list.pixels(scope, f64::from(w), f64::from(h))).unwrap_or_else(nothing));
        }
        let Some(drawing) = Drawing::of(&mut styled, size, whole) else { return Some(nothing()) };
        let Some(tree) = drawing.tree(scope) else { return Some(nothing()) };
        contained(move || rendered(&tree, at, [w, h]).as_ref().map(unpremultiplied))
    }
    // Its document styled as it is drawn at `size` px: the root's viewport, whatever `width` and `height` the document gives it, so
    // its `viewBox` and its `preserveAspectRatio` — `fit`, where one is given — place the drawing in it, and a percentage resolves
    // against it; one of no `viewBox` is stretched from the size it has, on each axis it has one (Chrome and Firefox). None for one
    // that draws nothing.
    fn styled(&self, size: [f64; 2], fit: Option<&str>) -> Option<Styled> {
        let document = parsed(&self.source)?;
        let root = document.root_element();
        let view_box = self.view.view_box.as_deref();
        if view_box.or_else(|| root.attribute("viewBox")).is_some_and(geometry::view_box_empty) {
            return None;
        }
        // (…in place of the root's own attributes; and the size of its content box, whatever its style sheets say of it: Chrome and
        // Firefox)
        let [w, h] = size;
        let sized = format!("width: {w}px; height: {h}px; min-width: 0; min-height: 0; max-width: none; max-height: none; box-sizing: content-box;").replace(';', " !important;");
        let mut given: Vec<(&str, String)> = vec![("style", format!("{}; {sized}", root.attribute("style").unwrap_or_default()))];
        if self.natural.view_box.is_none() {
            let own = [self.natural.width.unwrap_or(w), self.natural.height.unwrap_or(h)];
            given.push(("viewBox", format!("0 0 {} {}", own[0], own[1])));
        } else {
            given.extend(view_box.map(|view_box| ("viewBox", view_box.to_owned())));
        }
        if let Some(fit) = if self.natural.view_box.is_none() { Some("none") } else { fit.or(self.view.fit.as_deref()) } {
            given.push(("preserveAspectRatio", fit.to_owned()));
        }
        contained(|| {
            let mut styled = Styled::of(&document, &given, size);
            styled.show(&self.view, size);
            Some(styled)
        })
    }
}
// What the renderer draws of an SVG image with no CSS box in it.
struct Drawing(Document);
impl Drawing {
    // …at `size` px, in a picture of `pixels`.
    fn of(styled: &mut Styled, size: [f64; 2], pixels: [f64; 2]) -> Option<Drawing> {
        contained(|| styled.with_faces(|arena, engine, root| crate::svg_paint::image_document(arena, engine, root, size, pixels))).map(Drawing)
    }
    fn tree(&self, scope: &mut v8::PinScope<'_, '_>) -> Option<usvg::Tree> {
        let images = crate::paint::pictures(scope, &self.0);
        contained(|| crate::svg_paint::tree(&self.0.text, &images, &[]))
    }
}
// The natural size of an SVG image, shown as `view` has it.
pub(crate) fn natural_size(doc: &roxmltree::Document<'_>, view: &View) -> NaturalSize {
    let root = doc.root_element();
    let of = |lengths: &Lengths| svg_natural_size(|name| view.view_box.as_deref().filter(|_| name == "viewBox").or_else(|| root.attribute(name)), lengths);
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
    // Whether there is a `<foreignObject>` in it.
    foreign: bool,
    // Its `@font-face`s, and the file each is read from, once it is asked for a face.
    faces: Option<(Vec<FaceRecord>, Vec<Option<String>>)>,
}
impl Styled {
    // …the attributes `given` in place of its root's own of those names.
    pub(crate) fn of(parsed: &roxmltree::Document<'_>, given: &[(&str, String)], viewport: [f64; 2]) -> Styled {
        Styled::showing(parsed, given, viewport, |_| None)
    }
    // …and the images `held` has by their `href`s, beside those that hold themselves (a `data:` URL's).
    pub(crate) fn showing(parsed: &roxmltree::Document<'_>, given: &[(&str, String)], viewport: [f64; 2], held: impl Fn(&str) -> Option<Held>) -> Styled {
        let mut arena = RealmArena::default();
        arena.content_visibility.show_all();
        arena.style_lock = crate::style::StyleLock::of_images();
        let doc = arena.create(NodeData::of_kind(NodeKind::Document, Vec::new()), None);
        arena.set_realm_document(arena.cur(), doc);
        let mut found = Found::default();
        for pi in parsed.root().children().filter_map(|child| child.pi()) {
            let mut n = NodeData::of_kind(NodeKind::ProcessingInstruction, pi.value.unwrap_or_default().encode_utf16().collect());
            n.local_name = pi.target.into();
            let id = arena.create(n, Some(doc));
            found.sheets.extend(linked_sheet(&arena, id));
        }
        let root = build(&mut arena, doc, parsed.root_element(), given, &mut found);
        // (…its animations at the time 0 of its timeline: an image is a still one here, and Chrome's and Firefox's begin there)
        arena.loaded_at = Some(0.0);
        crate::smil::sync(&mut arena, None);
        let screen = Screen { viewport: (viewport[0] as f32, viewport[1] as f32), ratio: 1.0, touch: false };
        let mut shown = rustc_hash::FxHashMap::default();
        for id in found.images {
            let Some(n) = arena.get(id) else { continue };
            let (href, density) = if n.is_html() {
                let media = |media: &str| crate::style::media_matches(None, &arena, screen, media);
                let size = |sizes: &str| crate::style::source_size(None, &arena, screen, sizes);
                crate::image_source::select(&arena, id, f64::from(screen.ratio), &media, &size).unzip()
            } else {
                (n.shown_href().map(str::to_owned), None)
            };
            let image = href.and_then(|href| holding(&href).or_else(|| held(&href).filter(|_| &*n.local_name == "image")));
            let Some(image) = image else { continue };
            arena.set_natural_size(id, Some(image.bitmap.natural.over(density.filter(|&d| d > 0.0).unwrap_or(1.0))));
            shown.insert(id, image);
        }
        arena.sprites.held = Some(shown);
        let mut engine = StyleEngine::for_document(None, &arena, URL, false, false, screen);
        let lock = arena.style_lock.0.clone();
        let ids: Vec<u32> = found.sheets.iter().map(|source| arena.sheets.make(&lock, source, false).0).collect();
        engine.set_sheets(doc, &ids.iter().filter_map(|&id| arena.sheets.get(id)).collect::<Vec<_>>());
        Styled { arena, engine, root, foreign: found.foreign, faces: None }
    }
    // Shown at `size` px as `view` transforms it, the element it names its document's target.
    fn show(&mut self, view: &View, [w, h]: [f64; 2]) {
        let Styled { arena, root, .. } = self;
        if let Some(transform) = view.transform {
            let user = arena.get(*root).map_or(geometry::IDENTITY, |n| geometry::viewbox_map(n, w, h).0);
            let shown = geometry::invert(&user).map(|back| geometry::then(&geometry::then(&user, &transform), &back));
            arena.svg_views.insert(*root, shown.unwrap_or(geometry::IDENTITY));
        }
        if let (Some(target), Some(doc)) = (&view.target, arena.realm_document(arena.cur())) {
            let named = std::iter::once(*root).chain(crate::focus::descendants(arena, *root)).find(|&id| arena.get(id).is_some_and(|n| n.get_attr("id") == Some(target)));
            arena.target = Some(DocumentTarget { doc, fragments: vec![target.clone()], element: named, tries: false, adopted_out: false });
        }
    }
    // Its viewport units those of a viewport of `size`, its media queries still of its own.
    pub(crate) fn size_viewport_units(&mut self, size: [f64; 2]) {
        self.engine.size_viewport_units(size);
        self.arena.window_viewport.set(size, true);
    }
    // What `ask` answers of it as it is styled — and again once a face it went without is told (font_resolve.rs
    // `with_style_faces`, a page's).
    pub(crate) fn with_faces<R>(&mut self, ask: impl Fn(&RealmArena, &StyleEngine, NodeId) -> R) -> R {
        loop {
            self.engine.flush(&mut self.arena, 0.0);
            let answer = ask(&self.arena, &self.engine, self.root);
            let missing = self.arena.faces.with(|faces| faces.metrics_missing().to_vec());
            if missing.is_empty() {
                return answer;
            }
            self.teach(missing);
        }
    }
    // Whether it has CSS boxes: what is in a `<foreignObject>`, or more of its root's own than a background colour.
    fn boxed(&mut self) -> bool {
        self.foreign || contained(|| Some(self.with_faces(|arena, _, root| crate::paint::is_decorated(arena, root)))).unwrap_or(false)
    }
    // What the page's painter draws of it at `size` px, for the `w` × `h` pixels from `at` on of a picture of `whole` pixels: None for
    // nothing.
    fn list(&mut self, size: [f64; 2], whole: [f64; 2], at: [f64; 2], pixels: [u32; 2]) -> Option<crate::paint::List> {
        let map = [whole[0] / size[0], 0.0, 0.0, whole[1] / size[1], -at[0], -at[1]];
        // (…each round settling the containers inside the last's)
        let mut rounds = CONTAINERS_NESTED;
        self.engine.containers.settling = true;
        contained(|| loop {
            self.engine.flush(&mut self.arena, 0.0);
            let painted = match crate::walk_ops::lay_out_apart(&mut self.arena, &self.engine, self.root, size) {
                Ok(painted) => painted?,
                Err(wanted) => {
                    self.teach(wanted);
                    continue;
                }
            };
            if rounds > 0 && crate::container_queries::restyle_moved_in(&mut self.engine, &self.arena) {
                rounds -= 1;
                continue;
            }
            let list = crate::paint::list_apart(&self.arena, &mut self.engine, &painted, map, pixels.map(f64::from));
            let missing = self.arena.faces.with(|faces| faces.metrics_missing().to_vec());
            if missing.is_empty() {
                return Some(list);
            }
            self.teach(missing);
        })
    }
    // The faces `wanted` told.
    fn teach(&mut self, wanted: Vec<FaceKey>) {
        let Styled { arena, engine, faces, .. } = self;
        let (records, files) = faces.get_or_insert_with(|| {
            let rules = engine.font_rules(&arena.sheets);
            arena.faces.with(|known| known.palettes = rules.palettes);
            let records: Vec<FaceRecord> = rules.faces.into_iter().map(|face| face.record.unwrap_or_default()).collect();
            let files = records.iter().map(|face| face.sources.iter().find_map(font_file)).collect();
            (records, files)
        });
        for (family, styling) in wanted {
            let face = crate::walk_ops::measuring_face(crate::font_resolve::apart_face(records, files, &family, styling));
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
// How deep the containers of such a document nest that a query is answered in.
const CONTAINERS_NESTED: usize = 64;
// The file a source of an `@font-face` gives: a font its URL holds, or one of the machine's.
fn font_file(source: &FaceSource) -> Option<String> {
    let path = match source {
        FaceSource::Url(url) => crate::font::held_file(url),
        FaceSource::Local(name) => crate::system_fonts::local(name),
    };
    path.filter(|path| crate::font::register_path(path) >= 0)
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
    let Decoded::Bitmap(bitmap) = decode(&crate::data_url::process(href.trim())?.1) else { return None };
    Some(Held { bitmap: bitmap.viewed(href).into(), tainted: false })
}
impl Held {
    // The picture of it as an `<image>` shows it.
    pub(crate) fn picture(&self, scope: &mut v8::PinScope<'_, '_>, shown: &Shown) -> Option<Picture> {
        let bitmap = &self.bitmap;
        match &bitmap.vector {
            Some(vector) => vector.shown(scope, shown),
            None if bitmap.rgba.is_empty() => None,
            None => crate::svg_paint::png([bitmap.width, bitmap.height], &bitmap.rgba),
        }
    }
}

// `text` as the SVG document it is: one whose root is of SVG's namespace. (…however deep it nests, whose parser calls itself once
// a level)
pub(crate) fn parsed(text: &str) -> Option<roxmltree::Document<'_>> {
    let options = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let document = crate::deep_stack::on_deep_stack(|| roxmltree::Document::parse_with_options(text, options));
    document.ok().filter(|doc| doc.root_element().has_tag_name((&*ns!(svg), "svg")))
}
// The style sheets of a document, the elements in it that show an image, and whether one is a `<foreignObject>`.
#[derive(Default)]
struct Found {
    sheets: Vec<SheetSource>,
    images: Vec<NodeId>,
    foreign: bool,
}
// `element` and all it holds, made in `arena` as a child of `parent`, the attributes `given` in place of its own of those names;
// and what is `found` among them.
fn build(arena: &mut RealmArena, parent: NodeId, element: roxmltree::Node<'_, '_>, given: &[(&str, String)], found: &mut Found) -> NodeId {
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
    if (n.ns == ns!(svg) || n.is_html()) && &*n.local_name == "style" && style_is_css(&n) {
        let css = element.children().filter_map(|c| c.text().filter(|_| c.is_text())).collect();
        found.sheets.push(sheet(css, n.plain_attr("media")));
    }
    found.foreign |= geometry::is_foreign_object(&n);
    let shows = n.is_html_named("img") || n.ns == ns!(svg) && matches!(&*n.local_name, "image" | "feImage");
    let animates = crate::smil::is_animation_element(&n);
    let id = arena.create(n, Some(parent));
    if animates {
        arena.insert_animation(id);
    }
    if shows {
        found.images.push(id);
    }
    for child in element.children() {
        if child.is_element() {
            crate::deep_stack::on_deep_stack(|| build(arena, id, child, &[], found));
        } else if let Some(text) = child.text().filter(|_| child.is_text()) {
            arena.create(NodeData::of_kind(NodeKind::Text, text.encode_utf16().collect()), Some(id));
        }
    }
    id
}

// Painting the laid-out page — what `save_screenshot` hands back: a DISPLAY LIST of what is drawn, where, under which clip
// and matrix, in which colour and font, drawn on a 2D context's state of the engine's own (canvas_state.rs `surface`) by
// the canvas's own operations (canvas.rs, canvas_image.rs, canvas_text.rs).
//
// There is no second geometry here: the painter reads the SAME boxes every geometry query reads (the boxes the pass left
// in the arena) and the same style every `getComputedStyle` reads, so a screenshot can only ever show what the driver
// already believes. Its one extra input is where each TEXT RUN landed, which a pass that paints keeps (`Painted`, from
// walk_ops.rs `paint_rows`) — the painter cannot re-derive line breaking without repeating the pass — a form control's
// shown text among them, laid out in its box (walk.rs `control_text`).
//
// Paint order is layout's (hit_test.rs `Painting::sort`): the stacking contexts and the CSS 2.1 appendix E phases inside
// each, the SAME comparison `elementFromPoint` makes — so what a screenshot shows on top is what a click lands on, box
// for box. A box's CONTENT — its text, a replaced element's bitmap — is a layer of its own there, painted in the inline
// phase rather than with the box's background. (Hit-testing does not see TEXT: a point over a paragraph's words that
// overlap a float hits the float here and the paragraph in Chrome — it has no line geometry to ask. A box's `filter`
// and `mask` are not modelled outside an `<svg>`.)
//
// An `<svg>`'s content is one picture among those, which svg_paint.rs writes as a document and the SVG images' renderer
// rasterises — each `<foreignObject>` in it a picture of its own first, its layers painted as the page's are on a surface
// the size of what shows of it, so that the opacity, the masks and the clips of the containers it is in are of it too. The
// layers of a box of some `opacity` are one picture likewise, drawn at it.
//
// A frame's document is a display list of its own, painted by its realm (`paint_frames`) and drawn where the frame's
// content comes in its page's order, under the frame's matrix and clips — not a picture: it is as sharp in a scaled frame as
// the page around it.

use std::collections::HashMap;
use rustc_hash::FxHashMap;

use crate::canvas::Region;
use crate::canvas_path::Ring;
use crate::canvas_state::{CanvasStateHandle, Color};
use crate::dom::{NodeId, RealmArena};
use crate::hit_test::Layer;
use crate::style::StyleEngine;

// The text pieces the last pass that paints placed (walk_ops.rs `paint_rows`): `[x, y, baseline, width, justify, owner,
// placeholder, steps at, steps, rtl]` a piece — its owner the nid of the element (or generated box) it was written in, -1
// for none; `rtl` 1 where its bidi level is odd (layout.rs `TextRow`) — its text, and the pen steps of a piece drawn a
// character at a time, `[advance, step, size]` per character — then the matrix that puts it on the page, the identity
// but for a piece of a vertical writing mode, whose figures are along its line (layout.rs `text_row_matrix`).
#[derive(Default)]
pub(crate) struct Painted {
    pub(crate) rows: Vec<f64>,
    pub(crate) texts: Vec<Vec<u16>>,
    pub(crate) steps: Vec<f64>,
}
pub(crate) const ROW: usize = 16;

// The commands a display list is made of.
#[derive(Clone, PartialEq)]
enum Cmd {
    Save,
    Restore,
    // The canvas's matrix set to it.
    Matrix([f64; 6]),
    // The clip narrowed to a region of the canvas's user space.
    Clip(Region),
    // A rectangle filled in a colour (the list's `colors`).
    FillRect(usize, [f64; 4]),
    // Rings filled in a colour, by the even-odd rule or the nonzero one.
    Fill(usize, Vec<Ring>, bool),
    // An element's content drawn into the rectangle — an image's bitmap, a canvas's — where it has any.
    Image(NodeId, [f64; 4]),
    // An `<svg>`'s content (the list's `svgs`), in the canvas's own pixels.
    Svg(usize),
    // What a box of some `opacity` and what is in it draw (the list's `groups`), as one, in the canvas's own pixels.
    Group(usize),
    // The document a frame holds (the list's `frames`), inside the clips and the `save()` around it.
    Frame(usize),
    // Text drawn from its left edge in a colour and a font, right to left or not, at a point, condensed to a width where
    // one is given.
    Text { color: usize, font: Font, rtl: bool, text: String, at: [f64; 2], max: Option<f64> },
}

// An `<svg>`'s content to rasterise: its document, the pixels of the canvas it can reach (`[left, top, right, bottom]`), and
// each `<foreignObject>`'s content, with the rectangle of the canvas it is the picture of.
struct Svg {
    document: crate::svg_paint::Document,
    limit: [f64; 4],
    objects: Vec<(List, [f64; 4])>,
}

// A group of layers drawn as one at its opacity (CSS Color 4 §4: "the element (including its content) is rendered into an
// off-screen image"): its list, and the rectangle of the canvas it is the picture of, `[left, top, width, height]`.
struct Group {
    list: List,
    rect: [f64; 4],
    opacity: f64,
}

// The document a frame holds, to draw in the content box of its `container`: where, and its list, once the page around it
// is painted (`paint_frames`) — None where the frame holds none by then.
struct Frame {
    container: NodeId,
    view: View,
    // Whether the used colour scheme of its container is a dark one.
    dark: bool,
    list: Option<List>,
}

// Where a document is painted: the map from its viewport to the canvas — for a full-page paint, which undoes the root's
// own scroll, or a frame's — the canvas's size, and the part of it the paint can reach, `[left, top, right, bottom]`.
#[derive(Clone, Copy)]
struct View {
    map: [f64; 6],
    canvas: [f64; 2],
    reach: [f64; 4],
}

// A text's font as layout measured it: the face its style's text was laid out with (walk.rs `Faces::laid_out`, -1 for
// none) and its size in px.
#[derive(Clone, Copy, PartialEq)]
struct Font {
    face: i32,
    size: f64,
}

#[derive(Default)]
struct List {
    cmds: Vec<Cmd>,
    // The colours the commands name, each parsed once.
    colors: Vec<Color>,
    color_at: HashMap<String, usize>,
    svgs: Vec<Svg>,
    groups: Vec<Group>,
    frames: Vec<Frame>,
    // The clips laid down for the boxes drawn last (`Painter::clipped`), still in force: the next box under the same
    // ones draws inside them rather than lay each down again — a clip's mask is the size of the whole picture.
    open: Vec<Cmd>,
}
impl List {
    // One drawn under the matrix `map` but where a command sets another.
    fn under(map: [f64; 6]) -> List {
        List { cmds: vec![Cmd::Matrix(map)], ..List::default() }
    }
    // The clips `chain` in force for what is drawn next — those in force already where they are the same; else those
    // put back and `chain` laid down inside a `save()` of its own, nothing for none.
    fn clips(&mut self, chain: Vec<Cmd>) {
        if chain == self.open {
            return;
        }
        if !self.open.is_empty() {
            self.cmds.push(Cmd::Restore);
        }
        if !chain.is_empty() {
            self.cmds.push(Cmd::Save);
            self.cmds.extend(chain.iter().cloned());
        }
        self.open = chain;
    }

    // The list drawn on the surface `g`: each command by the canvas operation it is (a clip by its path, a rectangle by
    // `fillRect`, an element's content by `drawImage` into its rectangle, a text by `fillText`), in a handle scope of its
    // own — what a command made (a clip's mask, a source's bitmap) is garbage once it is drawn, as it was when each was an
    // op of its own. A command that throws — a clip's mask or an image's pixels too large to allocate — is left out of the
    // picture and the rest drawn, a screenshot showing what it can; a clip left out takes what it clips with it, up to the
    // `restore()` that ends it, rather than draw that unclipped.
    fn draw(&self, scope: &mut v8::PinScope<'_, '_>, g: &CanvasStateHandle) {
        let mut depth = 0usize;
        let mut skipping: Option<usize> = None;
        for cmd in &self.cmds {
            match cmd {
                Cmd::Save => depth += 1,
                Cmd::Restore => depth = depth.saturating_sub(1),
                _ => {}
            }
            if let Some(until) = skipping {
                if !matches!(cmd, Cmd::Restore) || depth >= until {
                    continue;
                }
                skipping = None;
            }
            v8::scope!(let s, &mut *scope);
            v8::tc_scope!(let tc, s);
            self.command(tc, g, cmd);
            if tc.has_terminated() {
                return;
            }
            if tc.has_caught() {
                tc.reset();
                if matches!(cmd, Cmd::Clip(_)) {
                    skipping = Some(depth);
                }
            }
        }
    }
    // …on a surface of its own, `w` × `h`: its RGBA pixels, None for one nothing drew on.
    fn pixels(&self, scope: &mut v8::PinScope<'_, '_>, w: f64, h: f64) -> Option<Vec<u8>> {
        v8::scope!(let scope, scope);
        let (_surface, g) = crate::canvas_state::surface(scope, w, h)?;
        self.draw(scope, g);
        let pixels = g.readable_bitmap(scope);
        Some(crate::canvas::bytes_read(pixels, None)?.into_owned())
    }
    fn command(&self, scope: &mut v8::PinScope<'_, '_>, g: &CanvasStateHandle, cmd: &Cmd) {
        match cmd {
            Cmd::Save => g.save(scope),
            Cmd::Restore => g.restore(scope),
            Cmd::Matrix(m) => g.set_matrix(*m),
            Cmd::Clip(region) => {
                let region = region.under(&g.state().m);
                crate::canvas::clip_to(scope, g, &region);
            }
            Cmd::FillRect(color, r) => {
                g.set_fill(scope, self.colors[*color].clone());
                crate::canvas::draw_rect(scope, g, crate::canvas::FILL_RECT, *r);
            }
            Cmd::Fill(color, rings, even_odd) => {
                g.set_fill(scope, self.colors[*color].clone());
                crate::canvas::fill_rings(scope, g, rings, *even_odd);
            }
            Cmd::Image(el, [x, y, w, h]) => {
                let source = crate::canvas_image::ImageSource::element(scope, *el);
                // (…a canvas never drawn on is transparent black: nothing to composite, and no buffer of its size made)
                if !source.blank_canvas(scope) {
                    crate::canvas_image::draw_image(scope, g, &source, [Some(0.0), Some(0.0), None, None, Some(*x), Some(*y), Some(*w), Some(*h)]);
                }
            }
            Cmd::Svg(at) => {
                let Svg { document, limit, objects } = &self.svgs[*at];
                let images = document.images.iter().map(|&el| crate::canvas_image::ImageSource::element(scope, el).png(scope)).collect::<Vec<_>>();
                let objects = objects.iter().map(|(list, [_, _, w, h])| crate::svg_paint::png([*w as u32, *h as u32], &list.pixels(scope, *w, *h)?)).collect::<Vec<_>>();
                if let Some((rect, rgba)) = crate::svg_paint::raster(document, *limit, &images, &objects) {
                    crate::canvas_image::draw_pixels(scope, g, rgba, 1.0, rect);
                }
            }
            Cmd::Group(at) => {
                let Group { list, rect, opacity } = &self.groups[*at];
                if let Some(rgba) = list.pixels(scope, rect[2], rect[3]) {
                    crate::canvas_image::draw_pixels(scope, g, rgba, *opacity, *rect);
                }
            }
            Cmd::Frame(at) => {
                if let Some(list) = &self.frames[*at].list {
                    list.draw(scope, g);
                }
            }
            // (…its characters asking for no `unicode-range` face: the pass that laid them out asked for what they use, and a
            // screenshot is no page action — it paints with what is there, as a browser's paint loads no font)
            // (…a piece in the one direction its bidi level gives it, which the canvas's own bidi pass would otherwise
            // reorder again: a right-to-left one reversed whole, its Latin letters too under an override, and a left-to-right
            // one kept in order, its Hebrew letters too — an RLO or an LRO before it says so)
            Cmd::Text { color, font, rtl, text, at, max } => {
                g.set_fill(scope, self.colors[*color].clone());
                let setting = |_: &mut v8::PinScope<'_, '_>| crate::canvas_text::Setting::painted(font.face, font.size, *rtl);
                let text = if *rtl {
                    std::borrow::Cow::Owned(format!("\u{202E}{text}"))
                } else if text.chars().any(crate::bidi::rtl_char) {
                    std::borrow::Cow::Owned(format!("\u{202D}{text}"))
                } else {
                    std::borrow::Cow::Borrowed(text.as_str())
                };
                crate::font::probing(|| crate::canvas_text::draw_text(scope, g, crate::canvas_state::FILL, &text, *at, *max, setting));
            }
        }
    }
}

// JavaScript's `parseFloat`: the longest decimal number at the start of `s` (after its leading whitespace), NaN for none
// — what the computed lengths below were read with, their unit left behind.
fn parse_float(s: &str) -> f64 {
    let s = s.trim_start();
    let bytes = s.as_bytes();
    let mut end = 0;
    let mut longest = None;
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        end = 1;
    }
    if s[end..].starts_with("Infinity") {
        return s[..end + 8].parse().unwrap_or(f64::NAN);
    }
    let mut digits = false;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
        digits = true;
        longest = Some(end);
    }
    if end < bytes.len() && bytes[end] == b'.' {
        end += 1;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
            digits = true;
            longest = Some(end);
        }
    }
    if digits && end < bytes.len() && matches!(bytes[end], b'e' | b'E') {
        let mut e = end + 1;
        if matches!(bytes.get(e), Some(b'+' | b'-')) {
            e += 1;
        }
        let start = e;
        while e < bytes.len() && bytes[e].is_ascii_digit() {
            e += 1;
        }
        if e > start {
            longest = Some(e);
        }
    }
    longest.and_then(|n| s[..n].parse().ok()).unwrap_or(f64::NAN)
}

// Where a piece's style comes from: the element it was written in — or that element's `::before` / `::after` / `::marker`
// box — and for a control's placeholder the element whose `::placeholder` it is drawn in.
#[derive(Clone, Copy)]
struct Owner {
    // The node whose box it paints with first: the element, or the generated box.
    node: NodeId,
    // …the element, and the pseudo-element its values are read off (`before`, `after`, `marker`, `placeholder`).
    element: NodeId,
    pseudo: Option<&'static str>,
}

// What of a piece placed a character at a time is drawn at once: a character with the marks on it, or the letters of a
// vertical line that lie on their side — from its left edge, in its advance, `joins` where no spacing follows it.
struct Glyphs {
    text: String,
    at: f64,
    advance: f64,
    upright: bool,
    joins: bool,
}

struct Painter<'a> {
    arena: &'a RealmArena,
    engine: &'a mut StyleEngine,
    now: f64,
    view: View,
    list: List,
    // What is skipped (`Skipped`): laid out, and painted not at all.
    skipped: crate::rendered::Skipped,
    cid: i32,
    root: Option<NodeId>,
    // The element whose background the canvas took (`paint_root`), which paints none itself.
    propagated: Option<NodeId>,
    // The nearest box of some `opacity` each box asked about is, or is in (`Painter::faded_by`).
    faded: FxHashMap<NodeId, Option<NodeId>>,
}

impl Painter<'_> {
    fn value(&mut self, id: NodeId, name: &str, pseudo: Option<&str>) -> Option<String> {
        self.engine.value(self.arena, id, name, pseudo, self.now)
    }
    // A computed colour's place in the list's colours, parsed the first time it is named — none for one that does not
    // parse, which draws nothing.
    fn color(&mut self, text: &str) -> Option<usize> {
        if let Some(&at) = self.list.color_at.get(text) {
            return Some(at);
        }
        let color = crate::style::parse_color(Some(&*self.engine), self.arena, text, "black").map(Color::of)?;
        self.list.colors.push(color);
        self.list.color_at.insert(text.to_owned(), self.list.colors.len() - 1);
        Some(self.list.colors.len() - 1)
    }
    // A colour the canvas can take, or None for "paint nothing". `transparent` and a zero alpha are the same answer, and
    // both are the common case for a background — most boxes paint none.
    fn paint_color(&mut self, el: NodeId, name: &str, pseudo: Option<&str>) -> Option<String> {
        let raw = self.value(el, name, pseudo)?;
        let v = raw.trim();
        if v.is_empty() || v == "transparent" || v == "none" {
            return None;
        }
        if v.eq_ignore_ascii_case("currentcolor") {
            // (…a keyword the canvas cannot take)
            let color = self.value(el, "color", pseudo)?;
            return opaque(color);
        }
        opaque(v.to_owned())
    }
    // Whether what `el` (or its pseudo-element) draws shows: a `visibility: hidden` or `collapse` box is laid out and draws
    // nothing — its descendants, inheriting it, likewise unless one is `visible` again (CSS 2 §11.2).
    fn visible(&mut self, el: NodeId, pseudo: Option<&str>) -> bool {
        self.value(el, "visibility", pseudo).is_none_or(|v| v == "visible")
    }
    // The COMPUTED `color`, which is what text is painted in.
    fn text_color(&mut self, owner: Owner) -> String {
        self.value(owner.element, "color", owner.pseudo).unwrap_or_else(|| "rgb(0, 0, 0)".to_owned())
    }
    // The font a piece is drawn in — its element's, or its pseudo-element's — from the same computed values layout
    // measured it with, so the glyphs drawn are the glyphs that were measured, in the face that measured them, setting
    // the capitals it measured (`walk::Face::setting`). None for a font of no size, which draws nothing.
    fn font(&mut self, owner: Owner) -> Option<Font> {
        let style = self.engine.computed_style(self.arena, owner.element, owner.pseudo, self.now)?;
        let f = style.get_font();
        let size = f64::from(f.font_size.computed_size().px());
        if !(size > 0.0) {
            return None;
        }
        let face = self.arena.faces.with(|faces| faces.laid_out(&crate::walk::face_key(f))).map_or(-1, |face| face.setting(f).handle);
        Some(Font { face, size })
    }
    // A border side's width: 0 for none — whatever its colour, which decides only whether it shows.
    fn border_width(&mut self, el: NodeId, side: &str) -> f64 {
        let style = self.value(el, &format!("border-{side}-style"), None).unwrap_or_else(|| "none".to_owned());
        let style = style.trim().to_ascii_lowercase();
        if style == "none" || style == "hidden" {
            return 0.0;
        }
        let width = self.value(el, &format!("border-{side}-width"), None).map_or(f64::NAN, |v| parse_float(&v));
        if width > 0.0 { width } else { 0.0 }
    }
    // …and the side as it paints: its width and colour, None where it paints none.
    fn border(&mut self, el: NodeId, side: &str) -> Option<(f64, String)> {
        let width = self.border_width(el, side);
        if width == 0.0 {
            return None;
        }
        // (…a transparent one paints nothing; one with no colour of its own the text's)
        let color = match self.value(el, &format!("border-{side}-color"), None) {
            Some(_) => self.paint_color(el, &format!("border-{side}-color"), None)?,
            None => self.value(el, "color", None).unwrap_or_else(|| "rgb(0, 0, 0)".to_owned()),
        };
        Some((width, color))
    }
    // The border box's own borders and padding, which is what separates it from the content box: [top, right, bottom,
    // left].
    fn content_inset(&mut self, el: NodeId) -> [f64; 4] {
        let mut out = [0.0; 4];
        for (k, side) in SIDES.iter().enumerate() {
            let border = self.border_width(el, side);
            let pad = self.value(el, &format!("padding-{side}"), None).map_or(f64::NAN, |v| parse_float(&v));
            out[k] = border + if pad.is_nan() { 0.0 } else { pad };
        }
        out
    }

    // The canvas put under `m`, a map of the viewport the boxes are in: an ABSOLUTE set rather than a multiply, so that a
    // clip and the box it clips can each be laid down under their own matrix inside one `save()`.
    fn under(&self, m: Option<&[f64; 6]>) -> Cmd {
        Cmd::Matrix(m.map_or(self.view.map, |m| affine_product(&self.view.map, m)))
    }
    // An element's ancestor clips laid down — or kept, where the boxes drawn last were under the same ones (`List::clips`)
    // — and `draw` run. The clip chain is walked per box rather than tracked as a stack — which means the painter cannot
    // get out of step with a subtree it skipped. Each clip goes down under ITS OWN clipper's matrix, and only then is the
    // canvas set to the matrix the element itself draws under: a rotated clipper clips to its true quad rather than to its
    // bounding box. `content`: what is drawn is the element's CONTENT, which its own overflow clips too. Over those, what the
    // `clip` and `clip-path` of the element and of its groups leave of it (clip_path.rs `group_regions`) — the region
    // the hit test leaves it too.
    fn clipped(&mut self, el: NodeId, m: Option<[f64; 6]>, content: bool, draw: impl FnOnce(&mut Self)) {
        let boxes = crate::geometry::clip_boxes(self.arena, el, content);
        // …and the element's own PROJECTED QUAD where its map is one a canvas cannot draw: the affine the painter falls
        // back to carries three of the four corners and puts the fourth at `p1 + p2 - p0`, a parallelogram where the
        // truth is a trapezoid. Clipping to the real quad keeps the ink inside the shape.
        let quad = crate::geometry::paint_quad(self.arena, el);
        // (…a `<clipPath>`'s content styled as the hit test styles it: `with_instance_styles`)
        let arena = self.arena;
        let regions = crate::svg_geometry::with_instance_styles(self.engine, || crate::clip_path::group_regions(arena, el));
        let mut chain = Vec::new();
        for b in &boxes {
            chain.push(self.under(Some(&b.m)));
            // (…the curve of its padding edge where its corners are rounded: CSS Backgrounds 3 §4.3, as the hit test's)
            let rounded = b.both.then(|| crate::clip_path::rounded_edges(self.arena, b.clipper)).flatten();
            let region = rounded.map_or_else(|| rect_region(b.rect), |(_, padding)| Region::Fill(padding, false));
            chain.push(Cmd::Clip(region));
        }
        for (clipper, region) in regions {
            let cm = crate::geometry::paint_transform(self.arena, clipper).flatten();
            chain.push(self.under(cm.as_ref()));
            chain.push(Cmd::Clip(region));
        }
        if let Some(q) = quad {
            // (…already in viewport coordinates)
            chain.push(self.under(None));
            chain.push(Cmd::Clip(Region::Fill(vec![q.chunks_exact(2).map(|p| (p[0], p[1])).collect()], false)));
        }
        // (…the matrix the element draws under set inside them — or, under none, inside a `save()` of its own)
        let clipped = !chain.is_empty();
        self.list.clips(chain);
        if !clipped && m.is_none() {
            return draw(self);
        }
        if !clipped {
            self.list.cmds.push(Cmd::Save);
        }
        let under = self.under(m.as_ref());
        self.list.cmds.push(under);
        draw(self);
        if !clipped {
            self.list.cmds.push(Cmd::Restore);
        }
    }

    // Where a box paints in the frame: its rectangle as layout placed it, and the transform the canvas draws it under —
    // or None for a box that paints nothing here. The box is drawn UNDER the element's transform, so the box, its
    // borders and its bitmap all move together and a rotation comes out as the quad it is.
    fn box_frame(&self, el: NodeId) -> Option<([f64; 4], Option<[f64; 6]>)> {
        let r = crate::rendered::has_own_box(self.arena, el).then(|| crate::geometry::laid_out_box(self.arena, el)).flatten()?;
        if r[2] <= 0.0 || r[3] <= 0.0 {
            return None;
        }
        let m = match crate::geometry::paint_transform(self.arena, el) {
            None => None,
            // (…a transform the painter cannot express at all)
            Some(None) => return None,
            Some(Some(m)) if singular(&m) => return None,
            Some(Some(m)) => Some(m),
        };
        // …and the off-frame test asks about the box the transform PUTS there: a `translate` can bring a box on screen
        // from far outside it, and can carry one off.
        (!self.off_frame(self.bounds(r, m.unwrap_or(IDENTITY)))).then_some((r, m))
    }
    // The rectangle of the canvas around `r` under the matrix `m`.
    fn bounds(&self, r: [f64; 4], m: [f64; 6]) -> [f64; 4] {
        transformed_bounds(&affine_product(&self.view.map, &m), r)
    }
    // Whether the rectangle of the canvas is wholly outside what the paint can reach.
    fn off_frame(&self, [x, y, w, h]: [f64; 4]) -> bool {
        let [left, top, right, bottom] = self.view.reach;
        x > right || y > bottom || x + w < left || y + h < top
    }

    // What is under the canvas's background: an opaque `Canvas` of the root's colour scheme. A frame's document has none:
    // what is behind the frame shows through — but in a container of another colour scheme (CSS Color Adjustment 1 §2.4:
    // "to ensure that the content remains legible"), an about:blank's aside (Chrome's and Firefox's initial one).
    fn paint_canvas(&mut self, framed: Option<bool>) {
        let dark = self.root.and_then(|root| crate::style::primary_style(self.arena, root)).is_some_and(|s| dark_scheme(&s));
        let blank = self.arena.location.href() == "about:blank";
        if framed.is_none_or(|behind| self.root.is_some() && !blank && behind != dark) {
            self.fill_canvas(CANVAS[usize::from(dark)]);
        }
    }
    fn fill_canvas(&mut self, color: &str) {
        let Some(c) = self.color(color) else { return };
        let [left, top, right, bottom] = self.view.reach;
        self.list.cmds.extend([Cmd::Matrix(IDENTITY), Cmd::FillRect(c, [left, top, right - left, bottom - top]), Cmd::Matrix(self.view.map)]);
    }
    // The root's box: the canvas's background — the root's own, or, where it has none, the body's, whose box then paints none
    // (CSS Backgrounds 3 §2.11.2) — which is in the root's group ("The canvas background is painted into the root element
    // group, and any filter, clip-path, mask and opacity for the root element is then applied": Compositing 1 §8.3; Chrome
    // fades it, Firefox does not), and the root's borders.
    fn paint_root(&mut self, root: NodeId) {
        let arena = self.arena;
        let body = arena.realm_document(self.cid).and_then(|doc| arena.body_element(doc));
        for el in [Some(root), body].into_iter().flatten() {
            if let Some(background) = crate::geometry::laid_out_box(arena, el).and_then(|_| self.paint_color(el, "background-color", None)) {
                self.fill_canvas(&background);
                self.propagated = Some(el);
                break;
            }
        }
        self.paint_box(root);
    }

    // One box: its background and its borders — four rectangles, which is what a solid border IS — or, where a
    // `border-radius` rounds its corners, its background inside the curve of its border edge and its borders between
    // that and the curve of its padding edge (CSS Backgrounds 3 §4.3, §4.4). (A dashed or dotted one is painted solid
    // for now.)
    fn paint_box(&mut self, el: NodeId) {
        if !self.visible(el, None) || self.skipped.node(self.arena, el) {
            return;
        }
        let Some((r, m)) = self.box_frame(el) else { return };
        let [x, y, ..] = r;
        let rounded = crate::clip_path::rounded_edges(self.arena, el);
        self.clipped(el, m, false, |p| {
            let background = if p.propagated == Some(el) { None } else { p.paint_color(el, "background-color", None).and_then(|bg| p.color(&bg)) };
            // (…each side of some width, and the colour it paints in — none for a transparent one, which still has its
            // part of the ring)
            let sides: Vec<_> = SIDES
                .iter()
                .filter_map(|&side| {
                    let w = p.border_width(el, side);
                    (w > 0.0).then(|| (side, w, p.border(el, side).and_then(|(_, color)| p.color(&color))))
                })
                .collect();
            let Some((border, padding)) = rounded else {
                if let Some(c) = background {
                    p.list.cmds.push(Cmd::FillRect(c, [x, y, r[2], r[3]]));
                }
                for (side, w, c) in sides.into_iter().filter_map(|(side, w, c)| Some((side, w, c?))) {
                    let rect = match side {
                        "top" => [x, y, r[2], w],
                        "bottom" => [x, y + r[3] - w, r[2], w],
                        "left" => [x, y, w, r[3]],
                        _ => [x + r[2] - w, y, w, r[3]],
                    };
                    p.list.cmds.push(Cmd::FillRect(c, rect));
                }
                return;
            };
            if let Some(c) = background {
                p.list.cmds.push(Cmd::Fill(c, border.clone(), false));
            }
            let ring: Vec<Ring> = border.into_iter().chain(padding).collect();
            match &sides[..] {
                [] => {}
                // (…one colour all round: the ring between the curves, filled at once)
                [(_, _, Some(c)), rest @ ..] if rest.iter().all(|s| s.2 == Some(*c)) => p.list.cmds.push(Cmd::Fill(*c, ring, true)),
                // (…else each painted side's part of it: where the side is nearer than every other of some width, in
                // units of each one's width — the line between two meeting at a corner runs from the corner of the
                // border edge to that of the padding edge, as §4.4 has a colour transition do)
                _ => {
                    let width = |side: &str| sides.iter().find(|s| s.0 == side).map_or(0.0, |s| s.1);
                    let near = |side: &str| -> [f64; 3] {
                        let w = width(side);
                        match side {
                            "top" => [0.0, 1.0 / w, -y / w],
                            "right" => [-1.0 / w, 0.0, (x + r[2]) / w],
                            "bottom" => [0.0, -1.0 / w, (y + r[3]) / w],
                            _ => [1.0 / w, 0.0, -x / w],
                        }
                    };
                    for (side, c) in sides.iter().filter_map(|&(side, _, c)| Some((side, c?))) {
                        let [a, b, k] = near(side);
                        let mut part = vec![(x, y), (x + r[2], y), (x + r[2], y + r[3]), (x, y + r[3])];
                        for &(other, _, _) in sides.iter().filter(|s| s.0 != side) {
                            let [oa, ob, ok] = near(other);
                            part = half_plane(&part, [a - oa, b - ob, k - ok]);
                        }
                        p.list.cmds.push(Cmd::Save);
                        p.list.cmds.push(Cmd::Clip(Region::Fill(vec![part], false)));
                        p.list.cmds.push(Cmd::Fill(c, ring.clone(), true));
                        p.list.cmds.push(Cmd::Restore);
                    }
                }
            }
        });
    }

    // A top layer element's `::backdrop`: its background over the whole viewport — the UA sheet's `inset: 0`, as the
    // hit test takes it; a backdrop's own sizes and borders are not modelled.
    fn paint_backdrop(&mut self, el: NodeId) {
        const PSEUDO: Option<&str> = Some("backdrop");
        if !self.visible(el, PSEUDO) || self.value(el, "display", PSEUDO).is_none_or(|d| d == "none") {
            return;
        }
        let Some(background) = self.paint_color(el, "background-color", PSEUDO) else { return };
        let opacity = self.engine.computed_style(self.arena, el, PSEUDO, self.now).map_or(1.0, |s| f64::from(s.get_effects().opacity));
        let [w, h] = self.arena.viewport;
        let rect = [0.0, 0.0, w, h];
        let fill = |p: &mut Self| {
            if let Some(c) = p.color(&background) {
                p.list.cmds.push(Cmd::FillRect(c, rect));
            }
        };
        if opacity < 1.0 {
            self.group(opacity, self.bounds(rect, IDENTITY), fill);
        } else {
            self.list.clips(Vec::new());
            fill(self);
        }
    }

    // A replaced element's bitmap, which fills its CONTENT box — the border box less its own borders and padding, where
    // layout sized it to sit: an image's decoded one, a canvas's context's, what a video represents — its poster frame,
    // or its video's frame (the first: the one frame of its resource decoded, which `drawImage` draws too) — the command
    // names the element, and draws nothing where it has none.
    fn paint_bitmap(&mut self, el: NodeId) {
        if !self.visible(el, None) || self.skipped.contents_of(self.arena, el) {
            return;
        }
        let Some((r, m)) = self.box_frame(el) else { return };
        let [x, y, ..] = r;
        self.clipped(el, m, true, |p| {
            let [top, right, bottom, left] = p.content_inset(el);
            let (cw, ch) = (r[2] - left - right, r[3] - top - bottom);
            if cw > 0.0 && ch > 0.0 {
                let [dx, dy, dw, dh] = p.object_rect(el, cw, ch);
                // (…clipped to the content box where it overflows it — `cover`, `none` — or that has rounded corners)
                let overflows = dx < 0.0 || dy < 0.0 || dx + dw > cw || dy + dh > ch;
                let rounded = crate::clip_path::rounded_content(p.arena, el).map(|rings| Region::Fill(rings, false));
                let clip = rounded.or_else(|| overflows.then(|| rect_region([x + left, y + top, cw, ch])));
                let image = Cmd::Image(el, [x + left + dx, y + top + dy, dw, dh]);
                match clip {
                    Some(clip) => p.list.cmds.extend([Cmd::Save, Cmd::Clip(clip), image, Cmd::Restore]),
                    None => p.list.cmds.push(image),
                }
            }
        });
    }
    // Where a replaced element's content is drawn in its `cw` x `ch` content box (CSS Images 3 §5.5, §5.6), `[x, y, w,
    // h]` from the box's corner: its natural size fitted as `object-fit` says — `fill` the box, `contain` and `cover`
    // keeping the ratio, `none` its own size, `scale-down` the smaller of those two — and placed by `object-position`.
    // An image's natural size its decoded one's, a canvas's its bitmap's, a video's its frame's; any other's the box's.
    fn object_rect(&mut self, el: NodeId, cw: f64, ch: f64) -> [f64; 4] {
        let Some(node) = self.arena.get(el) else { return [0.0, 0.0, cw, ch] };
        let natural = match node.rendering_tag() {
            "img" | "input" => node.natural_size.map(|n| n.concrete()),
            "video" => match self.arena.poster_frame(el).filter(|_| self.arena.video_shows_poster(el)) {
                Some(poster) => Some([poster.width, poster.height]),
                None => self.arena.video_source_facts(el).0,
            }
            .map(|[w, h]| (f64::from(w), f64::from(h))),
            "canvas" => {
                let dim = |name: &str, default: f64| node.get_attr(name).and_then(crate::validity::parse_non_negative).map_or(default, |n| n as f64);
                Some((dim("width", 300.0), dim("height", 150.0)))
            }
            _ => None,
        };
        let fit = self.value(el, "object-fit", None).unwrap_or_default();
        let Some((nw, nh)) = natural.filter(|&(w, h)| w > 0.0 && h > 0.0 && fit != "fill" && !fit.is_empty()) else { return [0.0, 0.0, cw, ch] };
        let contain = (cw / nw).min(ch / nh);
        let scale = match fit.as_str() {
            "contain" => contain,
            "cover" => (cw / nw).max(ch / nh),
            "none" => 1.0,
            "scale-down" => contain.min(1.0),
            _ => return [0.0, 0.0, cw, ch],
        };
        let (dw, dh) = (nw * scale, nh * scale);
        // (…`object-position`, as computed: each axis a percentage of the room left and a length — `calc(100% - 10px)` for
        // `right 10px`)
        let position = self.value(el, "object-position", None).unwrap_or_else(|| "50% 50%".to_owned());
        let axes = position_axes(&position);
        let at = |k: usize, room: f64| axes.get(k).map_or(room / 2.0, |&(frac, px)| room * frac + px);
        [at(0, cw - dw), at(1, ch - dh), dw, dh]
    }

    // An `<svg>`'s content, clipped to its content box unless its `overflow` is visible — one whose shapes reach past the
    // frame's edge from a box outside it among what shows.
    fn paint_svg(&mut self, page: &Page<'_>, el: NodeId) {
        if self.skipped.contents_of(self.arena, el) {
            return;
        }
        let arena = self.arena;
        let Some(SvgFrame { content, map, clips, filtered, bounds }) = self.svg_frame(el) else { return };
        if bounds.is_some_and(|b| self.off_frame(b)) {
            return;
        }
        let upright = map[..4] == [1.0, 0.0, 0.0, 1.0];
        let map = if upright { snapped(&map, content).0 } else { map };
        let limit = bounds.filter(|_| clips).map_or(self.view.reach, |b| overlap(self.view.reach, whole_pixels(b)));
        let mut objects = Vec::new();
        let mut at = crate::svg_paint::Objects::default();
        if arena.foreign_laid {
            for object in crate::svg_geometry::foreign_objects(arena, el) {
                if let Some((list, rect)) = page.inside.get(&object).and_then(|layers| self.paint_object(page, object, layers)) {
                    at.insert(object, (objects.len(), rect));
                    objects.push((list, rect));
                }
            }
        }
        // (…clipped by its document where its content box is not what `limit` is)
        let inside = clips && (filtered || map[1] != 0.0 || map[2] != 0.0);
        let Some(document) = crate::svg_paint::document(arena, self.engine, el, map, self.view.canvas, inside, &at) else { return };
        // (…its pixels the canvas's: no matrix of its own — nor its overflow's clip, but for its corners, where `limit` is
        // the clip's on whole pixels)
        let rounded = !upright || crate::clip_path::rounded_edges(arena, el).is_some();
        self.clipped(el, None, !filtered && rounded, |p| {
            p.list.cmds.push(Cmd::Svg(p.list.svgs.len()));
            p.list.svgs.push(Svg { document, limit, objects });
        });
    }
    // …where that is drawn: None for one of no size, or that the painter cannot express the transform of.
    fn svg_frame(&self, el: NodeId) -> Option<SvgFrame> {
        let arena = self.arena;
        let content = crate::svg_geometry::content_box(arena, el).filter(|b| b[2] > 0.0 && b[3] > 0.0)?;
        let m = crate::geometry::paint_transform(arena, el).unwrap_or(Some(IDENTITY)).filter(|m| !singular(m))?;
        let map = affine_product(&self.view.map, &m);
        let style = crate::style::primary_style(arena, el);
        let clips = style.as_ref().is_none_or(|s| s.get_box().overflow_x != style::computed_values::overflow_x::T::Visible);
        let filtered = style.is_some_and(|s| !s.get_effects().filter.0.is_empty());
        let bounds = if filtered {
            None
        } else if clips {
            Some(if map[..4] == [1.0, 0.0, 0.0, 1.0] { snapped(&map, content).1 } else { transformed_bounds(&map, content) })
        } else {
            let drawn = crate::svg_geometry::with_instance_styles(self.engine, || crate::svg_geometry::content_rect(arena, el));
            drawn.map(|r| self.bounds(r, IDENTITY))
        };
        Some(SvgFrame { content, map, clips, filtered, bounds })
    }
    // The content of the `<foreignObject>` `el`, its `layers` in order, painted as a list of its own for the rectangle of
    // the canvas it shows in: its box, or, with a visible `overflow`, all it reaches. None where that is out of the frame.
    fn paint_object(&mut self, page: &Page<'_>, el: NodeId, layers: &[usize]) -> Option<(List, [f64; 4])> {
        let clips = crate::style::primary_style(self.arena, el).is_none_or(|s| s.get_box().overflow_x != style::computed_values::overflow_x::T::Visible);
        let reach = if clips {
            let r = crate::geometry::laid_out_box(self.arena, el)?;
            self.bounds(r, crate::geometry::paint_transform(self.arena, el).unwrap_or(Some(IDENTITY))?)
        } else {
            self.reached(page, layers)?
        };
        self.apart(reach, |p| p.paint_layers(page, layers))
    }
    // The rectangle of the canvas around all that `layers` can ink: None for nothing.
    fn reached(&mut self, page: &Page<'_>, layers: &[usize]) -> Option<[f64; 4]> {
        let everywhere = {
            let [left, top, right, bottom] = self.view.reach;
            [left, top, right - left, bottom - top]
        };
        let mut reach: Option<[f64; 4]> = None;
        let mut reaches = |b: [f64; 4]| reach = Some(reach.map_or(b, |r| around(r, b)));
        for &i in layers {
            let (Layer::Box(el) | Layer::Content(el)) = page.layers[i] else { continue };
            if self.root == Some(el) {
                reaches(everywhere);
            }
            if let Some(m) = crate::geometry::paint_transform(self.arena, el).unwrap_or(Some(IDENTITY)) {
                crate::geometry::laid_out_box(self.arena, el).map(|r| self.bounds(r, m)).into_iter().for_each(&mut reaches);
            }
            let Some(content) = page.contents.get(&el).filter(|_| matches!(page.layers[i], Layer::Content(_))) else { continue };
            for &(row, owner) in &content.rows {
                if let Some((band, m)) = self.run_frame(page.painted, row, owner, el) {
                    reaches(self.bounds(inked(band), m));
                }
            }
            if let (Some(Replaced::Svg), Some(frame)) = (content.replaced, self.svg_frame(el)) {
                reaches(frame.bounds.unwrap_or(everywhere));
            }
        }
        reach
    }
    // What `paint` paints as a list of its own, for a surface the size of what of the rectangle `reach` of the canvas the
    // paint can reach: with it that rectangle, in whole pixels — None for one of nothing.
    fn apart(&mut self, reach: [f64; 4], paint: impl FnOnce(&mut Self)) -> Option<(List, [f64; 4])> {
        let [left, top, right, bottom] = overlap(self.view.reach, whole_pixels(reach));
        let (width, height) = (right - left, bottom - top);
        if !(width > 0.0 && height > 0.0) {
            return None;
        }
        let map = affine_product(&[1.0, 0.0, 0.0, 1.0, -left, -top], &self.view.map);
        let outer = std::mem::replace(&mut self.view, View { map, canvas: [width, height], reach: [0.0, 0.0, width, height] });
        let list = std::mem::replace(&mut self.list, List::under(map));
        paint(self);
        self.view = outer;
        Some((std::mem::replace(&mut self.list, list), [left, top, width, height]))
    }
    // The document a frame holds, in its content box — its viewport — under the frame's own matrix and clips, inside the
    // curve of its content edge (CSS Backgrounds 3 §4.3): a list of its own, which the frame's realm paints once this one
    // has (`paint_frames`).
    fn paint_frame(&mut self, el: NodeId) {
        if !self.visible(el, None) || self.skipped.contents_of(self.arena, el) {
            return;
        }
        let (Some((_, m)), Some([x, y, w, h])) = (self.box_frame(el), crate::geometry::frame_viewport(self.arena, el)) else { return };
        let to_canvas = affine_product(&self.view.map, &m.unwrap_or(IDENTITY));
        // (…an upright one's on whole pixels, as an `<svg>`'s: a centred frame no wider and its lines no softer than another)
        let upright = to_canvas[..4] == [1.0, 0.0, 0.0, 1.0];
        let (to_canvas, bounds) = if upright { snapped(&to_canvas, [x, y, w, h]) } else { (to_canvas, transformed_bounds(&to_canvas, [x, y, w, h])) };
        let reach = overlap(self.view.reach, whole_pixels(bounds));
        if !(reach[2] > reach[0] && reach[3] > reach[1]) {
            return;
        }
        let map = affine_product(&to_canvas, &[1.0, 0.0, 0.0, 1.0, x, y]);
        let (under, edge) = match crate::clip_path::rounded_content(self.arena, el) {
            Some(rings) => (to_canvas, Region::Fill(rings, false)),
            None if upright => (IDENTITY, rect_region(bounds)),
            None => (to_canvas, rect_region([x, y, w, h])),
        };
        self.clipped(el, m, true, |p| {
            p.list.cmds.extend([Cmd::Save, Cmd::Matrix(under), Cmd::Clip(edge), Cmd::Matrix(map), Cmd::Frame(p.list.frames.len()), Cmd::Restore]);
            let dark = crate::style::primary_style(p.arena, el).is_some_and(|s| dark_scheme(&s));
            p.list.frames.push(Frame { container: el, view: View { map, canvas: p.view.canvas, reach }, dark, list: None });
        });
    }
    // The page's layers `order` names, in it: those of a box of some `opacity` — each a run of them, as such a box is a
    // stacking context — as a group.
    fn paint_layers(&mut self, page: &Page<'_>, order: &[usize]) {
        let groups: Vec<Vec<NodeId>> = order.iter().map(|&i| self.groups_of(page.layers[i])).collect();
        self.paint_grouped(page, order, &groups, 0);
        self.list.clips(Vec::new());
    }
    // …each of the layers in the `groups` named for it, outermost first, the first `depth` of them being painted.
    fn paint_grouped(&mut self, page: &Page<'_>, order: &[usize], groups: &[Vec<NodeId>], depth: usize) {
        let mut at = 0;
        while at < order.len() {
            let group = groups[at].get(depth);
            let run = groups[at..].iter().take_while(|g| g.get(depth) == group).count();
            let (layers, groups) = (&order[at..at + run], &groups[at..at + run]);
            at += run;
            let Some(&el) = group else {
                self.paint_each(page, layers);
                continue;
            };
            if let Some(reach) = self.reached(page, layers) {
                self.group(opacity(self.arena, el), reach, |p| p.paint_grouped(page, layers, groups, depth + 1));
            }
        }
    }
    // What `paint` paints in the rectangle `reach` of the canvas, as one picture drawn at `opacity`.
    fn group(&mut self, opacity: f64, reach: [f64; 4], paint: impl FnOnce(&mut Self)) {
        if opacity <= 0.0 {
            return;
        }
        let made = self.apart(reach, |p| {
            paint(p);
            p.list.clips(Vec::new());
        });
        if let Some((list, rect)) = made {
            self.list.clips(Vec::new());
            self.list.cmds.push(Cmd::Group(self.list.groups.len()));
            self.list.groups.push(Group { list, rect, opacity });
        }
    }
    // The boxes of some `opacity` a layer is of, or in, outermost first.
    fn groups_of(&mut self, layer: Layer) -> Vec<NodeId> {
        let (Layer::Box(el) | Layer::Content(el)) = layer else { return Vec::new() };
        let mut out = Vec::new();
        let mut at = Some(el);
        while let Some(group) = at.and_then(|el| self.faded_by(el)) {
            out.push(group);
            at = crate::geometry::render_parent(self.arena, group);
        }
        out.reverse();
        out
    }
    // The nearest of `el` and the boxes it is in of some `opacity` — inside a `<foreignObject>`, whose own is its `<svg>`'s
    // picture's to draw, as are those around it.
    fn faded_by(&mut self, el: NodeId) -> Option<NodeId> {
        let arena = self.arena;
        let mut path = Vec::new();
        let mut at = Some(el);
        let found = loop {
            let Some(id) = at.filter(|&id| !arena.get(id).is_some_and(crate::svg_geometry::is_foreign_object)) else { break None };
            if let Some(&known) = self.faded.get(&id) {
                break known;
            }
            if opacity(arena, id) < 1.0 && crate::geometry::laid_out_box(arena, id).is_some() {
                self.faded.insert(id, Some(id));
                break Some(id);
            }
            path.push(id);
            at = crate::geometry::render_parent(arena, id);
        };
        self.faded.extend(path.into_iter().map(|id| (id, found)));
        found
    }
    fn paint_each(&mut self, page: &Page<'_>, order: &[usize]) {
        for &i in order {
            let el = match page.layers[i] {
                Layer::Box(el) => {
                    if self.root == Some(el) {
                        self.paint_root(el);
                    } else {
                        self.paint_box(el);
                    }
                    continue;
                }
                Layer::Backdrop(el) => {
                    self.paint_backdrop(el);
                    continue;
                }
                Layer::Content(el) => el,
            };
            let Some(c) = page.contents.get(&el) else { continue };
            match c.replaced {
                Some(Replaced::Bitmap) => self.paint_bitmap(el),
                Some(Replaced::Svg) => self.paint_svg(page, el),
                Some(Replaced::Frame) => self.paint_frame(el),
                None => {}
            }
            for &(row, owner) in &c.rows {
                self.paint_run(page.painted, row, owner, el);
            }
        }
    }

    // One text piece of `box_owner`'s, in its owner's font and colour, where the flow put it.
    fn paint_run(&mut self, painted: &Painted, row: usize, owner: Owner, box_owner: NodeId) {
        if !self.visible(owner.element, owner.pseudo) {
            return;
        }
        // (…a generated box's text skipped where the box is; an element's own text where it skips its contents too)
        let skipped = if owner.node != owner.element {
            self.skipped.node(self.arena, owner.node)
        } else {
            self.skipped.contents_of(self.arena, owner.element)
        };
        if skipped {
            return;
        }
        let Some((band, m)) = self.run_frame(painted, row, owner, box_owner) else { return };
        let bounds = self.bounds(inked(band), m);
        if self.off_frame(bounds) {
            return;
        }
        // (…a placeholder's own opacity, which is no box's: `groups_of`)
        let placeholder = owner.pseudo.filter(|&pseudo| pseudo == "placeholder").and_then(|_| self.engine.computed_style(self.arena, owner.element, owner.pseudo, self.now));
        match placeholder.map(|s| f64::from(s.get_effects().opacity)).filter(|&o| o < 1.0) {
            Some(opacity) => self.group(opacity, bounds, |p| p.paint_piece(painted, row, owner, box_owner, band, m)),
            None => self.paint_piece(painted, row, owner, box_owner, band, m),
        }
    }
    // …the piece whose `run_frame` is `band` under `m`.
    fn paint_piece(&mut self, painted: &Painted, row: usize, owner: Owner, box_owner: NodeId, band: [f64; 4], m: [f64; 6]) {
        let r = &painted.rows[row * ROW..][..ROW];
        let (x, y, width) = (band[0], band[1] + band[3] / 2.0, r[3]);
        let text = String::from_utf16_lossy(&painted.texts[row]);
        let steps = (r[8] > 0.0).then(|| &painted.steps[r[7] as usize..r[7] as usize + 3 * r[8] as usize]);
        let upright = steps.map_or_else(Vec::new, |_| self.upright(owner, &text));
        self.clipped(box_owner, (m != IDENTITY).then_some(m), true, |p| {
            let color = p.text_color(owner);
            let Some(color) = p.color(&color) else { return };
            let Some(font) = p.font(owner) else { return };
            // The piece's text in the direction its bidi level gives it (the line put the pieces themselves in visual order),
            // drawn from its left edge whichever that is.
            let rtl = r[9] != 0.0;
            // A piece the flow placed a character at a time — spaced, justified, tabbed, or split across faces — is
            // drawn the same way, each glyph at the pen step native measured it by, so it lands where the box says it
            // does: from its right edge leftwards where it reads right to left.
            if let Some(steps) = steps {
                let mut pen = if rtl { x + width } else { x };
                let mut glyphs: Vec<Glyphs> = Vec::new();
                for (k, ch) in text.chars().enumerate() {
                    let (adv, step) = (steps.get(3 * k).copied().unwrap_or(0.0), steps.get(3 * k + 1).copied().unwrap_or(0.0));
                    let at = if rtl { pen - step } else { pen };
                    pen = if rtl { at } else { pen + step };
                    let stands = upright.get(k) == Some(&true);
                    match glyphs.last_mut() {
                        // (…a mark with the letter it is on)
                        Some(last) if adv == 0.0 && crate::unicode::is_combining_mark(u32::from(ch)) => last.text.push(ch),
                        // (…and a vertical line's letters lying on their side as they join, but where a spacing parts them)
                        Some(last) if !upright.is_empty() && !stands && !last.upright && last.joins && adv == step => {
                            last.text.push(ch);
                            last.advance += adv;
                            last.at = last.at.min(at);
                        }
                        _ => glyphs.push(Glyphs { text: ch.to_string(), at, advance: adv, upright: stands, joins: adv == step }),
                    }
                }
                for Glyphs { text, at, advance, upright, .. } in glyphs {
                    if advance <= 0.0 || text.chars().all(|c| matches!(c, ' ' | '\u{a0}' | '\t')) {
                        continue;
                    }
                    let glyph = Cmd::Text { color, font, rtl, text, at: [at, y], max: Some(advance) };
                    if upright {
                        // (…turned back about the middle of its em box, which the line's central baseline goes through)
                        let (cx, cy) = (at + advance / 2.0, y - EM_MIDDLE * font.size);
                        let turned = p.under(Some(&affine_product(&m, &[0.0, -1.0, 1.0, 0.0, cx - cy, cy + cx])));
                        p.list.cmds.extend([turned, glyph, p.under(Some(&m))]);
                    } else {
                        p.list.cmds.push(glyph);
                    }
                }
                return;
            }
            // Condensed to the advance the FLOW reserved: the layout's figure is the one every geometry query reports, so
            // it wins where the canvas shapes the piece a little differently (it kerns; the flow sums advances).
            p.list.cmds.push(Cmd::Text { color, font, rtl, text, at: [x, y], max: (width > 0.0).then_some(width) });
        });
    }

    // Which of the characters of `text`, written in `owner`, stand upright in its line — empty for a horizontal line: none in
    // a sideways one, all of them under `text-orientation: upright`, and those of `mixed` UAX #50 says (CSS Writing Modes 4 §5.1).
    fn upright(&mut self, owner: Owner, text: &str) -> Vec<bool> {
        let Some(style) = self.engine.computed_style(self.arena, owner.element, owner.pseudo, self.now) else { return Vec::new() };
        let mode = style.writing_mode;
        if !mode.is_vertical() {
            return Vec::new();
        }
        text.chars().map(|c| !mode.is_sideways() && (mode.is_upright() || crate::unicode::upright_in_vertical(c))).collect()
    }

    // Where the piece `row` of `box_owner`'s paints: the band it can ink — its advance, and the ascent and descent slack
    // of `BAND` ems either side of its baseline — and the matrix it is drawn under, which puts it in the viewport; None for
    // one that paints nothing.
    fn run_frame(&mut self, painted: &Painted, row: usize, owner: Owner, box_owner: NodeId) -> Option<([f64; 4], [f64; 6])> {
        crate::geometry::laid_out_box(self.arena, box_owner)?;
        let r = &painted.rows[row * ROW..][..ROW];
        // The piece was recorded in DOCUMENT coordinates by the flow; the box's shift is the same a rect read applies,
        // so one subtraction puts it in the frame with it — inner scrollers and sticky included.
        // (…a vertical piece's along its line, drawn under the matrix that turns its line onto the page, the shift taken
        // with that matrix's translation)
        let [sx, sy] = crate::geometry::scroll_shift(self.arena, box_owner);
        let turn = <[f64; 6]>::try_from(&r[10..16]).ok().filter(|t| *t != IDENTITY);
        let (x, baseline) = if turn.is_some() { (r[0], r[2]) } else { (r[0] - sx, r[2] - sy) };
        let m = crate::geometry::paint_transform(self.arena, box_owner).unwrap_or(Some(IDENTITY)).filter(|m| !singular(m))?;
        let m = turn.map_or(m, |[a, b, c, d, e, f]| affine_product(&m, &[a, b, c, d, e - sx, f - sy]));
        let style = self.engine.computed_style(self.arena, owner.element, owner.pseudo, self.now);
        let em = style.map_or(16.0, |s| f64::from(s.get_font().font_size.computed_size().px()));
        Some(([x, baseline - BAND * em, if r[3] != 0.0 { r[3] } else { 1.0 }, 2.0 * BAND * em], m))
    }

    // The element a piece is written in, as the painter reads its style; None for a piece of no element.
    fn owner(&self, painted: &Painted, row: usize) -> Option<Owner> {
        let r = &painted.rows[row * ROW..row * ROW + ROW];
        let node = NodeId::from_i64(r[5] as i64).filter(|_| r[5] >= 0.0)?;
        let n = self.arena.get(node)?;
        let (element, pseudo) = match n.generated_of {
            Some((origin, which)) => (origin, Some(crate::dom::GENERATED_NAMES[usize::from(which)])),
            None => (node, None),
        };
        // (…a control's placeholder drawn in its `::placeholder`)
        if r[6] == 1.0 {
            return Some(Owner { node: element, element, pseudo: Some("placeholder") });
        }
        Some(Owner { node, element, pseudo })
    }
    // The box a piece paints WITH: the box of the element it was written in, or the nearest ancestor's that has one. Its
    // owner may generate no box of its own — a `<slot>`, any `display: contents` box, a placeholder — whose text the
    // flow places in its parent's line, and the piece then moves, clips and transforms with the nearest ancestor that
    // does; the owner still answers for the font and the colour.
    fn box_owner(&self, owner: Owner) -> Option<NodeId> {
        let mut at = Some(owner.node);
        while let Some(id) = at {
            if !self.arena.is_element(id) && self.arena.get(id).is_none_or(|n| n.generated_of.is_none()) {
                return None;
            }
            if crate::geometry::laid_out_box(self.arena, id).is_some() {
                return Some(id);
            }
            at = crate::geometry::flat_parent(self.arena, id);
        }
        None
    }
}

const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
// How far above and below its baseline a text piece may ink, in ems: what a piece out of the frame is culled by.
const BAND: f64 = 2.0;
// How far above the alphabetic baseline the middle of an ideographic em box is, in ems: the box's 0.88 over it and 0.12
// under it.
const EM_MIDDLE: f64 = 0.38;
// The rectangle the glyphs of a piece of that band ink, which reach past their advances: a slanted one's top, a swash.
fn inked([x, y, w, h]: [f64; 4]) -> [f64; 4] {
    [x - h / 2.0, y, w + h, h]
}
const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];

// The part of the convex polygon `poly` where `a x + b y + c <= 0` (Sutherland–Hodgman, one edge).
fn half_plane(poly: &[(f64, f64)], [a, b, c]: [f64; 3]) -> Vec<(f64, f64)> {
    let g = |(x, y): (f64, f64)| a * x + b * y + c;
    let mut out = Vec::new();
    for (i, &p) in poly.iter().enumerate() {
        let q = poly[(i + 1) % poly.len()];
        let (gp, gq) = (g(p), g(q));
        if gp <= 0.0 {
            out.push(p);
        }
        if gp * gq < 0.0 {
            let t = gp / (gp - gq);
            out.push((p.0 + t * (q.0 - p.0), p.1 + t * (q.1 - p.1)));
        }
    }
    out
}

// A rectangle `[x, y, w, h]` as a region.
fn rect_region([x, y, w, h]: [f64; 4]) -> Region {
    Region::Fill(vec![vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)]], false)
}

// A colour that is no zero alpha.
fn opaque(v: String) -> Option<String> {
    let lower = v.to_ascii_lowercase();
    let zero_alpha = lower.starts_with("rgba(") && lower.ends_with(')') && {
        let parts: Vec<&str> = lower[5..lower.len() - 1].split(',').map(str::trim).collect();
        parts.len() == 4 && parts[3].parse::<f64>().is_ok_and(|a| a == 0.0) && parts[3].chars().all(|c| c == '0' || c == '.')
    };
    (!zero_alpha).then_some(v)
}
// The affine map `a` after `b`.
fn affine_product(a: &[f64; 6], b: &[f64; 6]) -> [f64; 6] {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}
// The translation `map` with the origin of the box `rect` it moves on a whole pixel, and the box there, its far edges
// rounded, as Chrome and Firefox draw an `<svg>`'s: an icon centred at half a pixel is as sharp as one that is not, and one
// of a fraction of a pixel in width no less.
fn snapped(map: &[f64; 6], [x, y, w, h]: [f64; 4]) -> ([f64; 6], [f64; 4]) {
    let round = crate::walk::js_round;
    let [left, top, right, bottom] = [round(x + map[4]), round(y + map[5]), round(x + w + map[4]), round(y + h + map[5])];
    ([1.0, 0.0, 0.0, 1.0, left - x, top - y], [left, top, right - left, bottom - top])
}

// A SINGULAR matrix collapses the box onto a line — a `rotateX(90deg)` seen edge-on — and a box with no area paints
// nothing. The canvas would still ink the degenerate rect as a hairline.
fn singular(m: &[f64; 6]) -> bool {
    m[0] * m[3] - m[1] * m[2] == 0.0
}
// The axis-aligned bounds a transformed box lands in — only to decide whether it is worth drawing.
fn transformed_bounds(m: &[f64; 6], r: [f64; 4]) -> [f64; 4] {
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (px, py) in [(r[0], r[1]), (r[0] + r[2], r[1]), (r[0], r[1] + r[3]), (r[0] + r[2], r[1] + r[3])] {
        let tx = m[0] * px + m[2] * py + m[4];
        let ty = m[1] * px + m[3] * py + m[5];
        min_x = min_x.min(tx);
        max_x = max_x.max(tx);
        min_y = min_y.min(ty);
        max_y = max_y.max(ty);
    }
    [min_x, min_y, max_x - min_x, max_y - min_y]
}
// The rectangle `[x, y, w, h]` rounded out to whole pixels, as its edges `[left, top, right, bottom]`; what two of those
// have in common; and the rectangle around two rectangles.
fn whole_pixels([x, y, w, h]: [f64; 4]) -> [f64; 4] {
    [x.floor(), y.floor(), (x + w).ceil(), (y + h).ceil()]
}
fn overlap(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}
fn around(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    let (x, y) = (a[0].min(b[0]), a[1].min(b[1]));
    [x, y, (a[0] + a[2]).max(b[0] + b[2]) - x, (a[1] + a[3]).max(b[1] + b[3]) - y]
}

// The `opacity` of a box.
fn opacity(arena: &RealmArena, id: NodeId) -> f64 {
    crate::geometry::box_style(arena, id).map_or(1.0, |s| f64::from(s.get_effects().opacity))
}
// Whether the used colour scheme of an element of style `s` is a dark one: `dark`, with no `light` the user would sooner
// have (CSS Color Adjustment 1 §2.2).
fn dark_scheme(s: &style::properties::ComputedValues) -> bool {
    use style::values::specified::color::ColorSchemeFlags;
    let scheme = s.get_inherited_ui().color_scheme_bits();
    scheme.contains(ColorSchemeFlags::DARK) && !scheme.contains(ColorSchemeFlags::LIGHT)
}
// `Canvas` in a light colour scheme and in a dark one, as the style engine has it.
const CANVAS: [&str; 2] = ["rgb(255, 255, 255)", "rgb(30, 30, 30)"];

// Where an outer `<svg>`'s content is drawn: its content box, the map from the viewport to the canvas it is drawn under,
// whether its overflow clips it and whether a filter of its own is drawn over it, wherever that falls — and the rectangle of
// the canvas its content can ink, None for one nothing bounds.
struct SvgFrame {
    content: [f64; 4],
    map: [f64; 6],
    clips: bool,
    filtered: bool,
    bounds: Option<[f64; 4]>,
}

// What a replaced element's box holds.
#[derive(Clone, Copy)]
enum Replaced {
    // The bitmap an `<img>`, an `<input type=image>`, a `<canvas>`, a `<video>` (its poster frame, or its video's) may have.
    Bitmap,
    // An `<svg>`'s graphics.
    Svg,
    // The document of a frame: an `<iframe>`, a `<frame>`, an `<object>` or an `<embed>` that holds one.
    Frame,
}
fn replaced(arena: &RealmArena, id: NodeId) -> Option<Replaced> {
    let n = arena.get(id)?;
    if crate::svg_geometry::is_viewport(n) {
        return Some(Replaced::Svg);
    }
    if arena.frame_realm(id).is_some() {
        return Some(Replaced::Frame);
    }
    let bitmap = n.is_html_named("img") || n.is_html_named("canvas") || n.is_html_named("video") || (n.is_html_named("input") && n.input_type() == "image");
    bitmap.then_some(Replaced::Bitmap)
}

// The page to paint: its layers — every laid-out box, and the CONTENT each box owns — and, of those in a
// `<foreignObject>`, each one's in the order they paint, which its `<svg>`'s picture takes.
struct Page<'a> {
    painted: &'a Painted,
    layers: Vec<Layer>,
    contents: FxHashMap<NodeId, Content>,
    inside: FxHashMap<NodeId, Vec<usize>>,
}
// A box's content: its text pieces, and what it holds as a replaced element's.
#[derive(Default)]
struct Content {
    rows: Vec<(usize, Owner)>,
    replaced: Option<Replaced>,
}

// The `<foreignObject>` a layer's element is, or is inside — none for one in the top layer, which paints over the page.
fn foreign_object_of(arena: &RealmArena, layer: Layer) -> Option<NodeId> {
    let (Layer::Box(id) | Layer::Content(id)) = layer else { return None };
    std::iter::successors(Some(id), |&at| crate::geometry::render_parent(arena, at))
        .find(|&at| arena.get(at).is_some_and(crate::svg_geometry::is_foreign_object))
}

// The display list of the document of realm `cid`, whose state `arena` holds, in the `view` it is painted in: a frame's in
// a container whose used colour scheme is dark or not (`framed`), any other's for None.
fn display_list(arena: &RealmArena, engine: &mut StyleEngine, painted: &Painted, cid: i32, view: View, framed: Option<bool>, now: f64) -> List {
    let root = arena.realm_document(cid).and_then(|doc| arena.first_element_child(doc));
    let mut p = Painter { arena, engine, now, view, list: List::under(view.map), skipped: Default::default(), cid, root, propagated: None, faded: Default::default() };
    p.paint_canvas(framed);

    // The layers, in the order they paint.
    let mut layers: Vec<Layer> = Vec::new();
    let mut contents: FxHashMap<NodeId, Content> = FxHashMap::default();
    fn content<'c>(layers: &mut Vec<Layer>, contents: &'c mut FxHashMap<NodeId, Content>, el: NodeId) -> &'c mut Content {
        contents.entry(el).or_insert_with(|| {
            layers.push(Layer::Content(el));
            Content::default()
        })
    }
    for row in 0..painted.texts.len() {
        // (…a piece of nothing but white space draws nothing — JavaScript's `\S`, which the BOM is no match for)
        if !painted.texts[row].iter().any(|&u| !char::from_u32(u32::from(u)).is_some_and(|c| c.is_whitespace() || c == '\u{feff}')) {
            continue;
        }
        let Some(owner) = p.owner(painted, row) else { continue };
        if let Some(box_owner) = p.box_owner(owner) {
            content(&mut layers, &mut contents, box_owner).rows.push((row, owner));
        }
    }
    if let Some(root) = root {
        // (…in tree order, a shadow tree before its host's children; the root's box is under them all: below)
        let mut stack = vec![root];
        while let Some(n) = stack.pop() {
            if crate::geometry::laid_out_box(arena, n).is_some() {
                if n != root {
                    layers.push(Layer::Box(n));
                }
                if let Some(replaced) = replaced(arena, n) {
                    content(&mut layers, &mut contents, n).replaced = Some(replaced);
                }
            }
            let node = arena.get(n);
            let shadow = node.and_then(|n| n.shadow_root).map(|sr| arena.element_children(sr)).unwrap_or_default();
            let children = arena.element_children(n);
            stack.extend(children.into_iter().rev());
            stack.extend(shadow.into_iter().rev());
        }
    }
    let order = {
        let mut painting = crate::hit_test::Painting::new(arena, Some(&*p.engine));
        // (…and the `::backdrop` of each element in the top layer)
        layers.extend(painting.backdrops().into_iter().map(Layer::Backdrop));
        painting.sort(&layers)
    };
    let mut inside: FxHashMap<NodeId, Vec<usize>> = FxHashMap::default();
    let mut own = order;
    // (…first of all: CSS 2.1 appendix E.2, steps 1 and 2)
    if let Some(root) = root.filter(|&root| crate::geometry::laid_out_box(arena, root).is_some()) {
        own.insert(0, layers.len());
        layers.push(Layer::Box(root));
    }
    if arena.foreign_laid {
        own.retain(|&i| match foreign_object_of(arena, layers[i]) {
            Some(object) => {
                inside.entry(object).or_default().push(i);
                false
            }
            None => true,
        });
    }
    p.paint_layers(&Page { painted, layers, contents, inside }, &own);
    p.list
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "paintPage", paint_page);
    crate::dom::register(scope, ns, "paintRuns", paint_runs);
}

// The display list of the document of realm `cid` in its `view` (`display_list`), with the text the last pass that paints
// placed, which it takes, and those of the documents its frames hold.
fn list_of(scope: &mut v8::PinScope<'_, '_>, cid: i32, view: View, framed: Option<bool>) -> Option<List> {
    let now = crate::dom::dom(scope).arena.timeline_time(cid);
    let mut painted = None;
    // (…again once told the faces it asked for that no walk had: those of an `<svg>`'s text the layout never measures — a
    // `<clipPath>`'s, a `<mask>`'s, one no geometry was read of: font_resolve.rs `teach_style_faces`)
    for last in [false, true] {
        let d = crate::dom::dom(scope);
        let (engine, arena) = (d.styles.get_mut(&cid)?, d.arena.enter_known(cid)?);
        // (…what the paint's own recording pass placed, taken: none where it laid nothing out)
        let painted = painted.get_or_insert_with(|| arena.painted.take().unwrap_or_default());
        let mut list = display_list(arena, engine, painted, cid, view, framed, now);
        if last || !crate::font_resolve::teach_style_faces(scope, cid) {
            paint_frames(scope, &mut list);
            return Some(list);
        }
    }
    None
}
// The document of each frame in `list` painted, whatever its origin — the frames in a `<foreignObject>` or a group of it
// too — each laid out in its realm, against the content box its container gives it, by a pass that paints (walk_ops.rs
// `record_paint`): the document the frame still holds once it is, as a pass can run a script, which can navigate or remove
// it.
fn paint_frames(scope: &mut v8::PinScope<'_, '_>, list: &mut List) {
    let objects = list.svgs.iter_mut().flat_map(|svg| &mut svg.objects).map(|(list, _)| list);
    for list in objects.chain(list.groups.iter_mut().map(|group| &mut group.list)) {
        paint_frames(scope, list);
    }
    for frame in &mut list.frames {
        let held = |scope: &mut v8::PinScope<'_, '_>| crate::dom::dom(scope).arena.frame_realm(frame.container);
        let Some(cid) = held(scope) else { continue };
        if crate::walk_ops::record_paint(scope, cid).is_err() || held(scope) != Some(cid) {
            continue;
        }
        crate::dom::style_op(scope, cid, |scope| frame.list = list_of(scope, cid, frame.view, Some(frame.dark)));
    }
}

// __dom.paintPage(width, height, dx, dy) -> the realm's page painted: the bitmap of a surface `width` × `height` its list
// is drawn on, shifted by (`dx`, `dy`) — a full-page paint undoes the root's own scroll — a Uint8ClampedArray of its RGBA
// pixels.
fn paint_page(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    crate::dom::style_op(scope, cid, |scope| paint_page_unguarded(scope, cid, &args, rv));
}
fn paint_page_unguarded(scope: &mut v8::PinScope<'_, '_>, cid: i32, args: &v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let [width, height, dx, dy] = [0, 1, 2, 3].map(|i| args.get(i).number_value(scope).unwrap_or(0.0));
    let view = View { map: [1.0, 0.0, 0.0, 1.0, dx, dy], canvas: [width, height], reach: [0.0, 0.0, width, height] };
    let Some(list) = list_of(scope, cid, view, None) else { return };
    let Some((_surface, g)) = crate::canvas_state::surface(scope, width, height) else { return };
    list.draw(scope, g);
    let pixels = g.readable_bitmap(scope);
    if pixels.is_undefined() { rv.set_null() } else { rv.set(pixels) }
}

// __dom.paintRuns() -> [rows, texts]: the text pieces the last pass that paints placed (`Painted`), taken — for the specs
// that ask WHERE a piece was told to go, the pixels only saying that ink landed somewhere.
fn paint_runs(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(arena) = crate::dom::dom(scope).arena.enter_known(cid) else { return };
    let painted = arena.painted.take().unwrap_or_default();
    let rows: v8::Local<v8::Value> = crate::dom::f64_array(scope, &painted.rows).into();
    let texts: Vec<v8::Local<v8::Value>> = painted
        .texts
        .iter()
        .map(|t| v8::String::new_from_two_byte(scope, t, v8::NewStringType::Normal).map_or_else(|| v8::undefined(scope).into(), Into::into))
        .collect();
    let texts: v8::Local<v8::Value> = v8::Array::new_with_elements(scope, &texts).into();
    rv.set(v8::Array::new_with_elements(scope, &[rows, texts]).into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_as_javascript_does() {
        assert_eq!(parse_float("13.5px"), 13.5);
        assert_eq!(parse_float(" -2e1px"), -20.0);
        assert_eq!(parse_float("1e"), 1.0);
        assert!(parse_float("px").is_nan());
        assert!(opaque("rgba(0, 0, 0, 0)".to_owned()).is_none());
        assert!(opaque("rgba(0, 0, 0, 0.5)".to_owned()).is_some());
    }
}

// A computed `<position>` (`object-position`'s) as its two axes, each `(fraction of the room, px)`: `50% 50%`, `0px 10px`,
// `calc(100% - 10px) 0px` — its top-level components split apart outside parentheses, a `calc()`'s terms summed.
fn position_axes(value: &str) -> Vec<(f64, f64)> {
    let mut parts: Vec<String> = Vec::new();
    let (mut depth, mut current) = (0i32, String::new());
    for c in value.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if c.is_whitespace() && depth == 0 {
            if !current.is_empty() {
                parts.push(std::mem::take(&mut current));
            }
        } else {
            current.push(c);
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
        .iter()
        .map(|part| {
            let inner = part.strip_prefix("calc(").and_then(|p| p.strip_suffix(')')).unwrap_or(part);
            let (mut frac, mut px, mut sign) = (0.0, 0.0, 1.0);
            for term in inner.split_whitespace() {
                match term {
                    "+" => sign = 1.0,
                    "-" => sign = -1.0,
                    t => {
                        if let Some(p) = t.strip_suffix('%').and_then(|p| p.parse::<f64>().ok()) {
                            frac += sign * p / 100.0;
                        } else if let Some(l) = t.strip_suffix("px").and_then(|l| l.parse::<f64>().ok()) {
                            px += sign * l;
                        }
                        sign = 1.0;
                    }
                }
            }
            (frac, px)
        })
        .collect()
}

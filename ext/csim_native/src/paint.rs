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
// overlap a float hits the float here and the paragraph in Chrome — it has no line geometry to ask.)
//
// An `<svg>`'s content is one picture among those, which svg_paint.rs writes as a document and the SVG images' renderer
// rasterises — each `<foreignObject>` in it a picture of its own first, its layers painted as the page's are on a surface
// the size of what shows of it, so that the opacity, the masks and the clips of the containers it is in are of it too. The
// layers of a box with a graphical effect — an `opacity`, a filter, a blend mode, a mask — are one picture likewise, drawn
// with it (paint/effects.rs, masks.rs).
//
// What a box is decorated with is each of paint/'s: its background (background.rs, of the images of images.rs and
// gradients.rs), its borders and outline (borders.rs), its shadows (shadows.rs), a table's shared borders (tables.rs) and a
// form control's widget (widgets.rs), all of them round the pieces of edges.rs; and its text, with its decorations and
// shadows, text.rs's, in the pieces of pieces.rs.
//
// A frame's document is a display list of its own, painted by its realm (`paint_frames`) and drawn where the frame's
// content comes in its page's order, under the frame's matrix and clips — not a picture: it is as sharp in a scaled frame as
// the page around it.

use std::collections::HashMap;
use std::rc::Rc;

use rustc_hash::{FxHashMap, FxHashSet};
use style::color::AbsoluteColor;
use style::computed_values::float::T as Float;
use style::properties::ComputedValues;
use style::values::computed::url::ComputedUrl;
use style::values::specified::box_::DisplayOutside;

mod background;
mod borders;
mod columns;
pub(crate) mod edges;
pub(crate) mod effects;
mod ellipsis;
mod gradients;
mod highlighted;
mod images;
mod masks;
mod pieces;
mod shadows;
mod tables;
pub(crate) mod text;
mod widgets;
pub(crate) use background::has_background;
pub(crate) use borders::{has_borders, has_image_width, outline_width};
pub(crate) use widgets::{part_at, slid_to, thumb_of, ControlPart};

pub(crate) use images::{content_size, is_mask_picture, masks_svg, natural_size, Opaque, Pictures, ShapePicture};

use effects::isolated_by;

use crate::backdrops::{backdrop_box, BackdropBox};
use crate::canvas::{Blurred, Region};
use crate::canvas_path::Ring;
use crate::canvas_state::{CanvasStateHandle, Color, COMPOSITE_OPS};
use crate::dom::{NaturalSize, NodeId, RealmArena, AFTER, BEFORE, CHECKMARK, DETAILS_CONTENT, FIRST_LETTER, IMAGE, MARKER, PICKER, PICKER_ICON};
use crate::highlights::Highlights;
use crate::hit_test::Layer;
use crate::style::StyleEngine;
use crate::svg_geometry::Kind;
use crate::svg_paint::Source;
use crate::walk::WalkDisplay;

// The text pieces the last pass that paints placed (pieces.rs): `[x, y, baseline, width, justify, owner,
// drawn in, steps at, steps, rtl]` a piece — its owner the nid of the element (or generated box) it was written in, -1
// for none; `rtl` 1 where its bidi level is odd (layout.rs `TextRow`) — its text, empty for the white space a line renders
// beside a word, drawn as nothing but for a decoration's line, and the pen steps of a piece drawn a character at a time,
// `[advance, step, size]` per character — then the matrix that puts it on the page, the identity but for a piece of a
// vertical writing mode, whose figures are along its line (layout.rs `text_row_matrix`), and how far from it its emphasis marks
// are over it and under it (`TEXT_ROW_MARKS`), and what of the page's text it is: the run, -1 for none, and the places in it it
// is from and to.
#[derive(Default)]
pub(crate) struct Painted {
    pub(crate) rows: Vec<f64>,
    pub(crate) texts: Vec<Vec<u16>>,
    pub(crate) steps: Vec<f64>,
    // …and the first lines a `::first-line` styles,
    first_lines: Vec<FirstLine>,
    // …and those a block may cut, in order (ellipsis.rs).
    cut_lines: Vec<CutLine>,
    // The inline box each ellipsis among the pieces is drawn with, by its place among them, where that is not its block.
    with: FxHashMap<usize, NodeId>,
}
// A first line a `::first-line` styles: its block, and the box it makes of the line, in the document.
#[derive(Clone)]
struct FirstLine {
    block: NodeId,
    rect: [f64; 4],
}
// A line of the block `block` that may be cut.
#[derive(Clone)]
struct CutLine {
    block: NodeId,
    pieces: Vec<usize>,
    // The room it has, and where its content is, from one edge to the other in the document; and its baseline there.
    edges: [f64; 2],
    content: [f64; 2],
    baseline: f64,
    // The atomic inlines on it, each its margin box's left edge and its width.
    boxes: Vec<(Option<NodeId>, [f64; 2])>,
    // The inline boxes on it.
    inlines: Vec<NodeId>,
    // The pieces of each ruby's base, which are among its own, with those of its annotations.
    annotated: Vec<[Vec<usize>; 2]>,
    // The matrix that puts it on the page, and its writing mode.
    turn: [f64; 6],
    mode: u8,
    // Whether it starts at its right edge, is the last its block's `line-clamp` has, and has its block scrolled along it (`in_room`).
    rtl: bool,
    clamped: bool,
    scrolled: bool,
}
pub(crate) const ROW: usize = 21;
// What a piece is drawn in but its owner's own style, 0: the owner's `::placeholder`, or what a `::first-line` makes of it.
pub(crate) const IN_PLACEHOLDER: f64 = 1.0;
pub(crate) const IN_FIRST_LINE: f64 = 2.0;
// …or its own, as the ellipsis of a line of it (ellipsis.rs).
const AN_ELLIPSIS: f64 = 3.0;
impl Painted {
    fn row(&self, i: usize) -> &[f64] {
        &self.rows[i * ROW..][..ROW]
    }
    // The run piece `i` is of, and the places in it it is between.
    fn places(&self, i: usize) -> Option<(usize, [u32; 2])> {
        let r = self.row(i);
        (r[18] >= 0.0).then(|| (r[18] as usize, [r[19] as u32, r[20] as u32]))
    }
}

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
    // Rings filled with a brush (the list's `tiles`), by the even-odd rule or the nonzero one.
    Tile(usize, Vec<Ring>, bool),
    // An element's content drawn into the rectangle — an image's bitmap, a canvas's — where it has any.
    Image(NodeId, [f64; 4]),
    // An `<svg>`'s content (the list's `svgs`), in the canvas's own pixels.
    Svg(usize),
    // What a box and what is in it draw (the list's `groups`), as one, in the canvas's own pixels.
    Group(usize),
    // The operator what is drawn from there on is composited by: one of a canvas's (canvas_state.rs `COMPOSITE_OPS`).
    Op(&'static str),
    // The document a frame holds (the list's `frames`), inside the clips and the `save()` around it.
    Frame(usize),
    // Text drawn from its left edge in a colour and a font, right to left or not, at a point, condensed to a width where
    // one is given; filled, or stroked where a width is given for that.
    Text { color: usize, font: Font, rtl: bool, text: String, at: [f64; 2], max: Option<f64>, stroke: Option<f64> },
}

// An `<svg>`'s content to rasterise: its document, the pixels of the canvas it can reach (`[left, top, right, bottom]`), and
// each `<foreignObject>`'s content, with the rectangle of the canvas it is the picture of.
struct Svg {
    document: crate::svg_paint::Document,
    limit: [f64; 4],
    objects: Vec<(List, [f64; 4])>,
}

// The pictures of the images such a document draws (`Document::images`).
pub(crate) fn pictures(scope: &mut v8::PinScope<'_, '_>, document: &crate::svg_paint::Document) -> Vec<Option<crate::svg_paint::Picture>> {
    let picture = |image: &crate::svg_paint::Shown| match &image.of {
        Source::Element(el) => crate::canvas_image::ImageSource::element(scope, *el).picture(scope, image),
        Source::Held(held) => held.as_ref()?.picture(scope, image),
    };
    document.images.iter().map(picture).collect()
}

// A group of layers drawn as one at its opacity (CSS Color 4 §4: "the element (including its content) is rendered into an
// off-screen image"): its list, over what is `behind` it on the canvas where a `backdrop-filter` shows that, and the
// rectangle of the canvas it is the picture of, `[left, top, width, height]` — taken through the `steps` of a filter, and of
// which only what is under the ink of `mask`, a list for the same rectangle, shows.
struct Group {
    list: List,
    rect: [f64; 4],
    behind: Option<effects::Backdrop>,
    steps: Vec<effects::Step>,
    opacity: f64,
    mask: Option<List>,
    // …or, of a text's shadow, whose shape alone is drawn: a colour of the list the group is in, and how far it blurs in px
    // of the canvas (a shadow's blur radius, twice the deviation).
    shadow: Option<(usize, f64)>,
}
impl Group {
    fn of(list: List, rect: [f64; 4]) -> Group {
        Group { list, rect, behind: None, steps: Vec::new(), opacity: 1.0, mask: None, shadow: None }
    }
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
// own scroll, or a frame's — the canvas's size, the part of it the paint can reach, `[left, top, right, bottom]`, and how far
// past that a filter's picture of what is around it goes (paint/effects.rs `made`).
#[derive(Clone, Copy)]
struct View {
    map: [f64; 6],
    canvas: [f64; 2],
    reach: [f64; 4],
    limit: [f64; 4],
    // …and how many surfaces the canvas is drawn within.
    surfaces: usize,
}
impl View {
    // All of a canvas `width` × `height`, and a page more each way at most of what is around it.
    fn of(map: [f64; 6], [width, height]: [f64; 2]) -> View {
        let past = [width, height].map(|v| v.min(effects::PAST));
        let limit = [-past[0], -past[1], width + past[0], height + past[1]];
        View { map, canvas: [width, height], reach: [0.0, 0.0, width, height], limit, surfaces: 0 }
    }
}

// A text's font as layout measured it: the face its style's text was laid out with (walk.rs `Faces::laid_out`, -1 for
// none) and its size in px.
#[derive(Clone, Copy, PartialEq)]
struct Font {
    face: i32,
    size: f64,
}

#[derive(Default)]
pub(crate) struct List {
    cmds: Vec<Cmd>,
    // The colours the commands name, each once.
    colors: Vec<Color>,
    color_at: HashMap<([u8; 3], u64), usize>,
    tiles: Vec<images::Tile>,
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
    // The place of a colour among the list's.
    fn color(&mut self, color: Color) -> usize {
        *self.color_at.entry((color.rgb, color.a.to_bits())).or_insert_with(|| {
            self.colors.push(color);
            self.colors.len() - 1
        })
    }
    fn tile(&mut self, tile: images::Tile, rings: Vec<Ring>, even_odd: bool) {
        self.cmds.push(Cmd::Tile(self.tiles.len(), rings, even_odd));
        self.tiles.push(tile);
    }
    fn group(&mut self, group: Group) {
        self.cmds.push(Cmd::Group(self.groups.len()));
        self.groups.push(group);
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
    pub(crate) fn pixels(&self, scope: &mut v8::PinScope<'_, '_>, w: f64, h: f64) -> Option<Vec<u8>> {
        drawn_on(scope, [w, h], |scope, g| self.draw(scope, g))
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
            Cmd::Tile(at, rings, even_odd) => {
                let tile = &self.tiles[*at];
                let bitmap = tile.brush.bitmap(scope);
                if let Some(paint) = tile.paint(bitmap.as_deref()) {
                    crate::canvas::paint_rings(scope, g, rings, *even_odd, paint);
                }
            }
            Cmd::Image(el, rect) => crate::canvas_image::draw_element(scope, g, *el, *rect),
            Cmd::Svg(at) => {
                let Svg { document, limit, objects } = &self.svgs[*at];
                let images = pictures(scope, document);
                let objects = objects.iter().map(|(list, [_, _, w, h])| crate::svg_paint::png([*w as u32, *h as u32], &list.pixels(scope, *w, *h)?)).collect::<Vec<_>>();
                if let Some((rect, rgba)) = crate::svg_paint::raster(document, *limit, &images, &objects) {
                    crate::canvas_image::draw_pixels(scope, g, rgba, 1.0, rect);
                }
            }
            Cmd::Group(at) => {
                let Group { list, rect: rect @ [left, top, w, h], behind, steps, opacity, mask, shadow } = &self.groups[*at];
                let behind = behind.as_ref().and_then(|behind| Some((behind, behind.shown(scope, g)?)));
                let mask = mask.as_ref().map(|mask| mask.pixels(scope, *w, *h).unwrap_or_default());
                // (…what is behind the box under the picture of its group, and not in it: nothing in the box sees it, or blends
                // with it — a Backdrop Root's ancestors are no part of its image, Filter Effects 2 §3; Chrome)
                let content = list.pixels(scope, *w, *h);
                let drawn = match behind {
                    Some((behind, rgba)) => drawn_on(scope, [*w, *h], |scope, g| {
                        behind.draw(scope, g, rgba, [*left, *top]);
                        if let Some(content) = content {
                            crate::canvas_image::draw_pixels(scope, g, content, 1.0, [0.0, 0.0, *w, *h]);
                        }
                    }),
                    None => content,
                };
                // (…a `<filter>` drawing something of nothing: a flood; or a mask's layer of nothing, leaving nothing of those under it)
                let cuts = matches!(COMPOSITE_OPS[usize::from(g.state().composite)], "source-in" | "source-out");
                let made = || (cuts || steps.iter().any(effects::Step::makes_ink)).then(|| vec![0; (w * h) as usize * 4]);
                if let Some(mut rgba) = drawn.or_else(made) {
                    if effects::filtered(scope, &mut rgba, *w as usize, steps, crate::canvas::Edges::Held).is_err() {
                        return crate::canvas::throw_oom(scope);
                    }
                    if let Some(mask) = mask {
                        masked(&mut rgba, &mask);
                    }
                    if let Some((color, blur)) = shadow {
                        crate::canvas::shadow_of(&mut rgba, *w as usize, *blur, self.colors[*color].rgb);
                    }
                    crate::canvas_image::draw_pixels(scope, g, rgba, *opacity, *rect);
                }
            }
            Cmd::Op(op) => g.set_op(op),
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
            Cmd::Text { color, font, rtl, text, at, max, stroke } => {
                g.set_fill(scope, self.colors[*color].clone());
                let setting = |_: &mut v8::PinScope<'_, '_>| crate::canvas_text::Setting::painted(font.face, font.size, *rtl, *stroke);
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

// What `draw` draws on a surface of its own, `w` × `h`: its RGBA pixels, None where that is nothing.
fn drawn_on(scope: &mut v8::PinScope<'_, '_>, [w, h]: [f64; 2], draw: impl FnOnce(&mut v8::PinScope<'_, '_>, &CanvasStateHandle)) -> Option<Vec<u8>> {
    v8::scope!(let scope, scope);
    let (_surface, g) = crate::canvas_state::surface(scope, w, h)?;
    draw(scope, g);
    let pixels = g.readable_bitmap(scope);
    Some(crate::canvas::bytes_read(pixels, None)?.into_owned())
}
// RGBA pixels as deep as those of `mask` are — none past its end.
fn masked(rgba: &mut [u8], mask: &[u8]) {
    for (i, px) in rgba.chunks_exact_mut(4).enumerate() {
        let depth = mask.get(i * 4 + 3).copied().unwrap_or(0);
        px[3] = ((u32::from(px[3]) * u32::from(depth) + 127) / 255) as u8;
    }
}

// The font a box of style `s` is drawn in.
fn font_of(arena: &RealmArena, s: &ComputedValues) -> Option<Font> {
    let f = s.get_font();
    let size = f64::from(f.font_size.computed_size().px());
    if !(size > 0.0) {
        return None;
    }
    let face = arena.faces.with(|faces| faces.laid_out(&crate::walk::face_key(f)).map_or(-1, |face| faces.painted(f, face.setting(s))));
    Some(Font { face, size })
}

// The em the glyphs of such a box are drawn at, the larger its `font-size-adjust` makes them.
fn drawn_em(arena: &RealmArena, s: &ComputedValues) -> f64 {
    let f = s.get_font();
    let size = f64::from(f.font_size.computed_size().px());
    if f.font_size_adjust == style::values::computed::FontSizeAdjust::None {
        return size;
    }
    let scale = font_of(arena, s).and_then(|font| crate::font::with_font(font.face, |fm| fm.source().1));
    size * scale.unwrap_or(1.0).max(1.0)
}

// Where a piece's style comes from: the element it was written in — or that element's `::before` / `::after` / `::marker`
// box — and for a control's placeholder the element whose `::placeholder` it is drawn in.
#[derive(Clone, Copy)]
struct Owner {
    // The node whose box it paints with first: the element, or the generated box.
    node: NodeId,
    // …the element, and the pseudo-element its values are read off (`before`, `after`, `marker`, `placeholder`) — a
    // `::first-letter`'s box itself, whose style is its own (`dom::LetterBox`).
    element: NodeId,
    pseudo: Option<&'static str>,
    // …and whether it is on a first line a `::first-line` styles, which makes them what `Painter::text_style` has.
    first_line: bool,
    // …and whether it is the ellipsis of a line.
    ellipsis: bool,
}
impl Owner {
    fn of(el: NodeId) -> Owner {
        Owner { node: el, element: el, pseudo: None, first_line: false, ellipsis: false }
    }
}

// The boxes drawn as one picture that a layer is of, or in, outermost first — and where among them those with a filter are.
struct Groups {
    of: Vec<NodeId>,
    filters: Vec<usize>,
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
    // The nearest box drawn as one picture each box asked about is, or is in (`Painter::grouped_by`), and those that are for
    // what is in them (`Painter::isolate`).
    grouped: FxHashMap<NodeId, Option<NodeId>>,
    isolated: FxHashSet<NodeId>,
    // The bounding box of each box a `<filter>` applies to (`Painter::measure`).
    boxes: FxHashMap<NodeId, [f64; 4]>,
    // The box whose group is being painted that the clips it is under are laid round, not in it (`Painter::composite`).
    within: Option<NodeId>,
    // …and those whose own `clip` and `clip-path` alone are laid round theirs.
    cut: Vec<NodeId>,
    // The blurred boxes the shadows drawn so far are of, by their corners and blur (paint/shadows.rs).
    blurs: HashMap<Vec<u64>, Rc<Blurred>>,
    // Whether text is drawn for the shape of it alone: opaque, whatever its colour (paint/background.rs `in_text`).
    stencil: bool,
    // What the page's text is, by what asks for it, each found once: the boxes with some in each box whose background is
    // clipped to it (`texts_by_box`), and the baselines of the lines of each box that holds some itself (paint/text.rs).
    texts_in: Option<FxHashMap<NodeId, Vec<usize>>>,
    baselines: Option<FxHashMap<u64, Vec<f64>>>,
    // The block whose first line is being painted as one picture (`Faded`).
    on_line: Option<NodeId>,
    // The page's highlights, and the styles of each by its place among them and the colour under it (paint/highlighted.rs).
    highlights: Option<&'a Highlights>,
    highlight_styles: HashMap<(usize, [u32; 4]), crate::style::HighlightStyles>,
}
// How many surfaces nest, each drawn on the one it is a picture in — a box's group, a `<foreignObject>`'s content: all are
// held at once as the innermost is drawn, each up to the size of the whole picture, by a call within the last's.
const SURFACES_NESTED: usize = 64;

impl Painter<'_> {
    fn value(&mut self, id: NodeId, name: &str, pseudo: Option<&str>) -> Option<String> {
        self.engine.value(self.arena, id, name, pseudo, self.now)
    }
    // The style an element, or its pseudo-element (an element-backed box's too), paints with — or a generated box, its
    // pseudo-element's.
    fn style(&mut self, el: NodeId, pseudo: Option<&str>) -> Option<style::servo_arc::Arc<ComputedValues>> {
        if let Some((origin, which)) = self.arena.get(el).filter(|_| pseudo.is_none()).and_then(|n| n.generated_of) {
            if matches!(usize::from(which), FIRST_LETTER | IMAGE) {
                return crate::geometry::box_style(self.arena, el);
            }
            return self.engine.computed_style(self.arena, origin, Some(crate::dom::GENERATED_NAMES[usize::from(which)]), self.now);
        }
        self.engine.computed_style(self.arena, el, pseudo, self.now)
    }
    // …the one a piece is drawn in: its owner's, or what a `::first-line` makes of it on the first line, each inline box it is in
    // inheriting from what that makes of the one around it, and the block of the lines from what it is itself.
    fn text_style(&mut self, owner: Owner) -> Option<style::servo_arc::Arc<ComputedValues>> {
        let own = self.style(owner.element, owner.pseudo)?;
        // (…a `::first-letter`'s is already what a `::first-line` makes of it: walk.rs `place_letter`)
        if !owner.first_line || self.arena.get(owner.node).is_some_and(crate::geometry::is_first_letter) {
            return Some(own);
        }
        Some(self.engine.on_first_line(self.arena, owner.node, &own).unwrap_or(own))
    }
    // A colour's place in the list's colours: None for a transparent one, which draws nothing — the common case for a
    // background.
    fn color(&mut self, color: AbsoluteColor) -> Option<usize> {
        (color.alpha > 0.0).then(|| self.list.color(Color::of(color)))
    }
    // Whether what `el` (or its pseudo-element) draws shows: a `visibility: hidden` or `collapse` box is laid out and draws
    // nothing — its descendants, inheriting it, likewise unless one is `visible` again (CSS 2 §11.2).
    fn visible(&mut self, el: NodeId, pseudo: Option<&str>) -> bool {
        self.style(el, pseudo).is_none_or(|s| visible(&s))
    }
    // The font a piece is drawn in — its element's, or its pseudo-element's — from the same computed values layout
    // measured it with, so the glyphs drawn are the glyphs that were measured, in the face that measured them, setting
    // the capitals it measured (`walk::Face::setting`). None for a font of no size, which draws nothing.
    fn font(&mut self, owner: Owner) -> Option<Font> {
        let style = self.text_style(owner)?;
        font_of(self.arena, &style)
    }
    // The border box's own borders and padding, which is what separates it from the content box: [top, right, bottom,
    // left].
    fn content_inset(&self, el: NodeId) -> [f64; 4] {
        crate::geometry::edges(self.arena, el).map_or([0.0; 4], |e| std::array::from_fn(|k| e[k] + e[k + 4]))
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
        self.clipped_at(el, None, m, content, draw);
    }
    // …what of it is at `at`, where the layout put it: what a box broken over columns clips by the column.
    fn clipped_at(&mut self, el: NodeId, at: Option<[f64; 4]>, m: Option<[f64; 6]>, content: bool, draw: impl FnOnce(&mut Self)) {
        let mut chain = self.clip_chain(el, at, content);
        // …and the element's own PROJECTED QUAD where its map is one a canvas cannot draw: the affine the painter falls
        // back to carries three of the four corners and puts the fourth at `p1 + p2 - p0`, a parallelogram where the
        // truth is a trapezoid. Clipping to the real quad keeps the ink inside the shape.
        if let Some(q) = crate::geometry::paint_quad(self.arena, el) {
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
    // `ask` with the style engine lent to the SVG geometry, for a resource's content and for one in what is not displayed, as the
    // hit test asks (`with_instance_styles`).
    fn styling_instances<R>(&self, ask: impl FnOnce(&RealmArena) -> R) -> R {
        crate::svg_geometry::with_instance_styles(self.engine, || ask(self.arena))
    }
    // What `ask` says of the resource `url` names for `el` (svg_geometry.rs `with_resource`), with its document's arena and engine.
    fn with_resource<R>(&self, el: NodeId, url: &ComputedUrl, of: Kind, ask: impl Fn(&RealmArena, &StyleEngine, NodeId) -> R) -> Option<R> {
        self.styling_instances(|arena| crate::svg_geometry::with_resource(arena, el, url, of, |arena, engine, id, _| ask(arena, engine.unwrap_or(self.engine), id)))
    }
    // …the clips themselves, but for those laid round a group being painted (`within`, `cut`).
    fn clip_chain(&self, el: NodeId, at: Option<[f64; 4]>, content: bool) -> Vec<Cmd> {
        let arena = self.arena;
        let inside = |at: NodeId, itself: bool| {
            self.within.is_none_or(|group| if at == group { itself } else { std::iter::successors(Some(at), |&at| crate::geometry::render_parent(arena, at)).any(|at| at == group) })
        };
        let boxes = crate::geometry::clip_boxes(arena, el, content);
        let regions = self.styling_instances(|arena| crate::clip_path::group_regions(arena, el));
        let mut chain = Vec::new();
        for b in boxes.iter().filter(|b| inside(b.clipper, true)) {
            chain.push(self.under(Some(&b.m)));
            if let Some(pieces) = crate::clip_path::clip_pieces(self.arena, b.clipper, el, at) {
                chain.push(Cmd::Clip(pieces.region()));
                continue;
            }
            // (…the curve of that edge where its corners are rounded: CSS Backgrounds 3 §4.3, as the hit test's)
            let rounded = b.both.then(|| crate::clip_path::rounded_clip(self.arena, b.clipper)).flatten();
            // (…and a fieldset's its content box too, whose legend lies over that edge)
            if rounded.is_none() || self.arena.get(b.clipper).and_then(|n| crate::geometry::laid(self.arena, n)).is_some_and(|b| b.legend_spill != 0.0) {
                chain.push(Cmd::Clip(Region::rect(b.rect)));
            }
            if let Some(edge) = rounded {
                chain.push(Cmd::Clip(Region::rounded(edge)));
            }
        }
        for (clipper, region) in regions.into_iter().filter(|&(clipper, _)| inside(clipper, false) && !self.cut.contains(&clipper)) {
            chain.extend(self.cutting(clipper, region));
        }
        chain
    }
    // …those of `el`'s own `clip` and `clip-path`.
    fn own_clips(&self, el: NodeId) -> Vec<Cmd> {
        let regions = self.styling_instances(|arena| crate::clip_path::group_regions(arena, el));
        regions.into_iter().filter(|&(clipper, _)| clipper == el).flat_map(|(_, region)| self.cutting(el, region)).collect()
    }
    fn cutting(&self, clipper: NodeId, region: Region) -> [Cmd; 2] {
        let m = crate::geometry::paint_transform(self.arena, clipper).flatten();
        [self.under(m.as_ref()), Cmd::Clip(region)]
    }

    // Where a box paints in the frame: its rectangle as layout placed it, and the transform the canvas draws it under —
    // or None for a box that paints nothing here. The box is drawn UNDER the element's transform, so the box, its
    // borders and its bitmap all move together and a rotation comes out as the quad it is.
    fn box_frame(&self, el: NodeId) -> Option<([f64; 4], Option<[f64; 6]>)> {
        self.inked_frame(el, 0.0).filter(|(r, _)| r[2] > 0.0 && r[3] > 0.0)
    }
    // …one inked as far as `past` around it — a shadow's or an outline's reach — which one of no size may be.
    fn inked_frame(&self, el: NodeId, past: f64) -> Option<([f64; 4], Option<[f64; 6]>)> {
        let r = crate::rendered::has_own_box(self.arena, el).then(|| crate::geometry::laid_out_box(self.arena, el)).flatten()?;
        Some((r, self.shown_under(el, grown(r, past))?))
    }
    // The matrix `el` is drawn under, where what it inks in the rectangle `r` can show.
    fn shown_under(&self, el: NodeId, r: [f64; 4]) -> Option<Option<[f64; 6]>> {
        let m = self.transformed(el)?;
        // …and the off-frame test asks about the box the transform PUTS there: a `translate` can bring a box on screen
        // from far outside it, and can carry one off.
        (!self.off_frame(self.bounds(r, m.unwrap_or(IDENTITY)))).then_some(m)
    }
    // …whatever it inks, as a matrix, the identity for none: None where nothing of it shows.
    fn shown_matrix(&self, el: NodeId) -> Option<[f64; 6]> {
        self.transformed(el).map(|m| m.unwrap_or(IDENTITY))
    }
    fn transformed(&self, el: NodeId) -> Option<Option<[f64; 6]>> {
        if crate::geometry::unshown(self.arena, el) {
            return None;
        }
        match crate::geometry::paint_transform(self.arena, el) {
            None => Some(None),
            // (…a transform the painter cannot express at all, or one that leaves the box no area)
            Some(m) => m.filter(|m| !singular(m)).map(Some),
        }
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

    // Whether `el` is shown in a dark colour scheme (CSS Color Adjustment 1 §2.2).
    fn dark(&self, el: NodeId) -> bool {
        crate::style::primary_style(self.arena, el).is_some_and(|s| self.engine.device().is_dark_color_scheme(s.get_inherited_ui().color_scheme_bits()))
    }
    // What is under the canvas's background: an opaque `Canvas` of the root's colour scheme. A frame's document has none:
    // what is behind the frame shows through — but in a container of another colour scheme (CSS Color Adjustment 1 §2.4:
    // "to ensure that the content remains legible"), an about:blank's aside (Chrome's and Firefox's initial one).
    fn paint_canvas(&mut self, on: On) {
        let dark = self.root.is_some_and(|root| self.dark(root));
        let blank = self.arena.location.href() == "about:blank";
        let opaque = match on {
            On::Page => true,
            On::Frame { dark: behind } => self.root.is_some() && !blank && behind != dark,
            On::Nothing => false,
        };
        if opaque {
            let color = self.list.color(Color::rgba(CANVAS[usize::from(dark)], 1.0));
            self.fill_canvas(color);
        }
    }
    fn fill_canvas(&mut self, c: usize) {
        let [left, top, right, bottom] = self.view.reach;
        self.list.cmds.extend([Cmd::Matrix(IDENTITY), Cmd::FillRect(c, [left, top, right - left, bottom - top]), Cmd::Matrix(self.view.map)]);
    }
    // The root's box: the canvas's background — the root's own, or, where it has none, the body's, whose box then paints none
    // (CSS Backgrounds 3 §2.11.2) — which is in the root's group ("The canvas background is painted into the root element
    // group, and any filter, clip-path, mask and opacity for the root element is then applied": Compositing 1 §8.3; Chrome
    // fades it, Firefox does not), and the root's borders.
    fn paint_root(&mut self, page: &Page<'_>, root: NodeId) {
        let arena = self.arena;
        self.propagated = self.canvas_source(root);
        if let Some(s) = self.propagated.and_then(|el| self.style(el, None)) {
            // (…placed as the root's own, whichever's it is)
            if let (Some(rect), Some(root_style)) = (crate::geometry::laid_out_box(arena, root), self.style(root, None)) {
                if let Some(piece) = edges::pieces(arena, root, &root_style, rect, &self.view.map).first() {
                    // (…which the root's own `clip-path` clips, if none of the boxes in it does)
                    self.clipped(root, None, false, |p| p.paint_canvas_background(&s, piece));
                }
            }
        }
        self.paint_box(page, root, None);
    }
    // The element whose background is the canvas's.
    fn canvas_source(&mut self, root: NodeId) -> Option<NodeId> {
        let arena = self.arena;
        let body = arena.realm_document(self.cid).and_then(|doc| arena.body_element(doc));
        let has_background = |el: &NodeId| crate::geometry::laid_out_box(arena, *el).is_some() && self.style(*el, None).is_some_and(|s| background::has_background(&s));
        [Some(root), body].into_iter().flatten().find(has_background)
    }

    // One box — or, of an inline one broken over lines, each of its pieces (paint/edges.rs): its shadows (CSS Backgrounds 3
    // §7: under its background, or, inset, over it), its background and its borders, and a form control's widget.
    fn paint_box(&mut self, page: &Page<'_>, el: NodeId, part: Option<Part>) {
        let Some(s) = self.style(el, None).filter(|s| visible(s)) else { return };
        let (widget, grip) = (widgets::widget(self.arena, el, &s), widgets::has_grip(&s));
        // (…a control's own look in place of both)
        let plain = !widget.is_some_and(|w| w.framed);
        let background = plain && self.propagated != Some(el) && background::has_background(&s);
        let borders = plain && borders::has_borders(&s) && tables::owns_borders(self.arena, el, &s);
        let cast = shadows::shadow_reach(&s);
        let inset = shadows::has_inset_shadow(&s);
        if !(background || borders || cast > 0.0 || inset || widget.is_some() || grip) || self.skipped.node(self.arena, el) {
            return;
        }
        let Some((r, m)) = self.inked_frame(el, cast.max(borders::image_reach(&s))) else { return };
        let map = m.map_or(self.view.map, |m| affine_product(&self.view.map, &m));
        let scale = map[0].hypot(map[1]).max(map[2].hypot(map[3]));
        let mut pieces = edges::pieces(self.arena, el, &s, r, &map);
        let whole = pieces.len() == 1;
        self.keep_part(el, part, &mut pieces);
        let cells = if background { tables::cell_pieces(self.arena, el, &s, r, &map) } else { None };
        // (…all of them with the first piece)
        let background = background && (cells.is_none() || !matches!(part, Some(Part::Piece(1..) | Part::Rest(true))));
        for (at, pieces) in self.clipped_apart(el, &pieces, cells.is_none()) {
            self.clipped_at(el, at, m, false, |p| {
                if cast > 0.0 {
                    p.paint_outer_shadows(&s, pieces, scale);
                }
                if background {
                    p.paint_background(Some(page), el, &s, cells.as_deref().unwrap_or(pieces), m);
                }
                if inset {
                    p.paint_inset_shadows(&s, pieces, scale);
                }
                if borders {
                    p.paint_borders(&s, pieces, &map);
                }
                if let (Some(widget), [piece], true) = (widget, pieces, whole) {
                    p.paint_widget(el, &s, widget, piece);
                }
                if let (true, [piece], true) = (grip, pieces, whole) {
                    p.paint_grip(&s, piece);
                }
            });
        }
    }
    // The `pieces` of `el` by what clips them, each with where the layout put it: one by one where a box around them that clips is
    // itself broken over columns, and otherwise all together.
    fn clipped_apart<'a>(&self, el: NodeId, pieces: &'a [edges::Piece], apart: bool) -> Vec<(Option<[f64; 4]>, &'a [edges::Piece])> {
        let arena = self.arena;
        if let (Some(places), true) = (crate::geometry::column_pieces(arena, el), apart) {
            let mut clipped = false;
            crate::hit_test::clipping_ancestors(arena, el, |at, clip| {
                clipped = clip != 0 && crate::clip_path::clips_by_column(arena, at);
                !clipped
            });
            if clipped {
                return pieces.chunks(1).map(|piece| (places.get(piece[0].place).copied(), piece)).collect();
            }
        }
        vec![(None, pieces)]
    }
    // Of the `pieces` of `el`, those in `part`.
    fn keep_part(&self, el: NodeId, part: Option<Part>, pieces: &mut Vec<edges::Piece>) {
        let first = self.arena.on_first_line.get(&el).copied().unwrap_or(0);
        // (…how many of its lines' are before the last block it is broken around)
        let rest = || {
            let [before, _] = crate::hit_test::line_after_blocks(self.arena, el)?;
            Some(edges::lines_and_block_runs(self.arena, el, before).0.len())
        };
        let rest = if matches!(part, Some(Part::Rest(_))) { rest().unwrap_or(usize::MAX) } else { usize::MAX };
        pieces.retain(|piece| match part {
            Some(Part::Line(on)) => (piece.place < first) == on,
            Some(Part::Piece(at)) => piece.place == at,
            Some(Part::Rest(on)) => (piece.place >= rest) == on,
            None => true,
        });
    }
    // …its outline, over its content.
    fn paint_box_outline(&mut self, el: NodeId, part: Option<Part>) {
        let Some(s) = self.style(el, None).filter(|s| visible(s)) else { return };
        if self.skipped.node(self.arena, el) {
            return;
        }
        let Some((r, m)) = self.inked_frame(el, borders::outline_reach(&s)) else { return };
        let map = m.map_or(self.view.map, |m| affine_product(&self.view.map, &m));
        let mut pieces = edges::outlined_pieces(self.arena, el, &s, r, &map);
        self.keep_part(el, part, &mut pieces);
        for (at, pieces) in self.clipped_apart(el, &pieces, true) {
            self.clipped_at(el, at, m, false, |p| p.paint_outline(&s, pieces, &map));
        }
    }

    // A top layer element's `::backdrop` (backdrops.rs): its shadows, its background, its borders and its outline, clipped by
    // nothing.
    fn paint_backdrop(&mut self, el: NodeId) {
        let paints = |s: &ComputedValues| {
            background::has_background(s) || effects::filters_backdrop(s) || borders::has_borders(s) || borders::has_outline(s) || !s.get_effects().box_shadow.0.is_empty()
        };
        let Some(s) = self.style(el, Some("backdrop")).filter(|s| visible(s) && !s.get_box().clone_display().is_none() && paints(s)) else { return };
        let at = backdrop_box(self.arena, &s);
        let Some(m) = at.drawn_under().filter(|m| !singular(m)) else { return };
        let BackdropBox { rect, border, padding, .. } = at;
        let fill = |p: &mut Self| {
            // (…on the canvas it is drawn on, a group's own)
            let map = affine_product(&p.view.map, &m);
            let scale = map[0].hypot(map[1]).max(map[2].hypot(map[3]));
            let pieces = [edges::Piece::unbroken(&s, rect, border, padding)];
            p.list.cmds.extend([Cmd::Save, Cmd::Matrix(map)]);
            p.paint_outer_shadows(&s, &pieces, scale);
            p.paint_background(None, el, &s, &pieces, Some(m));
            p.paint_inset_shadows(&s, &pieces, scale);
            p.paint_borders(&s, &pieces, &map);
            p.paint_outline(&s, &pieces, &map);
            p.list.cmds.push(Cmd::Restore);
        };
        if effects::groups(&s) {
            let of = effects::Subject { el, of_box: false, s: &s, rect, m, map: affine_product(&self.view.map, &m), bbox: None };
            let reach = shadows::shadow_reach(&s).max(borders::image_reach(&s)).max(borders::outline_reach(&s));
            self.composite(&of, f64::from(s.get_effects().opacity), self.bounds(grown(rect, reach), m), fill);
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
                let rounded = crate::clip_path::rounded_content(p.arena, el).map(Region::rounded);
                let clip = rounded.or_else(|| overflows.then(|| Region::rect([x + left, y + top, cw, ch])));
                let at = [x + left + dx, y + top + dy];
                let image = if p.arena.sprites.held.is_some() || p.arena.get(el).is_some_and(|n| n.rendering_tag() == crate::content_images::TAG) {
                    let Some(tile) = p.content_tile(el, at, [dw, dh], m) else { return };
                    tile
                } else {
                    Cmd::Image(el, [at[0], at[1], dw, dh])
                };
                match clip {
                    Some(clip) => p.list.cmds.extend([Cmd::Save, Cmd::Clip(clip), image, Cmd::Restore]),
                    None => p.list.cmds.push(image),
                }
            }
        });
    }
    // The image its `content` shows (content_images.rs), or an element of a document no realm holds does, drawn at `at`, of `size`,
    // under `m`: None for one that draws nothing.
    fn content_tile(&mut self, el: NodeId, at: [f64; 2], size: [f64; 2], m: Option<[f64; 6]>) -> Option<Cmd> {
        let (arena, s) = (self.arena, self.style(el, None)?);
        let scale = crate::canvas::axes_scale(&m.map_or(self.view.map, |m| affine_product(&self.view.map, &m)));
        let brush = match arena.sprites.held.as_ref().and_then(|held| held.get(&el)) {
            Some(held) => images::Brush::image(&held.bitmap, &s, size, scale)?,
            None => arena.content_image(el, |image| images::source(image, crate::image_requests::NO_CORS)?.0.brush(arena, &s, size, scale))?,
        };
        let rings = edges::Rounded::square([at[0], at[1], size[0], size[1]]).rings();
        self.list.tiles.push(images::Tile { brush, from: [0.0; 2], scale: [1.0; 2], at, size, step: [None; 2] });
        Some(Cmd::Tile(self.list.tiles.len() - 1, rings, false))
    }
    // Where a replaced element's content is drawn in its `cw` x `ch` content box (CSS Images 3 §5.5, §5.6), `[x, y, w,
    // h]` from the box's corner: its natural size fitted as `object-fit` says — `fill` the box, `contain` and `cover`
    // keeping the ratio, `none` its own size, `scale-down` the smaller of those two — and placed by `object-position`.
    // An image's natural size its decoded one's, a canvas's its bitmap's, a video's its frame's; any other's the box's.
    fn object_rect(&mut self, el: NodeId, cw: f64, ch: f64) -> [f64; 4] {
        let Some(node) = self.arena.get(el) else { return [0.0, 0.0, cw, ch] };
        let natural = match node.rendering_tag() {
            crate::content_images::TAG => self.arena.content_image_size(el),
            "img" | "input" | "object" | "embed" => node.natural_size,
            "video" if self.arena.video_shows_poster(el) => self.arena.poster_size(el).map(|[w, h]| NaturalSize::sized(w, h)),
            "video" => self.arena.video_source_facts(el).0.map(|[w, h]| NaturalSize::sized(f64::from(w), f64::from(h))),
            "canvas" if node.natural_size.is_some() => node.natural_size,
            "canvas" => {
                let dim = |name: &str, default: f64| node.get_attr(name).and_then(crate::validity::parse_non_negative).map_or(default, |n| n as f64);
                Some(NaturalSize::sized(dim("width", 300.0), dim("height", 150.0)))
            }
            _ => None,
        };
        let fit = self.value(el, "object-fit", None).unwrap_or_default();
        // (…one of no ratio fills the box whatever it says, one of a ratio alone has no size to be drawn at: Chrome and Firefox)
        let Some(natural) = natural.filter(|n| n.ratio().is_some()).map(|n| n.zoomed(crate::geometry::zoom_of(self.arena, el))) else { return [0.0, 0.0, cw, ch] };
        let contained = natural.fitted([cw, ch], false);
        let (nw, nh) = natural.concrete();
        let own = if natural.width.is_some() || natural.height.is_some() { [nw, nh] } else { contained };
        let [dw, dh] = match fit.as_str() {
            "contain" => contained,
            "cover" => natural.fitted([cw, ch], true),
            "none" => own,
            "scale-down" => if own[0] < contained[0] { own } else { contained },
            _ => return [0.0, 0.0, cw, ch],
        };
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
        let Some(SvgFrame { content, map, clips, bounds }) = self.svg_frame(el) else { return };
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
        let inside = clips && (map[1] != 0.0 || map[2] != 0.0);
        let Some(document) = crate::svg_paint::document(arena, self.engine, el, map, self.view.canvas, limit, inside, &at) else { return };
        // (…None for one of nothing: a picture of that place all the same)
        objects.extend(document.masks.iter().map(|masked| self.svg_mask(masked).unwrap_or_else(|| (List::default(), masked.rect))));
        // (…its pixels the canvas's: no matrix of its own — nor its overflow's clip, but for its corners, where `limit` is
        // the clip's on whole pixels)
        let rounded = !upright || crate::clip_path::rounded_edges(arena, el).is_some();
        self.clipped(el, None, rounded, |p| {
            p.list.cmds.push(Cmd::Svg(p.list.svgs.len()));
            p.list.svgs.push(Svg { document, limit, objects });
        });
    }
    // …where that is drawn: None for one of no size, or that the painter cannot express the transform of.
    fn svg_frame(&self, el: NodeId) -> Option<SvgFrame> {
        let arena = self.arena;
        let content = crate::svg_geometry::content_box(arena, el).filter(|b| b[2] > 0.0 && b[3] > 0.0)?;
        let m = self.shown_matrix(el)?;
        let map = affine_product(&self.view.map, &m);
        let clips = crate::svg_geometry::clips_content(arena, el);
        let bounds = if clips {
            Some(if map[..4] == [1.0, 0.0, 0.0, 1.0] { snapped(&map, content).1 } else { transformed_bounds(&map, content) })
        } else {
            let drawn = self.styling_instances(|arena| crate::svg_geometry::content_rect(arena, el));
            drawn.map(|r| self.bounds(r, IDENTITY))
        };
        Some(SvgFrame { content, map, clips, bounds })
    }
    // The content of the `<foreignObject>` `el`, its `layers` in order, painted as a list of its own for the rectangle of
    // the canvas it shows in: its box, or, with a visible `overflow`, all it reaches. None where that is out of the frame,
    // or in twice as many surfaces as nest: what is in it can't be drawn in another's as a group's can (`groups_of`), so it
    // has room past theirs.
    fn paint_object(&mut self, page: &Page<'_>, el: NodeId, layers: &[usize]) -> Option<(List, [f64; 4])> {
        if self.view.surfaces >= 2 * SURFACES_NESTED {
            return None;
        }
        let clips = crate::svg_geometry::clips_content(self.arena, el);
        let reach = if clips {
            let r = crate::geometry::laid_out_box(self.arena, el)?;
            self.bounds(r, self.shown_matrix(el)?)
        } else {
            let groups = self.groups_in(page, layers);
            self.reached(page, layers, &groups, 0)?
        };
        self.apart(reach, |p| p.paint_layers(page, layers))
    }
    // The rectangle of the canvas around all that `layers` can ink, each in the `groups` named for it, whose filters from
    // `depth` on spread it: None for nothing.
    fn reached(&mut self, page: &Page<'_>, layers: &[usize], groups: &[Groups], depth: usize) -> Option<[f64; 4]> {
        let everywhere = self.everywhere();
        let mut reach: Option<[f64; 4]> = None;
        for (&i, groups) in layers.iter().zip(groups) {
            let mut inked: Option<[f64; 4]> = None;
            self.reached_by(page, i, everywhere, false, &mut |b| inked = Some(inked.map_or(b, |r| around(r, b))));
            let Some(inked) = inked else { continue };
            let spread = groups.filters.iter().rev().take_while(|&&at| at >= depth).fold(inked, |r, &at| self.spread_by(groups.of[at], r));
            reach = Some(reach.map_or(spread, |r| around(r, spread)));
        }
        reach
    }
    // …layer `i`, each rectangle of it told to `reaches` — its text's no more than its lines', where that is `measured`.
    fn reached_by(&mut self, page: &Page<'_>, i: usize, everywhere: [f64; 4], measured: bool, reaches: &mut impl FnMut([f64; 4])) {
        let Some(el) = page.drawn_by(i) else { return };
        if self.root == Some(el) {
            reaches(everywhere);
        }
        if let Some(m) = self.shown_matrix(el) {
            // (…its shadows, its border image and its outline with it)
            if let Some((r, s)) = crate::geometry::laid_out_box(self.arena, el).zip(crate::geometry::box_style(self.arena, el)) {
                let ink = match page.layers[i] {
                    Layer::Box(_) | Layer::Rest(_) => around(shadows::shadowed(&s, r), grown(r, borders::image_reach(&s))),
                    Layer::Outline(_) => grown(r, borders::outline_reach(&s)),
                    _ => r,
                };
                reaches(self.bounds(ink, m));
            }
        }
        let Some(content) = page.content(i) else { return };
        if let Some(line) = page.faded.get(&el) {
            let around = self.groups_of(Some(el)).len();
            let groups = self.groups_in(page, &line.layers);
            self.reached(page, &line.layers, &groups, around).into_iter().for_each(&mut *reaches);
        }
        for &(row, owner) in &content.rows {
            if let Some((band, m)) = self.run_frame(page.painted, row, owner, el) {
                let past = self.text_reach(owner);
                let ink = if measured { self.line_of(owner, band) } else { inked(band) };
                reaches(self.bounds(grown(ink, past), m));
            }
        }
        if let (Some(Replaced::Svg), Some(frame)) = (content.replaced, self.svg_frame(el)) {
            reaches(frame.bounds.unwrap_or(everywhere));
        }
    }
    // What the paint can reach, in the space `map` puts on the canvas: nothing of one that puts all of it on a line.
    fn reach_under(&self, map: &[f64; 6]) -> [f64; 4] {
        let [left, top, right, bottom] = self.view.reach;
        crate::canvas_path::invert(map).map_or([0.0; 4], |back| transformed_bounds(&back, [left, top, right - left, bottom - top]))
    }
    // What `paint` paints as a list of its own, for a surface the size of what of the rectangle `reach` of the canvas the
    // paint can reach: with it that rectangle, in whole pixels — None for one of nothing.
    fn apart(&mut self, reach: [f64; 4], paint: impl FnOnce(&mut Self)) -> Option<(List, [f64; 4])> {
        self.picture(overlap(self.view.reach, whole_pixels(reach)), paint)
    }
    // …for a surface of the rectangle of the canvas between these edges, out of the paint's reach or not.
    fn picture(&mut self, [left, top, right, bottom]: [f64; 4], paint: impl FnOnce(&mut Self)) -> Option<(List, [f64; 4])> {
        let (width, height) = (right - left, bottom - top);
        if !(width > 0.0 && height > 0.0) {
            return None;
        }
        let map = affine_product(&[1.0, 0.0, 0.0, 1.0, -left, -top], &self.view.map);
        let limit = moved_edges(self.view.limit, [-left, -top]);
        let surfaces = self.view.surfaces + 1;
        let outer = std::mem::replace(&mut self.view, View { map, canvas: [width, height], reach: [0.0, 0.0, width, height], limit, surfaces });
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
        let zoom = crate::geometry::zoom_of(self.arena, el);
        let map = affine_product(&to_canvas, &[zoom, 0.0, 0.0, zoom, x, y]);
        let (under, edge) = match crate::clip_path::rounded_content(self.arena, el) {
            Some(rings) => (to_canvas, Region::rounded(rings)),
            None if upright => (IDENTITY, Region::rect(bounds)),
            None => (to_canvas, Region::rect([x, y, w, h])),
        };
        self.clipped(el, m, true, |p| {
            p.list.cmds.extend([Cmd::Save, Cmd::Matrix(under), Cmd::Clip(edge), Cmd::Matrix(map), Cmd::Frame(p.list.frames.len()), Cmd::Restore]);
            let dark = p.dark(el);
            p.list.frames.push(Frame { container: el, view: View { map, canvas: p.view.canvas, reach, limit: p.view.limit, surfaces: p.view.surfaces }, dark, list: None });
        });
    }
    // The page's layers `order` names, in it: those of a box with a graphical effect — each a run of them, as such a box is a
    // stacking context — as a group.
    fn paint_layers(&mut self, page: &Page<'_>, order: &[usize]) {
        let groups = self.groups_in(page, order);
        self.paint_grouped(page, order, &groups, 0);
        self.list.clips(Vec::new());
    }
    fn groups_in(&mut self, page: &Page<'_>, order: &[usize]) -> Vec<Groups> {
        let arena = self.arena;
        let filters = |&el: &NodeId| crate::geometry::box_style(arena, el).is_some_and(|s| !s.get_effects().filter.0.is_empty());
        let mut filtering: FxHashMap<NodeId, bool> = FxHashMap::default();
        let groups = |of: Vec<NodeId>| {
            let filters = (0..of.len()).filter(|&depth| *filtering.entry(of[depth]).or_insert_with_key(filters)).collect();
            Groups { of, filters }
        };
        order.iter().map(|&i| self.groups_of(page.drawn_by(i))).map(groups).collect()
    }
    // …each of the layers in the `groups` named for it, outermost first, the first `depth` of them being painted.
    fn paint_grouped(&mut self, page: &Page<'_>, order: &[usize], groups: &[Groups], depth: usize) {
        let mut at = 0;
        while at < order.len() {
            let group = groups[at].of.get(depth);
            let run = groups[at..].iter().take_while(|g| g.of.get(depth) == group).count();
            let (layers, groups) = (&order[at..at + run], &groups[at..at + run]);
            at += run;
            let Some(&el) = group else {
                self.paint_each(page, layers);
                continue;
            };
            if let Some(ink) = self.reached(page, layers, groups, depth + 1) {
                let opacity = self.opacity_within(el, depth.checked_sub(1).map(|around| groups[0].of[around]));
                self.paint_group(el, opacity, ink, |p| p.paint_grouped(page, layers, groups, depth + 1));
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
            self.list.group(Group { opacity, ..Group::of(list, rect) });
        }
    }
    // What of `el`'s group shows in the group of `around`, the next one out that is painted: its opacity, and that of each
    // between the two that `groups_of` leaves out.
    fn opacity_within(&mut self, el: NodeId, around: Option<NodeId>) -> f64 {
        let arena = self.arena;
        let opacity = |el: NodeId| crate::geometry::box_style(arena, el).map_or(1.0, |s| f64::from(s.get_effects().opacity));
        let mut shown = opacity(el);
        let mut at = el;
        while shown > 0.0 {
            let Some(group) = crate::geometry::render_parent(arena, at).and_then(|p| self.grouped_by(p)).filter(|&g| Some(g) != around) else { break };
            shown *= opacity(group);
            at = group;
        }
        shown
    }
    // The boxes drawn as one picture `el` is, or is in, outermost first — as many as nest: in more, the innermost follows
    // the outermost ones, and those between them are its opacity's (`opacity_within`), their other effects left out, and what
    // they draw themselves each a picture of its own.
    fn groups_of(&mut self, el: Option<NodeId>) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut at = el;
        while let Some(group) = at.and_then(|el| self.grouped_by(el)) {
            out.push(group);
            at = crate::geometry::render_parent(self.arena, group);
        }
        let innermost = out.first().copied();
        out.reverse();
        let room = SURFACES_NESTED.saturating_sub(self.view.surfaces).max(1);
        if out.len() > room {
            out.truncate(room - 1);
            out.extend(innermost);
        }
        out
    }
    // The nearest of `el` and the boxes it is in drawn as one picture — inside a `<foreignObject>`, whose own is its `<svg>`'s
    // picture's to draw, as are those around it.
    fn grouped_by(&mut self, el: NodeId) -> Option<NodeId> {
        let arena = self.arena;
        let mut path = Vec::new();
        let mut at = Some(el);
        let found = loop {
            let Some(id) = at.filter(|&id| !arena.get(id).is_some_and(crate::svg_geometry::is_foreign_object)) else { break None };
            if let Some(&known) = self.grouped.get(&id) {
                break known;
            }
            let grouped = |s: &ComputedValues| effects::groups(s) || self.isolated.contains(&id);
            if crate::geometry::box_style(arena, id).is_some_and(|s| grouped(&s)) && crate::geometry::laid_out_box(arena, id).is_some() {
                self.grouped.insert(id, Some(id));
                break Some(id);
            }
            path.push(id);
            at = crate::geometry::render_parent(arena, id);
        };
        self.grouped.extend(path.into_iter().map(|id| (id, found)));
        found
    }
    fn paint_each(&mut self, page: &Page<'_>, order: &[usize]) {
        for &i in order {
            // (…of one split over a faded first line and the lines after it, what is on that, or what is not)
            let on_line = page.split.get(&i).map(|block| self.on_line == Some(*block));
            let part = on_line.map(Part::Line).or_else(|| page.pieces.get(&i).map(|&piece| Part::Piece(piece)));
            let el = match page.layers[i] {
                Layer::Box(el) => {
                    if self.root == Some(el) {
                        self.paint_root(page, el);
                    } else {
                        self.paint_box(page, el, part.or_else(|| page.rests.contains(&el).then_some(Part::Rest(false))));
                    }
                    // (…with the last piece of one broken over other columns, over all of them)
                    let pieces = page.pieces.get(&i).and_then(|_| crate::geometry::column_pieces(self.arena, el)).map_or(0, <[_]>::len);
                    if page.pieces.get(&i).is_none_or(|piece| piece + 1 == pieces) {
                        self.paint_column_rules(el);
                    }
                    continue;
                }
                Layer::Rest(el) => {
                    self.paint_box(page, el, Some(Part::Rest(true)));
                    continue;
                }
                Layer::Outline(el) => {
                    self.paint_box_outline(el, part);
                    continue;
                }
                Layer::Collapsed(el) => {
                    self.paint_collapsed(el);
                    continue;
                }
                Layer::Backdrop(el) => {
                    self.paint_backdrop(el);
                    continue;
                }
                Layer::BlockRun(_) => continue,
                Layer::Content(_) | Layer::Text(_) => page.drawn_by(i),
            };
            let Some((el, c)) = el.zip(page.content(i)) else { continue };
            match c.replaced {
                Some(Replaced::Bitmap) => self.paint_bitmap(el),
                Some(Replaced::Svg) => self.paint_svg(page, el),
                Some(Replaced::Frame) => self.paint_frame(el),
                None => {}
            }
            if c.replaced.is_some() {
                self.paint_highlights_over(el);
            }
            if c.first_line.is_some() || page.faded.contains_key(&el) {
                self.paint_first_line(page, c, el);
            } else if let Some(on) = on_line {
                let rows: Vec<_> = c.rows.iter().copied().filter(|(_, owner)| owner.first_line == on).collect();
                self.paint_runs(page.painted, &rows, el);
            } else {
                self.paint_runs(page.painted, &c.rows, el);
            }
        }
    }
    // The content of `el`, the block of a first line a `::first-line` styles: that line — over its background, with all that is on
    // it where it is `Faded` — then the rest.
    fn paint_first_line(&mut self, page: &Page<'_>, c: &Content, el: NodeId) {
        let (first, rest): (Vec<_>, Vec<_>) = c.rows.iter().copied().partition(|(_, owner)| owner.first_line);
        let draw = |p: &mut Self| {
            if let Some(rect) = c.first_line {
                p.paint_line_background(page, el, rect);
            }
            p.paint_runs(page.painted, &first, el);
        };
        match page.faded.get(&el) {
            Some(line) => self.group(line.opacity, self.everywhere(), |p| {
                draw(p);
                let around = p.groups_of(Some(el)).len();
                let groups = p.groups_in(page, &line.layers);
                let outer = p.on_line.replace(el);
                p.paint_grouped(page, &line.layers, &groups, around);
                p.on_line = outer;
            }),
            None => draw(self),
        }
        self.paint_runs(page.painted, &rest, el);
    }
    // The background the first line of `el`, laid out at `rect`, has of its `::first-line`.
    fn paint_line_background(&mut self, page: &Page<'_>, el: NodeId, [x, y, w, h]: [f64; 4]) {
        if !self.visible(el, None) || self.skipped.contents_of(self.arena, el) {
            return;
        }
        let Some((_, s)) = self.style(el, None).and_then(|own| self.engine.first_line_around(self.arena, el, &own)) else { return };
        let [sx, sy] = crate::geometry::shift_below(self.arena, el);
        let rect = [x - sx, y - sy, w, h];
        let Some(m) = self.shown_under(el, rect) else { return };
        let map = m.map_or(self.view.map, |m| affine_product(&self.view.map, &m));
        let piece = edges::Piece::unbroken(&s, edges::on_pixels(rect, &map), [0.0; 4], [0.0; 4]);
        self.clipped(el, m, true, |p| p.paint_background(Some(page), el, &s, &[piece], m));
    }

    // The text in `el` — its own and its descendants', or what of that is on a first line its `::first-line` styles — as one
    // shape.
    fn paint_text_of(&mut self, page: &Page<'_>, el: NodeId, first_line: bool) {
        let was = std::mem::replace(&mut self.stencil, true);
        if self.texts_in.is_none() {
            self.texts_in = Some(self.texts_by_box(page));
        }
        for i in self.texts_in.as_ref().and_then(|texts| texts.get(&el)).cloned().unwrap_or_default() {
            if let Some((id, content)) = page.drawn_by(i).zip(page.content(i)) {
                let rows: Vec<_> = content.rows.iter().copied().filter(|(_, owner)| owner.first_line || !first_line).collect();
                self.paint_runs(page.painted, &rows, id);
            }
        }
        self.list.clips(Vec::new());
        self.stencil = was;
    }
    // The layers of text in each box whose background, or its first line's, is clipped to it.
    fn texts_by_box(&mut self, page: &Page<'_>) -> FxHashMap<NodeId, Vec<usize>> {
        let mut clips: FxHashMap<NodeId, bool> = FxHashMap::default();
        let mut out: FxHashMap<NodeId, Vec<usize>> = FxHashMap::default();
        for i in 0..page.layers.len() {
            let Some(id) = page.drawn_by(i).filter(|_| page.content(i).is_some()) else { continue };
            for at in std::iter::successors(Some(id), |&at| crate::geometry::render_parent(self.arena, at)) {
                if *clips.entry(at).or_insert_with(|| {
                    let own = self.style(at, None);
                    own.is_some_and(|s| background::is_through_text(&s) || self.engine.first_line_around(self.arena, at, &s).is_some_and(|(_, first)| background::is_through_text(&first)))
                }) {
                    out.entry(at).or_default().push(i);
                }
            }
        }
        out
    }
    // Where the piece `row` of `box_owner`'s paints: the band it can ink — its advance, and the ascent and descent slack
    // of `BAND` ems either side of its baseline — and the matrix it is drawn under, which puts it in the viewport; None for
    // one that paints nothing.
    fn run_frame(&mut self, painted: &Painted, row: usize, owner: Owner, box_owner: NodeId) -> Option<([f64; 4], [f64; 6])> {
        crate::geometry::laid_out_box(self.arena, box_owner)?;
        let r = painted.row(row);
        // The piece was recorded in DOCUMENT coordinates by the flow; the shift of what the box holds is the same a Range's
        // rects have, so one subtraction puts it in the frame with them — inner scrollers, the box itself among them, and
        // sticky included.
        // (…a vertical piece's along its line, drawn under the matrix that turns its line onto the page, the shift taken
        // with that matrix's translation)
        let [sx, sy] = crate::geometry::shift_below(self.arena, box_owner);
        let turn = <[f64; 6]>::try_from(&r[10..16]).ok().filter(|t| *t != IDENTITY);
        let (x, baseline) = if turn.is_some() { (r[0], r[2]) } else { (r[0] - sx, r[2] - sy) };
        let m = self.shown_matrix(box_owner)?;
        let m = turn.map_or(m, |[a, b, c, d, e, f]| affine_product(&m, &[a, b, c, d, e - sx, f - sy]));
        let em = self.style(owner.element, owner.pseudo).map_or(16.0, |s| drawn_em(self.arena, &s));
        Some(([x, baseline - BAND * em, if r[3] != 0.0 { r[3] } else { 1.0 }, 2.0 * BAND * em], m))
    }

    // The element a piece is written in, as the painter reads its style; None for a piece of no element.
    fn owner(&self, painted: &Painted, row: usize) -> Option<Owner> {
        let r = painted.row(row);
        let node = NodeId::from_i64(r[5] as i64).filter(|_| r[5] >= 0.0)?;
        let n = self.arena.get(node)?;
        let (element, pseudo) = match n.generated_of {
            Some((origin, which)) if usize::from(which) != FIRST_LETTER => (origin, Some(crate::dom::GENERATED_NAMES[usize::from(which)])),
            _ => (node, None),
        };
        // (…a control's placeholder drawn in its `::placeholder`)
        if r[6] == IN_PLACEHOLDER {
            return Some(Owner { pseudo: Some("placeholder"), ..Owner::of(element) });
        }
        Some(Owner { node, element, pseudo, first_line: r[6] == IN_FIRST_LINE, ellipsis: r[6] == AN_ELLIPSIS })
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
// The rectangle the glyphs of a piece of that band ink, which reach past their advances: a slanted one's top, a swash.
fn inked([x, y, w, h]: [f64; 4]) -> [f64; 4] {
    [x - h / 2.0, y, w + h, h]
}
// The rectangle `by` outside `r` on every side.
fn grown([x, y, w, h]: [f64; 4], by: f64) -> [f64; 4] {
    [x - by, y - by, w + 2.0 * by, h + 2.0 * by]
}
// Whether a box of style `s` draws anything of its own (`Painter::visible`).
fn visible(s: &ComputedValues) -> bool {
    s.get_inherited_box().visibility == style::computed_values::visibility::T::Visible
}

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
fn snapped(map: &[f64; 6], rect: [f64; 4]) -> ([f64; 6], [f64; 4]) {
    let [x, y, w, h] = edges::snapped(rect, [map[4], map[5]]);
    let (left, top) = (x + map[4], y + map[5]);
    ([1.0, 0.0, 0.0, 1.0, left - rect[0], top - rect[1]], [left, top, w, h])
}

// A SINGULAR matrix collapses the box onto a line — a `rotateX(90deg)` seen edge-on — and a box with no area paints
// nothing. The canvas would still ink the degenerate rect as a hairline.
fn singular(m: &[f64; 6]) -> bool {
    m[0] * m[3] - m[1] * m[2] == 0.0
}
// The axis-aligned bounds a transformed box lands in — only to decide whether it is worth drawing.
pub(crate) fn transformed_bounds(m: &[f64; 6], r: [f64; 4]) -> [f64; 4] {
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
// have in common; those moved; and the rectangle around two rectangles.
fn whole_pixels([x, y, w, h]: [f64; 4]) -> [f64; 4] {
    [x.floor(), y.floor(), (x + w).ceil(), (y + h).ceil()]
}
fn moved_edges([left, top, right, bottom]: [f64; 4], [dx, dy]: [f64; 2]) -> [f64; 4] {
    [left + dx, top + dy, right + dx, bottom + dy]
}
fn overlap(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}
fn around(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    let (x, y) = (a[0].min(b[0]), a[1].min(b[1]));
    [x, y, (a[0] + a[2]).max(b[0] + b[2]) - x, (a[1] + a[3]).max(b[1] + b[3]) - y]
}

// `Canvas` in a light colour scheme and in a dark one, as the style engine has it.
const CANVAS: [[u8; 3]; 2] = [[255; 3], [30; 3]];

// Where an outer `<svg>`'s content is drawn: its content box, the map from the viewport to the canvas it is drawn under,
// whether its overflow clips it, and the rectangle of the canvas its content can ink, None for one nothing bounds.
struct SvgFrame {
    content: [f64; 4],
    map: [f64; 6],
    clips: bool,
    bounds: Option<[f64; 4]>,
}

// What a replaced element's box holds.
#[derive(Clone, Copy)]
enum Replaced {
    // The bitmap an `<img>`, an `<input type=image>`, a `<canvas>`, a `<video>` (its poster frame, or its video's) may have —
    // or an `<object>` or an `<embed>`, where it shows an image.
    Bitmap,
    // An `<svg>`'s graphics.
    Svg,
    // The document of a frame: an `<iframe>`, a `<frame>`, an `<object>` or an `<embed>` that holds one.
    Frame,
}
fn replaced(arena: &RealmArena, id: NodeId) -> Option<Replaced> {
    let n = arena.get(id)?;
    if n.rendering_tag() == crate::content_images::TAG {
        return Some(Replaced::Bitmap);
    }
    if crate::svg_geometry::is_viewport(n) {
        return Some(Replaced::Svg);
    }
    if arena.frame_realm(id).is_some() {
        return Some(Replaced::Frame);
    }
    let bitmap = n.is_html_named("img") || n.is_html_named("canvas") || n.is_html_named("video") || (n.is_html_named("input") && n.input_type() == "image") || (n.is_plugin() && arena.shows_image(id));
    bitmap.then_some(Replaced::Bitmap)
}

// The page to paint: its layers — every laid-out box, and the CONTENT each box owns — and, of those in a
// `<foreignObject>`, each one's in the order they paint, which its `<svg>`'s picture takes.
struct Page<'a> {
    painted: &'a Painted,
    layers: Vec<Layer>,
    contents: FxHashMap<NodeId, Content>,
    // …of a text drawn in its own turn, after the boxes before it (`Layer::Text`), the box it is in.
    text_boxes: FxHashMap<NodeId, NodeId>,
    inside: FxHashMap<NodeId, Vec<usize>>,
    // The first lines an `opacity` of their `::first-line`'s fades, each by its block — and the layers some of which is on one of
    // those, painted once with it and once without.
    faded: FxHashMap<NodeId, Faded>,
    split: FxHashMap<usize, NodeId>,
    // The layers that are one piece of a box broken over columns, and which.
    pieces: FxHashMap<usize, usize>,
    // The inline boxes what is after whose last block is a layer of its own (`Layer::Rest`).
    rests: FxHashSet<NodeId>,
}
// What is drawn of a box in several pieces, in one turn: those on the first line it is split over, or those that are not
// (`Page::split`), one of those over columns (`Page::pieces`), or those after the blocks it is broken around, or those before
// (`Page::rests`).
#[derive(Clone, Copy)]
enum Part {
    Line(bool),
    Piece(usize),
    Rest(bool),
}
// A first line drawn as one picture, all that is on it (CSS Pseudo-Elements 4 §2.1: a box around it) — Firefox's, where Chrome
// leaves the opacity out: how opaque, and the layers on it but its block's own text, in the order they paint.
struct Faded {
    opacity: f64,
    layers: Vec<usize>,
}
// A box's content: its text pieces, what it holds as a replaced element's, and the box of its first line where a
// `::first-line` gives that a background.
#[derive(Default)]
struct Content {
    first_line: Option<[f64; 4]>,
    rows: Vec<(usize, Owner)>,
    replaced: Option<Replaced>,
}

impl Page<'_> {
    // The element layer `i` is drawn with, whose transforms, clips and effects it has: none for a backdrop's.
    fn drawn_by(&self, i: usize) -> Option<NodeId> {
        drawn_by(self.layers[i], &self.text_boxes)
    }
    // …and the content it draws, where it is one of content.
    fn content(&self, i: usize) -> Option<&Content> {
        match self.layers[i] {
            Layer::Content(id) | Layer::Text(id) => self.contents.get(&id),
            _ => None,
        }
    }
    // Whether layer `i` is painted in its own turn, some of it at least: what of it is on a faded first line is its line's.
    fn in_own_turn(&mut self, arena: &RealmArena, i: usize) -> bool {
        let Some(el) = self.drawn_by(i) else { return true };
        // (…the outermost box around it, itself included, that is no inline one — an image is none — and whether that is part of a
        // line, whole: an atomic one on it, or a float or an out-of-flow one written on it, wherever it is)
        let mut holder: Option<(NodeId, bool)> = None;
        let mut at = el;
        loop {
            let Some(style) = crate::geometry::box_style(arena, at) else { return true };
            if !crate::style::in_line(arena, at, &style) || arena.get(at).and_then(|n| crate::geometry::laid(arena, n)).is_some() {
                let display = arena.get(at).map(|n| style.get_box().walk_display(n.rendering_tag()));
                let out_of_flow = style.get_box().clone_float() != Float::None || style.get_box().clone_position().is_absolutely_positioned();
                holder = Some((at, out_of_flow || display.is_some_and(|d| d.outside() == DisplayOutside::Inline)));
            }
            let Some(parent) = crate::geometry::render_parent(arena, at) else { return true };
            at = parent;
            if !self.faded.contains_key(&at) {
                continue;
            }
            // (…how much of it is on the line: all, some or none)
            let (on, off) = match holder {
                Some((_, false)) => (false, true),
                Some((holder, _)) => {
                    let on = arena.get(holder).and_then(|n| crate::geometry::laid(arena, n)).is_some_and(|b| b.on_first_line);
                    (on, !on)
                }
                None if self.content(i).is_some() => {
                    let mut rows = self.content(i).into_iter().flat_map(|c| &c.rows).map(|(_, owner)| owner.first_line);
                    (rows.clone().any(|first| first), rows.any(|first| !first))
                }
                None => {
                    let pieces = arena.get(el).and_then(|n| crate::geometry::line_frags(arena, n)).map_or(0, <[_]>::len);
                    let first = arena.on_first_line.get(&el).copied().unwrap_or(0);
                    (first > 0, first < pieces)
                }
            };
            if !on {
                continue;
            }
            if let Some(line) = self.faded.get_mut(&at) {
                line.layers.push(i);
            }
            if !off {
                return false;
            }
            self.split.insert(i, at);
        }
    }
}

fn drawn_by(layer: Layer, text_boxes: &FxHashMap<NodeId, NodeId>) -> Option<NodeId> {
    match layer {
        Layer::Box(el) | Layer::Content(el) | Layer::Outline(el) | Layer::Collapsed(el) | Layer::Rest(el) => Some(el),
        Layer::Text(text) => text_boxes.get(&text).copied(),
        Layer::BlockRun(_) | Layer::Backdrop(_) => None,
    }
}

// The `<foreignObject>` a layer's element is, or is inside — none for one in the top layer, which paints over the page.
fn foreign_object_of(arena: &RealmArena, drawn_by: Option<NodeId>) -> Option<NodeId> {
    std::iter::successors(drawn_by, |&at| crate::geometry::render_parent(arena, at))
        .find(|&at| arena.get(at).is_some_and(crate::svg_geometry::is_foreign_object))
}

// What a document is painted on: the canvas of its own, a page's; a frame, in a container whose used colour scheme is dark or
// not; or nothing, an SVG image's.
#[derive(Clone, Copy)]
enum On {
    Page,
    Frame { dark: bool },
    Nothing,
}

// The display list of the document of realm `cid`, whose state `arena` holds, in the `view` it is painted in.
fn display_list(arena: &RealmArena, engine: &mut StyleEngine, painted: &Painted, prior: Option<&crate::walk::Prior>, highlights: Option<&Highlights>, cid: i32, view: View, on: On, now: f64) -> List {
    let root = arena.realm_document(cid).and_then(|doc| arena.first_element_child(doc));
    let mut p = Painter { arena, engine, now, view, list: List::under(view.map), skipped: Default::default(), cid, root, propagated: None, grouped: Default::default(), isolated: Default::default(), boxes: Default::default(), within: None, cut: Vec::new(), blurs: HashMap::new(), stencil: false, texts_in: None, baselines: None, on_line: None, highlights, highlight_styles: HashMap::new() };
    p.paint_canvas(on);
    let elided = p.elided(painted);
    let painted = elided.as_ref().unwrap_or(painted);

    // The layers, in the order they paint.
    let mut layers: Vec<Layer> = Vec::new();
    let mut contents: FxHashMap<NodeId, Content> = FxHashMap::default();
    fn content<'c>(layers: &mut Vec<Layer>, contents: &'c mut FxHashMap<NodeId, Content>, el: NodeId) -> &'c mut Content {
        contents.entry(el).or_insert_with(|| {
            layers.push(Layer::Content(el));
            Content::default()
        })
    }
    for (row, text) in painted.texts.iter().enumerate() {
        let Some(owner) = p.owner(painted, row) else { continue };
        // (…a piece of nothing but white space draws nothing — JavaScript's `\S`, which the BOM is no match for — but a line
        // through or under it, or a highlight on it)
        let blank = text.iter().all(|&u| char::from_u32(u32::from(u)).is_some_and(|c| c.is_whitespace() || c == '\u{feff}'));
        if blank && !p.is_highlighted(painted, row) && p.decorations(owner).is_empty() {
            continue;
        }
        let drawn_with = painted.with.get(&row).map_or(owner, |&el| Owner::of(el));
        if let Some(box_owner) = p.box_owner(drawn_with) {
            content(&mut layers, &mut contents, box_owner).rows.push((row, owner));
        }
    }
    // (…the text after a box in the one they are in over that, as a hit has it: each in its own turn — but of a block whose first
    // line is drawn apart, or whose boxes are all a `<br>`'s, which draw nothing)
    let drawn = |&c: &NodeId| !arena.get(c).is_some_and(|n| n.is_html_named("br") && crate::geometry::laid(arena, n).is_none());
    let mut text_boxes = FxHashMap::default();
    let mixed: Vec<NodeId> = contents.keys().copied().filter(|&el| crate::geometry::box_children(arena, el).iter().any(drawn) && painted.first_lines.iter().all(|line| line.block != el)).collect();
    if !mixed.is_empty() {
        let painting = crate::hit_test::Painting::new(arena, Some(&*p.engine));
        arena.with_text(prior, |g| {
            for el in mixed {
                let rows = contents.get_mut(&el).map(|content| std::mem::take(&mut content.rows)).unwrap_or_default();
                for row in rows {
                    let text = painted.places(row.0).and_then(|(run, [from, _])| arena.text_of_run(g, run, from));
                    let text = text.filter(|&text| painting.follows_a_box(text, el));
                    if let Some(text) = text && text_boxes.insert(text, el).is_none() {
                        layers.push(Layer::Text(text));
                    }
                    contents.entry(text.unwrap_or(el)).or_default().rows.push(row);
                }
            }
        });
    }
    let mut faded = FxHashMap::default();
    for &FirstLine { block, rect } in &painted.first_lines {
        let Some((_, style)) = p.style(block, None).and_then(|own| p.engine.first_line_around(p.arena, block, &own)) else { continue };
        if background::has_background(&style) {
            content(&mut layers, &mut contents, block).first_line = Some(rect);
        }
        // (…not one of a block in the one whose `::first-line` it is, which nothing fades: Chrome, Firefox)
        let opacity = p.engine.first_line_style(block).map_or(1.0, |own| f64::from(own.get_effects().opacity));
        if opacity < 1.0 {
            content(&mut layers, &mut contents, block);
            faded.insert(block, Faded { opacity, layers: Vec::new() });
        }
    }
    // (…and the boxes blended with what is behind them, those that show it filtered, and those drawn through a `<filter>`)
    let mut rests = FxHashSet::default();
    let (mut blended, mut through, mut referring) = (Vec::new(), Vec::new(), Vec::new());
    if let Some(root) = root {
        // (…in tree order, a shadow tree before its host's children; the root's box is under them all: below)
        let mut stack = vec![root];
        while let Some(n) = stack.pop() {
            if crate::geometry::laid_out_box(arena, n).is_some() {
                if n != root {
                    layers.push(Layer::Box(n));
                }
                // (…but of one whose lines a faded `::first-line` splits)
                if painted.first_lines.is_empty() && crate::hit_test::line_after_blocks(arena, n).is_some() {
                    layers.push(Layer::Rest(n));
                    rests.insert(n);
                }
                if let Some(s) = crate::geometry::box_style(arena, n) {
                    if borders::has_outline(&s) {
                        layers.push(Layer::Outline(n));
                    }
                    if tables::is_collapsing(arena, n, &s) {
                        layers.push(Layer::Collapsed(n));
                    }
                    if effects::blends(&s) {
                        blended.push(n);
                    }
                    if effects::filters_backdrop(&s) {
                        through.push(n);
                    }
                    if effects::refers(&s) {
                        referring.push(n);
                    }
                }
                if let Some(replaced) = replaced(arena, n) {
                    content(&mut layers, &mut contents, n).replaced = Some(replaced);
                }
            }
            let node = arena.get(n);
            let shadow = node.and_then(|n| n.shadow_root).map(|sr| arena.element_children(sr)).unwrap_or_default();
            let children = arena.element_children(n);
            // (…and its `::before` and `::after`, boxes as any other, and the parts of a customizable select, and a `<details>`'s content)
            let generated = |which: usize| node.and_then(|n| n.pseudo_box(which));
            stack.extend([PICKER, PICKER_ICON, AFTER, DETAILS_CONTENT].into_iter().filter_map(generated));
            stack.extend(children.into_iter().rev());
            stack.extend(shadow.into_iter().rev());
            stack.extend([FIRST_LETTER, BEFORE, CHECKMARK].into_iter().filter_map(generated));
            // (…the images in one, and in its `::marker`)
            if !arena.content_images.borrow().is_empty() {
                let holders = [node, generated(MARKER).and_then(|marker| arena.get(marker))];
                stack.extend(holders.into_iter().flatten().flat_map(|holder| holder.image_boxes(arena)));
            }
        }
    }
    let mut isolated = FxHashSet::default();
    let mut pieces = FxHashMap::default();
    let order = {
        let mut painting = crate::hit_test::Painting::new(arena, Some(&*p.engine));
        // (…and the `::backdrop` of each element in the top layer)
        layers.extend(painting.backdrops().into_iter().map(Layer::Backdrop));
        let mut order = painting.sort(&layers);
        if !arena.column_gaps.is_empty() {
            for (i, piece) in painting.by_column(&layers, &std::mem::take(&mut order)) {
                order.push(piece.map_or(i, |_| layers.len()));
                if let Some(piece) = piece {
                    pieces.insert(layers.len(), piece);
                    layers.push(layers[i]);
                }
            }
        }
        if !(blended.is_empty() && through.is_empty()) {
            isolated = isolated_by(arena, &painting, root, !matches!(on, On::Page), &blended, &through);
        }
        order
    };
    // (…the root's group the canvas itself where that is opaque: what is under it shows nowhere)
    if let Some(root) = root.filter(|root| isolated.contains(root)) {
        let opaque = |p: &mut Painter<'_>, el: NodeId| p.style(el, None).is_some_and(|s| s.resolve_color(&s.get_background().background_color).alpha >= 1.0);
        if p.canvas_source(root).is_some_and(|el| opaque(&mut p, el)) {
            isolated.remove(&root);
        }
    }
    p.isolated = isolated;
    let mut inside: FxHashMap<NodeId, Vec<usize>> = FxHashMap::default();
    let mut own = order;
    // (…first of all: CSS 2.1 appendix E.2, steps 1 and 2)
    if let Some(root) = root.filter(|&root| crate::geometry::laid_out_box(arena, root).is_some()) {
        own.insert(0, layers.len());
        layers.push(Layer::Box(root));
    }
    if arena.foreign_laid {
        own.retain(|&i| match foreign_object_of(arena, drawn_by(layers[i], &text_boxes)) {
            Some(object) => {
                inside.entry(object).or_default().push(i);
                false
            }
            None => true,
        });
    }
    let mut page = Page { painted, layers, contents, text_boxes, inside, faded, split: FxHashMap::default(), pieces, rests };
    if !page.faded.is_empty() {
        own.retain(|&i| page.in_own_turn(arena, i));
    }
    p.measure(&page, &referring);
    p.paint_layers(&page, &own);
    p.list
}

// The display list of a document no realm holds (svg_image.rs), which `map` takes from its viewport to a picture of `w` × `h`
// pixels, on nothing: the picture is transparent where it draws none.
pub(crate) fn list_apart(arena: &RealmArena, engine: &mut StyleEngine, painted: &Painted, map: [f64; 6], [w, h]: [f64; 2]) -> List {
    let cid = arena.cur();
    display_list(arena, engine, painted, None, None, cid, View::of(map, [w, h]), On::Nothing, 0.0)
}
// Whether the box of the root `root` of such a document has more to it than a background colour.
pub(crate) fn is_decorated(arena: &RealmArena, root: NodeId) -> bool {
    let Some(s) = crate::style::primary_style(arena, root) else { return false };
    let none = |v: &style::values::computed::LengthPercentage| v.to_length().is_some_and(|v| v.px() == 0.0);
    let (padding, margin) = (s.get_padding(), s.get_margin());
    let moved = [&margin.margin_top, &margin.margin_right, &margin.margin_bottom, &margin.margin_left].into_iter().any(|m| !matches!(m, style::values::generics::length::GenericMargin::LengthPercentage(v) if none(v)));
    moved
        || ![&padding.padding_top, &padding.padding_right, &padding.padding_bottom, &padding.padding_left].into_iter().all(|p| none(&p.0))
        || borders::has_borders(&s)
        || borders::has_outline(&s)
        || background::has_images(&s)
        || !s.get_effects().box_shadow.0.is_empty()
        || masks::has_mask(&s)
        || crate::clip_path::rounds_corners(&s)
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "paintPage", paint_page);
    crate::dom::register(scope, ns, "paintRuns", paint_runs);
}

// The display list of the document of realm `cid` in its `view` (`display_list`), with the text the last pass that paints
// placed, which it takes, and those of the documents its frames hold.
fn list_of(scope: &mut v8::PinScope<'_, '_>, cid: i32, view: View, on: On) -> Option<List> {
    let now = crate::dom::dom(scope).arena.timeline_time(cid);
    let highlights = Highlights::of(scope, cid);
    let mut painted = None;
    // (…again once told the faces it asked for that no walk had: those of an `<svg>`'s text the layout never measures — a
    // `<clipPath>`'s, a `<mask>`'s, one no geometry was read of: font_resolve.rs `teach_style_faces`)
    for last in [false, true] {
        let d = crate::dom::dom(scope);
        let (engine, arena) = (d.styles.get_mut(&cid)?, d.arena.enter_known(cid)?);
        let prior = d.walk_reuse.get(&cid).and_then(|r| r.last());
        // (…what the paint's own recording pass placed, taken: none where it laid nothing out)
        let painted = painted.get_or_insert_with(|| arena.painted.take().unwrap_or_default());
        let mut list = crate::deep_stack::on_deep_stack(|| display_list(arena, engine, painted, prior, highlights.as_ref(), cid, view, on, now));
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
        crate::dom::style_op(scope, cid, |scope| frame.list = list_of(scope, cid, frame.view, On::Frame { dark: frame.dark }));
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
    let view = View::of([1.0, 0.0, 0.0, 1.0, dx, dy], [width, height]);
    let Some(list) = list_of(scope, cid, view, On::Page) else { return };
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
    // (…but the white space, which nothing is drawn for)
    let (texts, rows): (Vec<_>, Vec<_>) = painted.texts.iter().zip(painted.rows.chunks_exact(ROW)).filter(|(text, _)| !text.is_empty()).unzip();
    let rows: v8::Local<v8::Value> = crate::dom::f64_array(scope, &rows.concat()).into();
    let texts: Vec<v8::Local<v8::Value>> = texts
        .into_iter()
        .map(|t| v8::String::new_from_two_byte(scope, t, v8::NewStringType::Normal).map_or_else(|| v8::undefined(scope).into(), Into::into))
        .collect();
    let texts: v8::Local<v8::Value> = v8::Array::new_with_elements(scope, &texts).into();
    rv.set(v8::Array::new_with_elements(scope, &[rows, texts]).into());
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

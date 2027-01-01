// The LAYOUT of a `<text>` (SVG 2 §11.5): where each of its characters is, in the text's user space, which its bounding box, its
// client rects, SVGTextContentElement (svg_text.rs), the hit test and the painter (svg_paint.rs) read.
//
// Its characters are those of every rendered descendant, white space collapsed and trimmed as the element they are in says
// (`white-space`, and `xml:space="preserve"`), set on a baseline from the origin as a line of CSS's is — several, where
// `white-space` keeps a line feed (§11.6) — in the faces and with the spacing an HTML run of the element would be measured
// (font.rs `measure_run`), each chunk of them in visual order (UAX #9). Then the attributes: `dx` and `dy` move what follows,
// `textLength` spreads or stretches the characters of its element, an absolute `x` or `y` starts a chunk, which `text-anchor`
// anchors on the side its `direction` starts, and a `<textPath>`'s are set along its path. The order is §11.5's.
//
// (Chrome 158: `svg` at 16px Liberation Sans from (120, 50) is (120, 36) 24.906 by 17; ` hi  there ` anchored `middle` at 150
// with a 2px spacing at 20px is 82.719 wide from 108.641; `Hi <tspan font-size=30>there</tspan>` anchored `middle` at 200, 115
// at 20px is 161.72, 88 76.56 by 33, its `<tspan>` 51.67 by 33; two `<tspan x=100>`s, the second of `dy=22`, anchored
// `middle`, 72.195, 2 55.936 by 44.)

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;

use style::logical_geometry::WritingModeProperty;
use style::properties::ComputedValues;
use unicode_bidi::Level;

use crate::deep_stack::on_deep_stack;
use crate::dom::{NodeData, NodeId, NodeKind, RealmArena};
use crate::svg_geometry::{apply, boxless, font_size, invert, is_svg, misplaced, placed, px, rendered_text, scale_of, style, union_points, zoom_of, Affine, TextPath, Zoom, NOT_RENDERED};
use crate::svg_lengths::Lengths;

// A stretch of a `<text>`'s characters set in one go: the element whose font and paint draw them, where its left edge is
// on its baseline in the text's user space, the angle its glyphs' line is turned by, its advance, its ascent and descent, its
// letter and word spacing, the text node its characters are of and where in it each is, and whether it is `part`'s (every
// one where none is given).
pub(crate) struct Fragment {
    pub(crate) owner: NodeId,
    pub(crate) chars: Vec<u16>,
    pub(crate) x: f64,
    // …the baseline its glyphs stand on, `baseline` above the one they are aligned by.
    pub(crate) y: f64,
    pub(crate) baseline: f64,
    pub(crate) rotate: f64,
    pub(crate) advance: f64,
    // How many times its glyphs' own advance that is (`lengthAdjust="spacingAndGlyphs"`).
    pub(crate) stretch: f64,
    pub(crate) face: crate::walk::Face,
    pub(crate) size: f64,
    pub(crate) spacing: [f64; 2],
    pub(crate) text: NodeId,
    pub(crate) offsets: Vec<u32>,
    pub(crate) asc: f64,
    pub(crate) desc: f64,
    pub(crate) in_part: bool,
    // Whether it reads right to left, whether it is a character upright in a vertical line, and whether it is off its path, and
    // so not rendered.
    pub(crate) rtl: bool,
    pub(crate) upright: bool,
    pub(crate) hidden: bool,
}
impl Fragment {
    // The map from its glyphs' space — its left edge on the baseline the origin — to the text's user space.
    pub(crate) fn map(&self) -> Affine {
        let (sin, cos) = self.rotate.to_radians().sin_cos();
        [cos, sin, -sin, cos, self.x, self.y]
    }
    // …and whether the point is in its cells, turned as they are.
    pub(crate) fn holds(&self, [x, y]: [f64; 2]) -> bool {
        invert(&self.map()).is_some_and(|inv| {
            let [x, y] = apply(&inv, x, y);
            (0.0..=self.advance).contains(&x) && (-self.asc..=self.desc).contains(&y)
        })
    }
    pub(crate) fn bbox(&self) -> Option<[f64; 4]> {
        if self.rotate == 0.0 {
            return Some([self.x, self.y - self.asc, self.x + self.advance, self.y + self.desc]);
        }
        union_points(self.cells().map(|(x, y)| [x, y]).into_iter())
    }
    // The corners of its cells, one after another round them.
    pub(crate) fn cells(&self) -> [(f64, f64); 4] {
        let m = self.map();
        [[0.0, -self.asc], [self.advance, -self.asc], [self.advance, self.desc], [0.0, self.desc]].map(|[x, y]| {
            let [x, y] = apply(&m, x, y);
            (x, y)
        })
    }
}

const SPACE: u16 = b' ' as u16;
const TAB: u16 = b'\t' as u16;
const LINE_FEED: u16 = b'\n' as u16;
const CARRIAGE_RETURN: u16 = b'\r' as u16;

// What a character's own `x`, `y`, `dx`, `dy` and `rotate` say of it (SVG 2 §11.4), each where one is given.
#[derive(Clone, Copy, Default)]
struct Position([Option<f64>; 5]);
const POSITIONS: [&str; 5] = ["x", "y", "dx", "dy", "rotate"];

// A stretch of the text: its characters, the text node they are of and where in it each is, the element whose font draws
// them, whether it is `part`'s, and whether each of its clusters is placed by itself — in an element of a `textLength`, or
// on a path.
struct Stretch {
    chars: Vec<u16>,
    text: NodeId,
    offsets: Vec<u32>,
    owner: NodeId,
    in_part: bool,
    apart: bool,
}
// How an element gives its characters a length: its `textLength`, and whether that stretches the glyphs too.
struct Adjusted {
    units: Range<usize>,
    length: f64,
    glyphs: bool,
}
// All of a text's stretches, with the units taken so far, where each character begins among them — a code point, which the
// lists of positions number (SVG 2 §11.1.1, and Chrome; Firefox numbers UTF-16 units) — the position each was given, the bidi
// controls in it, and those its elements' `unicode-bidi` stands for, each before a unit, the elements of a `textLength`, an element after those in
// it, and the `<textPath>`s.
struct Gathered<'a> {
    arena: &'a RealmArena,
    part: Option<NodeId>,
    vp: [f64; 2],
    stretches: Vec<Stretch>,
    count: usize,
    // Whether a white space character that collapses would after what was taken last.
    collapsing: bool,
    starts: Vec<usize>,
    positions: BTreeMap<usize, Position>,
    embeddings: Vec<(usize, Cow<'static, str>)>,
    adjusted: Vec<Adjusted>,
    paths: Vec<(Range<usize>, Option<TextPath>)>,
}
impl Gathered<'_> {
    fn gather(&mut self, id: NodeId, in_part: bool, apart: bool) {
        let Some(n) = self.arena.get(id) else { return };
        let Some(s) = style(self.arena, id) else { return };
        let from = self.count;
        // (…an element of `display: contents` a part of no character: its text is that of the one around it)
        let in_part = in_part && !(boxless(&s) && Some(id) == self.part);
        let lengths = Lengths::new(self.arena, Some(&s));
        let on_path = &*n.local_name == "textPath";
        // (…an `<a>`'s own `textLength` is none, nor its positions: Chrome and Firefox)
        let positioned = &*n.local_name != "a";
        let length = lengths.attr(n, "textLength", self.vp[0]).filter(|length| positioned && *length >= 0.0);
        let apart = apart || length.is_some() || on_path;
        let direction = s.get_inherited_box().direction == style::computed_values::direction::T::Rtl;
        let code = crate::walk::unicode_bidi(&s);
        self.embed(crate::bidi::opening(code, direction));
        for &c in &n.children {
            let Some(cn) = self.arena.get(c) else { continue };
            match cn.kind {
                NodeKind::Text => self.take(c, &cn.data, id, &s, in_part, apart),
                // (…a `display: none` element's characters, which are not rendered, none of it — nor of what the style
                // system, which does not style inside one, has no style for; nor of an element that is no text's)
                NodeKind::Element if is_svg(cn) && !NOT_RENDERED.contains(&&*cn.local_name) && !misplaced(self.arena, cn) && rendered_text(self.arena, c) => {
                    on_deep_stack(|| self.gather(c, in_part || Some(c) == self.part, apart));
                }
                _ => {}
            }
        }
        self.embed(crate::bidi::closing(code));
        if positioned && !on_path {
            self.position(n, &lengths, from);
        }
        if let Some(length) = length {
            self.adjusted.push(Adjusted { units: from..self.count, length, glyphs: n.shown_attr("lengthAdjust") == Some("spacingAndGlyphs") });
        }
        if on_path {
            self.paths.push((from..self.count, TextPath::of(self.arena, id, self.vp)));
        }
    }
    fn embed(&mut self, controls: &'static str) {
        if !controls.is_empty() {
            self.embeddings.push((self.count, controls.into()));
        }
    }
    // The characters of a text node that a position addresses, as the `white-space` of the element they are in leaves them (CSS
    // Text 3 §4.1, SVG 2 §11.5): a white space character that collapses a space, and none at the start of a line or after another
    // that does, across stretches; one that is kept as it is — under `preserve-spaces`, `xml:space="preserve"`'s, a space
    // whichever it is. A soft hyphen is none, nor a bidi control, which embeds what follows it.
    fn take(&mut self, id: NodeId, data: &[u16], owner: NodeId, s: &ComputedValues, in_part: bool, apart: bool) {
        use style::computed_values::white_space_collapse::T as Collapse;
        let collapse = s.get_inherited_text().white_space_collapse;
        let collapses = matches!(collapse, Collapse::Collapse | Collapse::PreserveBreaks);
        let spaces_alone = matches!(collapse, Collapse::Collapse | Collapse::PreserveSpaces);
        let (mut chars, mut offsets): (Vec<u16>, Vec<u32>) = (Vec::new(), Vec::new());
        for (&u, offset) in data.iter().zip(0..) {
            let taken = match u {
                0xAD => continue,
                0x61C | 0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069 => {
                    self.embeddings.push((self.count + chars.len(), String::from_utf16_lossy(&[u]).into()));
                    continue;
                }
                LINE_FEED if !spaces_alone => {
                    // (…a space that collapses before it gone)
                    if collapses && chars.last() == Some(&SPACE) {
                        chars.pop();
                        offsets.pop();
                    }
                    self.collapsing = true;
                    LINE_FEED
                }
                SPACE | TAB | LINE_FEED | CARRIAGE_RETURN if collapses => {
                    if std::mem::replace(&mut self.collapsing, true) {
                        continue;
                    }
                    SPACE
                }
                u => {
                    self.collapsing = false;
                    if spaces_alone && matches!(u, TAB | LINE_FEED) || u == CARRIAGE_RETURN { SPACE } else { u }
                }
            };
            chars.push(taken);
            offsets.push(offset);
        }
        if chars.is_empty() {
            return;
        }
        let at_word = !self.stretches.iter().rev().find_map(|st| crate::casing::text_ends_in_word(&st.chars)).unwrap_or(false);
        let language = || crate::casing::Language::of(self.arena, owner);
        if let Some(cased) = crate::casing::cased(&chars, s.get_inherited_text().text_transform, language, at_word) {
            chars = cased.text;
            if let Some(from) = cased.from {
                offsets = from[..chars.len()].iter().map(|&at| offsets[at as usize]).collect();
            }
        }
        let paired = |i: usize| i > 0 && (0xDC00..0xE000).contains(&chars[i]) && (0xD800..0xDC00).contains(&chars[i - 1]);
        self.starts.extend((0..chars.len()).filter(|&i| !paired(i)).map(|i| self.count + i));
        self.count += chars.len();
        self.stretches.push(Stretch { chars, text: id, offsets, owner, in_part, apart });
    }
    // The positions an element's own attributes give its characters, from the unit numbered `from` on: each where no element
    // inside it has given one; its last `rotate` every one's after.
    fn position(&mut self, n: &NodeData, lengths: &Lengths, from: usize) {
        let starts = &self.starts[self.starts.partition_point(|&at| at < from)..];
        for (k, name) in POSITIONS.iter().enumerate() {
            let Some(list) = n.shown_attr(name) else { continue };
            let basis = if k % 2 == 0 { self.vp[0] } else { self.vp[1] };
            // (…none of a list that has an item that is no length, as Chrome and Firefox, nor of one with a comma more than
            // between two, as Firefox)
            let item = |t: &str| lengths.px(t, basis);
            let run = |part: &str| (!part.trim_ascii().is_empty()).then(|| part.split_ascii_whitespace().map(item).collect::<Option<Vec<f64>>>())?;
            let Some(values) = list.split(',').map(run).collect::<Option<Vec<_>>>().map(|runs| runs.concat()) else { continue };
            let Some(&last) = values.last() else { continue };
            let count = if *name == "rotate" { starts.len() } else { values.len() };
            for (i, &at) in starts.iter().enumerate().take(count) {
                self.positions.entry(at).or_default().0[k].get_or_insert(values.get(i).copied().unwrap_or(last));
            }
        }
    }
}

// The way a text's lines go: along x to the right, or — a vertical `writing-mode` — along y, down or, in `sideways-lr`, up,
// its lines one left of the other or right.
#[derive(Clone, Copy)]
struct Flow {
    vertical: bool,
    sideways: bool,
    along: f64,
    across: f64,
}
// The angle a text of style `s` is turned by on a line, but for its upright characters.
pub(crate) fn line_turn(s: &ComputedValues) -> f64 {
    Flow::of(s).angle()
}
impl Flow {
    fn of(s: &ComputedValues) -> Self {
        let mode = s.writing_mode;
        let vertical = mode.is_vertical();
        let along = if s.get_inherited_box().writing_mode == WritingModeProperty::SidewaysLr { -1.0 } else { 1.0 };
        Self { vertical, sideways: mode.is_sideways(), along, across: if vertical && !mode.is_vertical_lr() { -1.0 } else { 1.0 } }
    }
    // A pair of the text's x and y as how far along a line and across it, and back.
    fn turned([x, y]: [Option<f64>; 2], flow: Self) -> [Option<f64>; 2] {
        if flow.vertical { [y.map(|y| y * flow.along), x] } else { [x, y] }
    }
    fn point(self, [along, across]: [f64; 2]) -> [f64; 2] {
        if self.vertical { [across, along * self.along] } else { [along, across] }
    }
    fn angle(self) -> f64 {
        if self.vertical { 90.0 * self.along } else { 0.0 }
    }
}
// A chunk of the text's fragments, which one `text-anchor` anchors: its first, the element that is in, where it starts along
// the line — its own absolute position, or none — where the line had got to there, and what it is on or follows.
struct Chunk {
    from: usize,
    owner: NodeId,
    start: Option<f64>,
    base: f64,
    place: Place,
}
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Line,
    // On the path of this number, or after it: from its end on.
    On(usize),
    After(usize),
}
// …and what its layout has of a fragment beside what it comes to: the unit it starts at, how far along the line and across
// it it is, the shift its own `dx` gives it (in a vertical text, its `dy`), and how far off its path its `dy` puts it.
struct Cell {
    at: usize,
    along: f64,
    across: f64,
    moved: f64,
    lift: f64,
}

// The fragments of a `<text>`, in logical order.
pub(crate) fn text_layout(arena: &RealmArena, text: NodeId, part: Option<NodeId>, vp: [f64; 2]) -> Option<Vec<Fragment>> {
    let mut gathered = Gathered {
        arena,
        part,
        vp,
        stretches: Vec::new(),
        count: 0,
        collapsing: true,
        starts: Vec::new(),
        positions: BTreeMap::new(),
        embeddings: Vec::new(),
        adjusted: Vec::new(),
        paths: Vec::new(),
    };
    gathered.gather(text, part.is_none(), false);
    let Gathered { mut stretches, collapsing, positions, embeddings, adjusted, paths, .. } = gathered;
    if let Some(last) = stretches.last_mut().filter(|st| collapsing && st.chars.last() == Some(&SPACE)) {
        last.chars.pop();
    }
    // (…each measured: its advance, and its ascent and descent at its size — whole pixels at the scale it is drawn at,
    // its CTM's (Chrome's "screen font size scaling factor": a 20px text under a viewBox's 2× has an ascent of 18 where
    // the font's is 17.82, a descent of 4.5 where it is 4.32) — but at no scale for `text-rendering: geometricPrecision`
    // (Chrome and Firefox))
    let s = style(arena, text)?;
    let precise = s.get_inherited_text().text_rendering == style::computed_values::text_rendering::T::Geometricprecision;
    let scale = if precise { 1.0 } else { drawn_scale(arena, text) };
    let flow = Flow::of(&s);
    let rtl = s.get_inherited_box().direction == style::computed_values::direction::T::Rtl;
    let base = if rtl { Level::rtl() } else { Level::ltr() };
    let levels = bidi_levels(&stretches, &embeddings, base);
    let level = |i: usize| levels.get(i).copied().unwrap_or(base);
    let drops = if stretches.iter().any(|st| st.chars.contains(&LINE_FEED)) { line_drops(arena, &s, &stretches)? } else { Vec::new() };
    let mut fragments: Vec<Fragment> = Vec::with_capacity(stretches.len());
    let mut cells: Vec<Cell> = Vec::with_capacity(stretches.len());
    let mut chunks: Vec<Chunk> = Vec::new();
    let mut orders: Vec<Vec<Level>> = Vec::new();
    // (…how far across the line the text is, and across the path it is on; how far along its line the text has got, which its
    // tab stops are counted from; and the line it is on)
    let (mut across, mut lift, mut run, mut line) = (0.0, 0.0, 0.0, 0);
    let mut breaks = false;
    let mut at = 0;
    // (…what a cluster's characters past its first are moved by, which moves what comes after it — their `x`, `y` and `rotate`
    // are of nothing: SVG 2 §11.5)
    let moved_in = |units: Range<usize>| {
        let inner = positions.range(units).map(|(_, p)| Flow::turned([p.0[2], p.0[3]], flow).map(|d| d.unwrap_or(0.0)));
        inner.fold([0.0; 2], |sum, d| [sum[0] + d[0], sum[1] + d[1]])
    };
    let mut owed = [0.0; 2];
    for st in stretches.iter().filter(|st| !st.chars.is_empty()) {
        let os = style(arena, st.owner)?;
        let font = os.get_font();
        let (size, zoom) = (font_size(&os), zoom_of(Some(&os)));
        let face = arena.faces.with(|faces| {
            let face = faces.for_metrics(crate::walk::face_key(font))?.setting(&os);
            Some(crate::walk::Face { handle: faces.painted(font, face), ..face })
        })?;
        let inherited = os.get_inherited_text();
        let spacing = [crate::walk::spacing(&inherited.letter_spacing.0, &os) / zoom, crate::walk::spacing(&inherited.word_spacing, &os) / zoom];
        let (asc, desc) = (crate::walk::js_round(face.asc * size * scale) / scale, crate::walk::js_round(face.desc * size * scale) / scale);
        let [baseline, shift] = off_baseline(arena, st.owner, text, scale, flow.vertical && !flow.sideways);
        let all_upright = os.writing_mode.is_upright();
        let upright = |i: usize| {
            let c = char::from_u32(crate::layout::code_point(&st.chars, i, st.chars.len()));
            flow.vertical && !flow.sideways && (all_upright || c.is_some_and(crate::unicode::upright_in_vertical))
        };
        let single = |i: usize| st.apart || matches!(st.chars[i], LINE_FEED | TAB) || upright(i);
        let mut from = 0;
        while from < st.chars.len() {
            let own = positions.get(&(at + from)).copied().unwrap_or_default().0;
            let rotate = own[4].unwrap_or(0.0);
            let [start, set] = Flow::turned([own[0], own[1]], flow);
            let [along, sunk] = Flow::turned([own[2], own[3]], flow).map(|d| d.unwrap_or(0.0));
            let moved = along + if start.is_none() { owed[0] } else { 0.0 };
            let sunk = sunk + if set.is_none() { owed[1] } else { 0.0 };
            // (…up to the next cluster with a position of its own, or moved by the one before: a turned one alone)
            let len = st.chars.len();
            let mut to = from;
            while to < len {
                let cluster = to;
                to = crate::layout::cluster_end(&st.chars, cluster, len, true);
                owed = moved_in(at + cluster + 1..at + to);
                let ends = rotate != 0.0 || owed != [0.0; 2] || single(cluster) || to < len && single(to);
                if ends || positions.contains_key(&(at + to)) || level(at + to) != level(at + from) {
                    break;
                }
            }
            if std::mem::take(&mut breaks) {
                line += 1;
                run = 0.0;
                across += drops.get(line).copied().unwrap_or(0.0) * flow.across;
                chunks.push(Chunk { from: fragments.len(), owner: st.owner, start, base: f64::NAN, place: Place::Line });
                orders.push(Vec::new());
            }
            // (…which are in order, none in another)
            let path = Some(paths.partition_point(|(units, _)| units.end <= at + from)).filter(|&path| paths.get(path).is_some_and(|(units, _)| units.start <= at + from));
            let last = chunks.last().map(|chunk| chunk.place);
            let place = match (path, last) {
                (Some(path), _) => Place::On(path),
                (None, Some(Place::On(path) | Place::After(path))) if start.is_none() && set.is_none() => Place::After(path),
                _ => Place::Line,
            };
            let entered = path.is_some() && last != Some(place);
            if entered {
                // (…and what follows a path across the line from there: Chrome and Firefox)
                (across, lift) = (0.0, 0.0);
            }
            if last != Some(place) || start.is_some() || set.is_some() && path.is_none() {
                let start = start.or(entered.then_some(0.0));
                chunks.push(Chunk { from: fragments.len(), owner: st.owner, start, base: f64::NAN, place });
                orders.push(Vec::new());
            }
            across = set.unwrap_or(across) + sunk;
            lift += sunk;
            orders.last_mut()?.push(level(at + from));
            let (chars, offsets) = (st.chars[from..to].to_vec(), st.offsets[from..to].to_vec());
            let upright = upright(from);
            let measured = |spacing: [f64; 2], tab: [f64; 2]| crate::font::with_font(face.handle, |m| m.measure_run(&chars, size, spacing[0], spacing[1], run, tab[0], tab[1]));
            let advance = match chars[0] {
                LINE_FEED => 0.0,
                TAB => {
                    let space = face.space * size;
                    measured(spacing, [crate::walk::tab_stop(&os, (space + spacing[0] + spacing[1]) * zoom, spacing[0] * zoom) / zoom, space / 2.0])?
                }
                // (…an upright character as far down the line as its face has it: a letter its line's height, an ideograph an em)
                _ if upright => crate::font::with_font(crate::font::register_upright(face.handle), |m| m.measure_run(&chars, size, 0.0, 0.0, 0.0, 0.0, 0.0))? + spacing[0],
                _ => measured(spacing, [0.0; 2])?,
            };
            run += advance + moved;
            breaks = chars[0] == LINE_FEED;
            cells.push(Cell { at: at + from, along: 0.0, across, moved, lift });
            fragments.push(Fragment {
                owner: st.owner,
                chars,
                x: 0.0,
                y: -baseline - shift,
                baseline,
                rotate,
                advance,
                stretch: 1.0,
                face,
                size,
                spacing,
                text: st.text,
                offsets,
                asc,
                desc,
                in_part: st.in_part,
                rtl: level(at + from).is_rtl(),
                upright,
                hidden: false,
            });
            from = to;
        }
        at += st.chars.len();
    }
    // (…each chunk laid out from where the one before ends, each character then moved by the `dx`s up to it in LOGICAL order)
    let ends: Vec<usize> = chunks.iter().skip(1).map(|chunk| chunk.from).chain([fragments.len()]).collect();
    let mut visual: Vec<usize> = Vec::with_capacity(fragments.len());
    let mut pen = 0.0;
    let mut moved = 0.0;
    for ((chunk, &to), levels) in chunks.iter_mut().zip(&ends).zip(&orders) {
        if chunk.from > 0 && fragments[chunk.from - 1].chars == [LINE_FEED] {
            pen = 0.0;
        }
        chunk.base = pen + moved;
        for i in unicode_bidi::BidiInfo::reorder_visual(levels) {
            cells[chunk.from + i].along = pen;
            pen += fragments[chunk.from + i].advance;
            visual.push(chunk.from + i);
        }
        for cell in &mut cells[chunk.from..to] {
            moved += cell.moved;
            cell.along += moved;
        }
    }
    if !adjusted.is_empty() {
        let firsts: Vec<usize> = chunks.iter().map(|chunk| visual[chunk.from]).collect();
        let before: Vec<f64> = firsts.iter().map(|&i| cells[i].along).collect();
        adjust(&adjusted, &visual, &mut cells, &mut fragments);
        for ((chunk, first), before) in chunks.iter_mut().zip(firsts).zip(before) {
            chunk.base += cells[first].along - before;
        }
    }
    // (…and put where its own absolute position is, or what the one before was moved by one moves it to, and anchored there,
    // the first's `dx` taken: SVG 2 §11.5's algorithm, Chrome and Firefox)
    let mut shift = 0.0;
    let mut joined = None;
    for (chunk, &to) in chunks.iter().zip(&ends) {
        if let Some(start) = chunk.start {
            shift = start - chunk.base;
        }
        let range = chunk.from..to;
        let at = chunk.base + shift + cells[chunk.from].moved;
        let by = match chunk.place {
            Place::After(_) => shift,
            _ => at - anchored(arena, chunk.owner, &cells[range.clone()], &fragments[range.clone()])?,
        };
        for cell in &mut cells[range.clone()] {
            cell.along += by;
        }
        match chunk.place {
            Place::On(path) => {
                for (cell, fragment) in cells[range.clone()].iter().zip(&mut fragments[range]) {
                    fragment.set_on(paths[path].1.as_ref(), cell, flow);
                }
                joined = None;
            }
            place => {
                // (…what follows a path from its end on, whatever the first of it is moved by)
                if let Place::After(path) = place {
                    let first = flow.point([cells[chunk.from].along, cells[chunk.from].across]);
                    joined = joined.or_else(|| paths[path].1.as_ref().map(|path| [path.track.end()[0] - first[0], path.track.end()[1] - first[1]]));
                }
                let [dx, dy] = joined.filter(|_| place != Place::Line).unwrap_or_default();
                for (cell, fragment) in cells[range.clone()].iter().zip(&mut fragments[range]) {
                    let [x, y] = flow.point([cell.along, cell.across]);
                    fragment.set_at([x + dx, y + dy], flow.angle());
                }
            }
        }
    }
    Some(fragments)
}
impl Fragment {
    // Its origin on the line at a point of the text's user space, the line going `angle` degrees there: its own baseline off
    // that one, as `y` has it.
    fn set_at(&mut self, [x, y]: [f64; 2], angle: f64) {
        let (sin, cos) = angle.to_radians().sin_cos();
        (self.x, self.y) = (x - sin * self.y, y + cos * self.y);
        self.rotate += angle;
    }
    // …at its place on a path: its middle there, on the path's tangent; hidden where that is off the path's ends, or there is no
    // path (SVG 2 §11.8.3).
    fn set_on(&mut self, path: Option<&TextPath>, cell: &Cell, flow: Flow) {
        let half = self.advance / 2.0;
        let Some(path) = path else {
            self.hidden = true;
            return self.set_at(flow.point([cell.along, cell.lift]), 0.0);
        };
        let middle = cell.along + half + path.start;
        self.hidden = path.track.length == 0.0 || !(0.0..=path.track.length).contains(&middle);
        let ([x, y], [along_x, along_y]) = path.track.at(middle);
        let at = [x - along_x * half - along_y * cell.lift, y - along_y * half + along_x * cell.lift];
        self.set_at(at, along_y.atan2(along_x).to_degrees());
    }
    // The angle its glyphs are turned by, an upright one's in a vertical line none.
    pub(crate) fn turn(&self) -> f64 {
        if self.upright { self.rotate - 90.0 } else { self.rotate }
    }
}
// Where on its line the `text-anchor` of a chunk, that of the element `owner` its first character is in, has it held.
fn anchored(arena: &RealmArena, owner: NodeId, cells: &[Cell], fragments: &[Fragment]) -> Option<f64> {
    use style::properties::longhands::text_anchor::computed_value::T as Anchor;
    let spans = cells.iter().zip(fragments).map(|(cell, f)| [cell.along, cell.along + f.advance]);
    let [start, end] = spans.fold([f64::INFINITY, f64::NEG_INFINITY], |[start, end], [from, to]| [start.min(from), end.max(to)]);
    let s = style(arena, owner)?;
    let rtl = s.get_inherited_box().direction == style::computed_values::direction::T::Rtl;
    Some(match (s.get_inherited_svg().clone_text_anchor(), rtl) {
        (Anchor::Start, false) | (Anchor::End, true) => start,
        (Anchor::Middle, _) => (start + end) / 2.0,
        (Anchor::End, false) | (Anchor::Start, true) => end,
    })
}
// Each element's `textLength` given to its characters, an inner one's first (SVG 2 §11.5 "resolve text length"): what is
// missing of it between them — between the clusters, an element inside with a length of its own one among them — or, with the
// glyphs, their advances and gaps stretched to it. What is after them on the line follows. (Characters in visual order, as
// Chrome has them, which the specification's logical one would lay over each other from right to left.)
fn adjust(adjusted: &[Adjusted], visual: &[usize], cells: &mut [Cell], fragments: &mut [Fragment]) {
    // (…the element each fragment was given a length by)
    let mut given: Vec<Option<usize>> = vec![None; fragments.len()];
    // (…and where in the visual order each is)
    let mut place = vec![0; visual.len()];
    for (p, &i) in visual.iter().enumerate() {
        place[i] = p;
    }
    for (number, Adjusted { units, length, glyphs }) in adjusted.iter().enumerate() {
        let [first, end] = [units.start, units.end].map(|unit| cells.partition_point(|cell| cell.at < unit));
        let mut places = place[first..end.max(first)].to_vec();
        places.sort_unstable();
        let Some(&last) = places.last() else { continue };
        let starts = |p: usize| cells[visual[p]].along;
        let ends = |p: usize| cells[visual[p]].along + fragments[visual[p]].advance;
        let from = places.iter().map(|&p| starts(p)).fold(f64::INFINITY, f64::min);
        let to = places.iter().map(|&p| ends(p)).fold(f64::NEG_INFINITY, f64::max);
        // (…its units: each a fragment, or the fragments of an inner length)
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for &p in &places {
            let inner = given[visual[p]];
            match groups.last_mut() {
                Some(group) if inner.is_some() && given[visual[group[0]]] == inner => group.push(p),
                _ => groups.push(vec![p]),
            }
        }
        let extent = |group: &[usize]| ends(group[group.len() - 1]) - starts(group[0]);
        let fixed: f64 = groups.iter().filter(|group| given[visual[group[0]]].is_some()).map(|group| extent(group)).sum();
        let (gap, stretch) = match groups.len() {
            _ if *glyphs => (0.0, if to - from > fixed { ((length - fixed) / (to - from - fixed)).max(0.0) } else { 1.0 }),
            0 | 1 => (0.0, 1.0),
            count => ((length - (to - from)) / (count - 1) as f64, 1.0),
        };
        let mut before = 0.0;
        for (k, group) in groups.iter().enumerate() {
            let inner = given[visual[group[0]]].is_some();
            let was = cells[visual[group[0]]].along;
            let wide = cells[visual[group[group.len() - 1]]].along + fragments[visual[group[group.len() - 1]]].advance - was;
            let to = from + (was - from - before) * stretch + before + gap * k as f64;
            for &p in group {
                let i = visual[p];
                cells[i].along += to - was;
                if !inner {
                    fragments[i].advance *= stretch;
                    fragments[i].stretch *= stretch;
                }
                given[i] = Some(number);
            }
            if inner {
                before += wide;
            }
        }
        let grown = gap * (groups.len() - 1) as f64 + (to - from - fixed) * (stretch - 1.0);
        // (…up to the line feed that ends the line)
        for &i in &visual[last + 1..] {
            cells[i].along += grown;
            if fragments[i].chars == [LINE_FEED] {
                break;
            }
        }
    }
}
// How far each line's baseline is from the one before it, the first's 0: the depth of that and the height of this, of the
// text's own font and of those of what is on them, each half its leading out (CSS 2 §10.8).
fn line_drops(arena: &RealmArena, text: &ComputedValues, stretches: &[Stretch]) -> Option<Vec<f64>> {
    let extent = |s: &ComputedValues| {
        let font = s.get_font();
        let face = arena.faces.with(|faces| faces.for_metrics(crate::walk::face_key(font)))?.setting(s);
        let zoom = zoom_of(Some(s));
        let size = font_size(s) * zoom;
        let [asc, desc] = [face.asc, face.desc].map(|of| crate::walk::js_round(of * size));
        let height = crate::walk::line_height(s, &face);
        let above = crate::font::half_leading(height, asc + desc) + asc;
        Some([above / zoom, (height - above) / zoom])
    };
    let strut = extent(text)?;
    let mut lines = vec![strut];
    for st in stretches {
        let own = extent(&*style(arena, st.owner)?)?;
        for (k, piece) in st.chars.split(|&u| u == LINE_FEED).enumerate() {
            if k > 0 {
                lines.push(strut);
            }
            if !piece.is_empty() {
                let line = lines.last_mut()?;
                *line = [line[0].max(own[0]), line[1].max(own[1])];
            }
        }
    }
    Some((0..lines.len()).map(|i| if i == 0 { 0.0 } else { lines[i - 1][1] + lines[i][0] }).collect())
}
thread_local! {
    static SCALING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
// Whether a text's scale is being asked for, a text's box being its at a scale of 1 there.
pub(crate) fn scaling_text() -> bool {
    SCALING.get()
}
// The scale a text is drawn at: its CTM's — one asked for by its own transform or a container's, which goes by its box,
// measured at a scale of 1.
fn drawn_scale(arena: &RealmArena, text: NodeId) -> f64 {
    struct Scaling;
    impl Drop for Scaling {
        fn drop(&mut self) {
            SCALING.set(false);
        }
    }
    let scaling = (!SCALING.replace(true)).then(|| Scaling);
    scaling.and_then(|_scaling| placed(arena, text, Zoom::Dom)).map_or(1.0, |(m, _, _)| scale_of(&m))
}
// The bidi level of each UTF-16 unit of a text (UAX #9), its base direction's `base`, with the `controls` its elements'
// `unicode-bidi` puts before a unit: none — all of them the base's — where nothing in it is otherwise.
fn bidi_levels(stretches: &[Stretch], controls: &[(usize, Cow<'static, str>)], base: Level) -> Vec<Level> {
    let plain = |st: &Stretch| !crate::bidi::rtl_text(&st.chars);
    if base.is_ltr() && controls.is_empty() && stretches.iter().all(plain) {
        return Vec::new();
    }
    let units = stretches.iter().flat_map(|st| st.chars.iter().copied());
    let mut controls = controls.iter().peekable();
    let mut text = String::new();
    // (…where in it each character of the text is, and how many units that is)
    let mut places = Vec::new();
    let mut at = 0;
    for c in char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)) {
        while let Some((_, control)) = controls.next_if(|(before, _)| *before <= at) {
            text.push_str(control);
        }
        places.push((text.len(), c.len_utf16()));
        text.push(c);
        at += c.len_utf16();
    }
    let bidi = unicode_bidi::BidiInfo::new_with_data_source(&crate::bidi::Classes, &text, Some(base));
    places.into_iter().flat_map(|(at, units)| std::iter::repeat_n(bidi.levels[at], units)).collect()
}
// How far above the baseline of its `<text>` the characters of `id` are set: for the baseline its `alignment-baseline`
// names, else its `dominant-baseline`, by its face — and by each `baseline-shift` of it and of the elements it is in, up to
// `text`, a `sub` and a `super` half its font's height, a percentage of its font size. (Chrome 158 at 20px, an ascent of
// 18 and a descent of 4: `middle` 5.281 down, half the x-height; `central` 7; `hanging` 14.4, 0.8 of the ascent;
// `mathematical` 9; `text-before-edge` 18; `ideographic` and `text-after-edge` 4 up; `sub` 11 down, `super` 11 up.)
fn off_baseline(arena: &RealmArena, id: NodeId, text: NodeId, scale: f64, vertical: bool) -> [f64; 2] {
    use style::values::generics::box_::{BaselineShiftKeyword as Shift, GenericBaselineShift as BaselineShift};
    use style::values::specified::box_::{AlignmentBaseline as Alignment, DominantBaseline as Dominant};
    let up = |&at: &NodeId| arena.get(at).and_then(|n| n.parent).filter(|_| at != text);
    let (mut baseline, mut shift) = (0.0, 0.0);
    for at in std::iter::successors(Some(id), up) {
        let Some(s) = style(arena, at) else { continue };
        let font = s.get_font();
        let size = font_size(&s);
        let metrics = || {
            let face = arena.faces.with(|faces| faces.for_metrics(crate::walk::face_key(font))).map(|face| face.setting(&s));
            face.map_or([0.0; 3], |f| [crate::walk::js_round(f.asc * size * scale) / scale, crate::walk::js_round(f.desc * size * scale) / scale, f.xh * size])
        };
        let b = s.get_box();
        if at == id {
            let dominant = match b.clone_alignment_baseline() {
                _ if at == text => s.get_inherited_box().dominant_baseline,
                Alignment::Baseline | Alignment::MozMiddleWithBaseline => s.get_inherited_box().dominant_baseline,
                Alignment::TextBottom => Dominant::TextBottom,
                Alignment::Alphabetic => Dominant::Alphabetic,
                Alignment::Ideographic => Dominant::Ideographic,
                Alignment::Middle => Dominant::Middle,
                Alignment::Central => Dominant::Central,
                Alignment::Mathematical => Dominant::Mathematical,
                Alignment::Hanging => Dominant::Hanging,
                Alignment::TextTop => Dominant::TextTop,
            };
            // (…none named the alphabetic one, a vertical line's the central: CSS Inline 3 §4.1)
            let dominant = if vertical && matches!(dominant, Dominant::Auto) { Dominant::Central } else { dominant };
            if !matches!(dominant, Dominant::Auto | Dominant::Alphabetic) {
                let [asc, desc, xh] = metrics();
                baseline -= match dominant {
                    Dominant::Auto | Dominant::Alphabetic => 0.0,
                    Dominant::Middle => xh / 2.0,
                    Dominant::Central => (asc - desc) / 2.0,
                    Dominant::Hanging => asc * 0.8,
                    Dominant::Mathematical => asc / 2.0,
                    Dominant::TextTop => asc,
                    Dominant::Ideographic | Dominant::TextBottom => -desc,
                };
            }
        }
        // (…a `<text>`'s own none: the property is of what is in one)
        if at != text {
            shift += match &b.baseline_shift {
                BaselineShift::Keyword(Shift::Super) => (metrics()[0] + metrics()[1]) / 2.0,
                BaselineShift::Keyword(Shift::Sub) => -(metrics()[0] + metrics()[1]) / 2.0,
                BaselineShift::Keyword(_) => 0.0,
                BaselineShift::Length(lp) => px(lp, size, zoom_of(Some(&s))),
            };
        }
    }
    [baseline, shift]
}

// CSS Ruby 1's layout: a UNIT, one column of a ruby segment — a base with the annotations over and under it — or the whole
// segment where an annotation spans its bases, as one box on its line (`DISPLAY_RUBY`, an ATOMIC run's record), whose children
// are its bases and its annotations, each a block of lines of its own (walk/ruby.rs). A unit is as wide as the widest of its
// parts, less what of an annotation goes over the text beside it (`overhangs`), its parts' content spread over that
// (`spread`, `ruby-align`); and it makes the line taller by as much as its annotations need past the room the line's
// `line-height` has (`settle`), the levels of a segment's units in line with one another.
//
// Not modelled: a break inside a base, which a `white-space` that wraps on both the base and its annotation allows; an
// annotation that hangs over the text after it where that then goes to the next line.
use super::*;

// A unit's head in the grid stream (`Input::grid_start`).
#[derive(Clone, Copy)]
pub(crate) struct Head {
    pub(crate) columns: usize,
    // …the segment it is of, a number no other segment of its lines has,
    pub(crate) segment: usize,
    // …and the ruby container's font: its content box and how far that reaches over the baseline.
    pub(crate) content_asc: f64,
    pub(crate) content_h: f64,
    // …and whether what a `::first-line` makes of its text is as large as what it is elsewhere (`on_first_line`).
    pub(crate) same_on_first: bool,
}
const HEAD: usize = 5;
// …and what each of its children is, in their order.
#[derive(Clone, Copy)]
pub(crate) struct Part {
    pub(crate) kind: u8,
    // How far from the bases: 0 for one of those, up for an annotation over them, down for one under them.
    pub(crate) level: i32,
    pub(crate) column: usize,
    pub(crate) span: usize,
    // Its own font's, as `Head`'s, and its size.
    pub(crate) content_asc: f64,
    pub(crate) content_h: f64,
    pub(crate) size: f64,
    // Whether it goes over what is beside its base (`OVER_*`).
    pub(crate) overhang: u8,
    // How tall its emphasis marks are over it and under it, each beside the annotations there.
    pub(crate) marks: [f64; 2],
}
const PART: usize = 10;
// A base or an annotation; the box of an annotation container, around the annotations of its level; and an annotation to the
// right of its base (`ruby-position: inter-character`). And an annotation that is HIDDEN (§2.6), which takes no room.
pub(crate) const PART_CONTENT: u8 = 0;
pub(crate) const PART_CONTAINER: u8 = 1;
pub(crate) const PART_BESIDE: u8 = 2;
pub(crate) const PART_HIDDEN: u8 = 3;
pub(crate) const OVER_TEXT: u8 = 0;
pub(crate) const OVER_SPACES: u8 = 1;

impl Head {
    pub(crate) fn write(&self, out: &mut Vec<f64>) {
        out.extend([self.columns as f64, self.segment as f64, self.content_asc, self.content_h, f64::from(u8::from(self.same_on_first))]);
    }
    fn read(n: &Input, grids: &[f64]) -> Head {
        let at = n.grid_start as usize;
        Head { columns: grids[at] as usize, segment: grids[at + 1] as usize, content_asc: grids[at + 2], content_h: grids[at + 3], same_on_first: grids[at + 4] != 0.0 }
    }
}
impl Part {
    pub(crate) fn write(&self, out: &mut Vec<f64>) {
        out.extend([f64::from(self.kind), f64::from(self.level), self.column as f64, self.span as f64, self.content_asc, self.content_h, self.size, f64::from(self.overhang), self.marks[0], self.marks[1]]);
    }
    fn read(n: &Input, grids: &[f64], child: usize) -> Part {
        let p = &grids[n.grid_start as usize + HEAD + child * PART..][..PART];
        Part { kind: p[0] as u8, level: p[1] as i32, column: p[2] as usize, span: p[3] as usize, content_asc: p[4], content_h: p[5], size: p[6], overhang: p[7] as u8, marks: [p[8], p[9]] }
    }
}

// `Input::text_align` of a base's or an annotation's block: a `ruby-align`, which `spread` lays its line out by.
pub(crate) const ALIGN: u8 = 16;
pub(crate) const ALIGN_AROUND: u8 = ALIGN;
pub(crate) const ALIGN_START: u8 = ALIGN + 1;
pub(crate) const ALIGN_CENTER: u8 = ALIGN + 2;
pub(crate) const ALIGN_BETWEEN: u8 = ALIGN + 3;

// What the line breaks beside at a ruby whose run has `text`: its base's (`None` where that is none), and whether that ends in a
// space, which one after the ruby collapses into.
pub(super) fn base_text(text: &RunText) -> (Option<&[u16]>, bool) {
    match text.as_deref() {
        Some([text @ .., 0x20]) => (Some(text), true),
        text => (text, false),
    }
}

// A pass's streams, as every measure takes them.
#[derive(Clone, Copy)]
pub(super) struct Pass<'a> {
    pub(super) inputs: &'a [Cell<Input>],
    pub(super) runs: &'a [Run],
    pub(super) run_texts: &'a [RunText],
    pub(super) grids: &'a [f64],
    pub(super) children: &'a [Vec<usize>],
}
impl Pass<'_> {
    fn parts(&self, unit: usize) -> impl Iterator<Item = (usize, Part)> + '_ {
        let n = self.inputs[unit].get();
        self.children[unit].iter().enumerate().map(move |(k, &c)| (c, Part::read(&n, self.grids, k)))
    }
    fn runs_of(&self, i: usize) -> std::ops::Range<usize> {
        let n = self.inputs[i].get();
        if n.display == DISPLAY_TEXT_BLOCK { n.run_start.max(0) as usize..(n.run_start + n.run_count).max(0) as usize } else { 0..0 }
    }
    // How wide the margin box of part `c` is on one line.
    fn width(&self, c: usize) -> Option<f64> {
        let (_, max) = intrinsic_widths(c, self.inputs, self.runs, self.run_texts, self.grids, self.children)?;
        Some(max + self.inputs[c].get().decl_margin_x)
    }
    // …and each of the columns of `unit`: its widest part's, an annotation to the right of its base beside it, and what a part
    // over several needs more in equal shares of them.
    fn columns(&self, unit: usize) -> Option<Vec<f64>> {
        let mut columns = vec![0.0f64; Head::read(&self.inputs[unit].get(), self.grids).columns];
        let mut beside = vec![0.0; columns.len()];
        for (c, part) in self.parts(unit) {
            match part.kind {
                PART_CONTENT if part.span == 1 => columns[part.column] = columns[part.column].max(self.width(c)?),
                PART_BESIDE => beside[part.column] += self.width(c)?,
                _ => {}
            }
        }
        for (column, beside) in columns.iter_mut().zip(beside) {
            *column += beside;
        }
        for (c, part) in self.parts(unit).filter(|(_, part)| part.kind == PART_CONTENT && part.span > 1) {
            let under = &mut columns[part.column..part.column + part.span];
            let short = self.width(c)? - under.iter().sum::<f64>();
            if short > 0.0 {
                under.iter_mut().for_each(|w| *w += short / part.span as f64);
            }
        }
        Some(columns)
    }
    // How much narrower `unit` is without the space its last base ends in (`base_text`).
    pub(super) fn space_after(&self, unit: usize) -> Option<f64> {
        let columns = self.columns(unit)?;
        let Some((base, _)) = self.parts(unit).find(|(_, p)| p.level == 0 && p.column + 1 == columns.len()) else { return Some(0.0) };
        let Some(at) = self.runs_of(base).rev().find(|&at| self.runs[at].kind == RUN_TEXT) else { return Some(0.0) };
        // (…none where its spacing takes all of it)
        let space = measure_word(&self.runs[at], &[0xA0])?.max(0.0);
        let mut others = 0.0f64;
        for (c, part) in self.parts(unit).filter(|(_, p)| p.level != 0 && p.kind == PART_CONTENT && p.column + p.span == columns.len()) {
            let before: f64 = columns[part.column..columns.len() - 1].iter().sum();
            others = others.max(self.width(c)? - before);
        }
        Some((columns.last()? - others.max(self.width(base)? - space)).clamp(0.0, space))
    }
    // How much of the `free` room round the content of part `c` `spread` leaves before it, and after it.
    fn room(&self, c: usize, free: f64) -> [f64; 2] {
        let gaps = || {
            let mut gaps = 0;
            let mut last: Option<Edge> = None;
            let mut spaced = false;
            for at in self.runs_of(c) {
                match (self.runs[at].kind, self.run_texts[at].as_deref()) {
                    (RUN_TEXT, Some(text)) => {
                        let mut end = 0;
                        for piece in pieces(text) {
                            spaced |= text[end..piece.start].iter().any(|&u| is_ws_u16(u));
                            let [first, ends_in] = edges_of(&text[piece.clone()]);
                            gaps += last.map_or(0, |last| Gap::between(last, spaced, first).count);
                            (last, spaced, end) = (Some(ends_in), false, piece.end);
                        }
                        spaced |= end < text.len();
                    }
                    (RUN_ATOMIC, _) => {
                        gaps += last.map_or(0, |last| Gap::between(last, spaced, None).count);
                        (last, spaced) = (Some(None), false);
                    }
                    _ => {}
                }
            }
            f64::from(gaps)
        };
        let rtl = self.inputs[c].get().from_right();
        match self.inputs[c].get().text_align {
            ALIGN_START if rtl => [free, 0.0],
            ALIGN_START => [0.0, free],
            ALIGN_BETWEEN if gaps() > 0.0 => [0.0; 2],
            ALIGN_AROUND => [free / (2.0 * (gaps() + 1.0)); 2],
            _ => [free / 2.0; 2],
        }
    }
}

// Whether room goes in beside the character `c` when a line is spread: an ideograph, a kana or their punctuation, as
// `text-justify: auto` does in such text (CSS Ruby 1 §4.3, CSS Text 3 §7.3; Chrome and Firefox have none between hangul, nor in
// Latin but at its spaces).
fn is_spread(c: u32) -> bool {
    matches!(c, 0x2E80..=0x312F | 0x3190..=0xA4CF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF9F | 0x20000..=0x3FFFF)
}
// The first and the last character of a stretch of a spread line, `None` those of an atomic.
type Edge = Option<u32>;
fn edges_of(piece: &[u16]) -> [Edge; 2] {
    [Some(code_point(piece, 0, piece.len())), last_base(piece).map(|(_, last)| last)]
}
// The room between two stretches of a spread line, in shares of what is free: one at white space, and one more after an ideograph
// before that; one beside an ideograph, or an atomic. And how many of them the first has (Chrome and Firefox: an ideograph has
// what is after it, and what is before it where no ideograph or space is).
#[derive(Clone, Copy, Default)]
struct Gap {
    count: u32,
    before: u32,
}
impl Gap {
    fn between(last: Edge, spaced: bool, first: Edge) -> Gap {
        let trails = u32::from(last.is_none_or(is_spread));
        match spaced {
            true => Gap { count: 1 + trails, before: trails },
            false => Gap { count: trails.max(u32::from(first.is_none_or(is_spread))), before: trails },
        }
    }
}
// The stretches of `text` room goes in between, its white space in none.
fn pieces(text: &[u16]) -> Vec<std::ops::Range<usize>> {
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    let mut last: Option<u32> = None;
    let mut at = 0;
    while at < text.len() {
        let c = code_point(text, at, text.len());
        let end = at + if c > 0xFFFF { 2 } else { 1 };
        if is_ws_u16(text[at]) {
            last = None;
        } else {
            match (last, out.last_mut()) {
                (Some(before), Some(piece)) if !is_spread(before) && !is_spread(c) => piece.end = end,
                _ => out.push(at..end),
            }
            last = Some(c);
        }
        at = end;
    }
    out
}

// How far the annotations of the unit that run `at` of `runs` is go over the text on either side of it, `[before, after]`:
// CSS Ruby 1 §4.5 leaves how far, and over what, to the UA, and this is Chrome's (Firefox never does) — no further than half
// the annotation's font size nor past the room its base leaves on that side, over text in a font no larger than the base's, no
// more of it than there is, half where another unit is on its other side, and none beside emphasis marks it would be over.
pub(super) fn overhangs(pass: &Pass, runs: &[Run], run_texts: &[RunText], at: usize) -> Option<[f64; 2]> {
    let unit = runs[at].font as usize;
    let columns = pass.columns(unit)?;
    let last = columns.len() - 1;
    let edges = |level: fn(i32) -> bool| pass.parts(unit).filter(move |(_, p)| p.kind == PART_CONTENT && level(p.level)).collect::<Vec<_>>();
    let (bases, annotations) = (edges(|level| level == 0), edges(|level| level != 0));
    let Some(size) = annotations.iter().map(|(_, p)| p.size).reduce(f64::min) else { return Some([0.0; 2]) };
    if annotations.is_empty() || pass.parts(unit).any(|(_, p)| p.kind == PART_BESIDE) {
        return Some([0.0; 2]);
    }
    let spaces = annotations.iter().any(|(_, p)| p.overhang == OVER_SPACES);
    let rtl = pass.inputs[unit].get().from_right();
    // (…whether any is over the bases, and under them)
    let sides = [annotations.iter().any(|(_, p)| p.level > 0), annotations.iter().any(|(_, p)| p.level < 0)];
    let mut out = [0.0; 2];
    for side in 0..2 {
        // (…the base at that end of the line's own order)
        let column = if side == 0 { 0 } else { last };
        let Some(&(base, part)) = bases.iter().find(|(_, p)| p.column == column) else { continue };
        let own = pass.width(base)?;
        let free = columns[column] - own;
        // (…none at a base of nothing: Chrome)
        if free <= LAYOUT_UNIT || own <= 0.0 {
            continue;
        }
        let room = pass.room(base, free)[if rtl { 1 - side } else { side }];
        // (…`spaces` as far as they go)
        let most = if spaces { f64::INFINITY } else { size / 2.0 };
        out[side] = room.min(most).min(beside(runs, run_texts, at, side == 1, part.size, sides, spaces)?);
    }
    Some(out)
}
// How wide the text beside run `at` is, `after` it or before it, that an annotation may go over: none where it is no text of
// its own line's, or larger than `size`, or its emphasis marks are on one of the annotation's `sides`; `spaces_of` it alone, with
// `ruby-overhang: spaces`.
fn beside(runs: &[Run], run_texts: &[RunText], at: usize, after: bool, size: f64, sides: [bool; 2], spaces: bool) -> Option<f64> {
    let step = |at: usize| if after { Some(at + 1).filter(|&at| at < runs.len()) } else { at.checked_sub(1) };
    let mut next = step(at);
    while let Some(k) = next.filter(|&k| matches!(runs[k].kind, RUN_OPEN | RUN_CLOSE) && runs[k].plain == 0.0) {
        next = step(k);
    }
    let collides = |run: &Run| (0..2).any(|side| sides[side] && run.marked[side]);
    let Some(k) = next.filter(|&k| runs[k].kind == RUN_TEXT && runs[k].size <= size && !collides(&runs[k])) else { return Some(0.0) };
    let Some(text) = run_texts[k].as_deref().filter(|t| !t.is_empty()) else { return Some(0.0) };
    // (…as much of it as half of any annotation is likely to reach)
    const NEAR: usize = 8;
    let near = if after { &text[..text.len().min(NEAR)] } else { &text[text.len().saturating_sub(NEAR)..] };
    let mut other = step(k);
    while let Some(o) = other.filter(|&o| matches!(runs[o].kind, RUN_OPEN | RUN_CLOSE)) {
        other = step(o);
    }
    // (…white space at an edge of the lines is none)
    if other.is_none() && text.iter().all(|&u| is_ws_u16(u)) {
        return Some(0.0);
    }
    let preserved = crate::walk::preserving(runs[k].ws_mode);
    let near = if spaces { spaces_of(near, after, preserved) } else { near };
    let shared = near.len() == text.len() && other.is_some_and(|o| runs[o].kind == RUN_ATOMIC && run_texts[o].is_some());
    // (…with the blank half of the fullwidth bracket beside it, or quarter of the middle dot)
    let rest = if after { &text[near.len()..] } else { &text[..text.len() - near.len()] };
    let glyph = if after { rest.first() } else { rest.last() };
    let blank = match glyph.filter(|_| spaces) {
        Some(glyph) => blank_of(*glyph, measure_word(&runs[k], std::slice::from_ref(glyph))?, runs[k].size, after),
        None => 0.0,
    };
    // (…what no line breaks apart from the ruby, whatever else is before it or after it on its own)
    let near = if spaces { near } else { unbroken(near, after) };
    // (…white space that collapses as the one space it is)
    let near: Vec<u16> = match preserved {
        true => near.to_vec(),
        false => near.chunk_by(|&a, &b| is_ws_u16(a) && is_ws_u16(b)).flat_map(|piece| if is_ws_u16(piece[0]) { &[0x20] } else { piece }).copied().collect(),
    };
    Some((measure_word(&runs[k], &near)? + blank) / if shared { 2.0 } else { 1.0 })
}

// What of `text` is on one line at its start, or at its end, wherever it breaks: a word of it or a part of one, and the white
// space on that side.
fn unbroken(text: &[u16], start: bool) -> &[u16] {
    let blank = |u: &u16| is_ws_u16(*u);
    let end_of = |from: usize, to: usize| piece_end(text, from, to, false, Strictness::Normal);
    if start {
        let from = text.iter().position(|u| !blank(u)).unwrap_or(text.len());
        let to = text[from..].iter().position(blank).map_or(text.len(), |at| from + at);
        return &text[..end_of(from, to)];
    }
    let to = text.iter().rposition(|u| !blank(u)).map_or(0, |at| at + 1);
    let mut from = text[..to].iter().rposition(blank).map_or(0, |at| at + 1);
    while end_of(from, to) < to {
        from = end_of(from, to);
    }
    &text[from..]
}
// The spaces `text` starts in, or ends in, that `ruby-overhang: spaces` goes over (§4.4): white space, a no-break space and the
// other space separators — one that collapses too (Chrome, which alone has the value, and its tests in WPT) — but no tab stop.
fn spaces_of(text: &[u16], start: bool, preserved: bool) -> &[u16] {
    let space = |&u: &u16| matches!(u, 0x20 | 0xA0 | 0x1680 | 0x2000..=0x200A | 0x202F | 0x205F | 0x3000) || !preserved && is_ws_u16(u);
    if start {
        &text[..text.iter().position(|u| !space(u)).unwrap_or(text.len())]
    } else {
        &text[text.iter().rposition(|u| !space(u)).map_or(0, |at| at + 1)..]
    }
}
// …and how much of the character `u` on that side, `advance` wide in a font of `size`, is blank by it: half a fullwidth opening
// bracket before it and half a closing one, a comma or a full stop after it, and a quarter of a middle dot (CSS Text 4 §8.3),
// which some fonts have narrow.
fn blank_of(u: u16, advance: f64, size: f64, before: bool) -> f64 {
    match u {
        0x3008 | 0x300A | 0x300C | 0x300E | 0x3010 | 0x3014 | 0x3016 | 0x3018 | 0x301A | 0x301D | 0xFF08 | 0xFF3B | 0xFF5B | 0xFF5F if before => advance / 2.0,
        0x3001 | 0x3002 | 0x3009 | 0x300B | 0x300D | 0x300F | 0x3011 | 0x3015 | 0x3017 | 0x3019 | 0x301B | 0x301E | 0x301F | 0xFF09 | 0xFF0C | 0xFF0E | 0xFF3D | 0xFF5D | 0xFF60 if !before => advance / 2.0,
        0x30FB | 0xFF1A | 0xFF1B => advance / 4.0,
        0xB7 | 0x2027 if advance >= size - LAYOUT_UNIT => advance / 4.0,
        _ => 0.0,
    }
}

// The parts of `unit` on a first line that a `::first-line` styles: in its colours and its decorations, but in no font of its
// — which line a unit is on depends on how wide it is.
pub(super) fn on_first_line(unit: usize, pass: &Pass, boxes: &mut [Box]) {
    let same = Head::read(&pass.inputs[unit].get(), pass.grids).same_on_first;
    for (part, _) in pass.parts(unit) {
        boxes[part].on_first_line = true;
        if same {
            put_on_first_line(part);
        }
    }
}

// The intrinsic width of a unit, its `min-content` and its `max-content` one: no line breaks in it.
pub(super) fn intrinsic(unit: usize, pass: &Pass) -> Option<(f64, f64)> {
    let width = pass.columns(unit)?.iter().sum();
    Some((width, width))
}

// What `measure_unit` found of a unit, for `settle` to put it on its line by.
pub(super) struct Measured {
    unit: usize,
    head: Head,
    // How far the lines of its bases reach over and under the baseline, their `line-height` and all,
    line: [f64; 2],
    // …and, by level, the em boxes in each part, which abut, and its box's edges.
    levels: Vec<(i32, Reach)>,
    // How tall the emphasis marks of its bases are.
    marks: [f64; 2],
    space_after: f64,
}
#[derive(Clone, Copy, Default)]
struct Reach {
    em: [f64; 2],
    edge: [f64; 2],
    // (…whether any part of the level is to be seen)
    shown: bool,
}
impl Reach {
    fn with(self, o: Reach) -> Reach {
        let most = |a: [f64; 2], b: [f64; 2]| [a[0].max(b[0]), a[1].max(b[1])];
        Reach { em: most(self.em, o.em), edge: most(self.edge, o.edge), shown: self.shown || o.shown }
    }
}

// A unit's parts laid out, each across its columns; `[before, after]` what of it is over its neighbours (`overhangs`).
#[allow(clippy::too_many_arguments)]
pub(super) fn measure_unit(unit: usize, [before, after]: [f64; 2], pass: &Pass, boxes: &mut [Box], failed: &Cell<bool>) -> Option<Measured> {
    let columns = pass.columns(unit)?;
    let n = pass.inputs[unit].get();
    let total: f64 = columns.iter().sum();
    let mut found = Measured { unit, head: Head::read(&n, pass.grids), line: [0.0; 2], levels: Vec::new(), marks: [0.0; 2], space_after: pass.space_after(unit)? };
    for (c, part) in pass.parts(unit) {
        let start: f64 = columns[..part.column].iter().sum();
        let width: f64 = columns[part.column..part.column + part.span].iter().sum();
        // (…its columns from the right where its lines run from there)
        let x = if n.from_right() { total - start - width } else { start } - before;
        if part.kind == PART_CONTAINER {
            (boxes[c].x, boxes[c].w) = (x, width);
            continue;
        }
        let k = pass.inputs[c].get();
        let margins = k.decl_margin_x;
        let hidden = part.kind == PART_HIDDEN;
        let own = if hidden || part.kind == PART_BESIDE { pass.width(c)? } else { width - pass.beside_width(unit, part)? };
        let w = (own - margins).max(0.0);
        measure(c, w, f64::NAN, pass.inputs, pass.runs, pass.run_texts, pass.grids, pass.children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0);
        boxes[c].x = x + Input::m(k.ml) + if part.kind == PART_BESIDE && !n.from_right() { width - own } else { 0.0 };
        boxes[c].hidden = hidden;
        // (…an annotation of nothing no wider than that: Chrome and Firefox)
        let shown = !hidden && !(part.level != 0 && pass.width(c)? <= 0.0);
        if !shown {
            boxes[c].w = 0.0;
        }
        if part.kind == PART_BESIDE {
            continue;
        }
        let (first, last) = (boxes[c].first_baseline.unwrap_or(boxes[c].h), boxes[c].last_baseline.unwrap_or(boxes[c].h));
        let flip = |[start, end]: [f64; 2]| if n.over_is_end() { [end, start] } else { [start, end] };
        if part.level == 0 {
            // (…not its own edges, which are an inline box's)
            let [over, under] = flip([first - k.pt - k.bt, boxes[c].h - first - k.pb - k.bb]);
            found.line = [found.line[0].max(over), found.line[1].max(under)];
            found.marks = [found.marks[0].max(part.marks[0]), found.marks[1].max(part.marks[1])];
        }
        let mut em = pass.em_reach(c, &part, first, boxes, flip);
        // Its box as tall as its font's content box, as an inline box's is, whatever its `line-height`.
        let [over, under] = [part.content_asc, part.content_h - part.content_asc];
        let [start, end] = flip([over, under]);
        let top = k.pt + k.bt;
        let shift = top + start - first;
        if shift != 0.0 {
            shift_contents(c, shift, pass.inputs, pass.children, boxes);
            contents_moved(c);
        }
        let b = &mut boxes[c];
        for at in [&mut b.first_baseline, &mut b.last_baseline, &mut b.inline_block_baseline].into_iter().flatten() {
            *at += shift;
        }
        b.first_baseline = Some(top + start);
        b.h = top + start + (last - first) + end + k.pb + k.bb;
        let outside = flip([Input::m(k.mt) + top, k.pb + k.bb + Input::m(k.mb)]);
        let more = flip([0.0, last - first]);
        let mut edge = [over + more[0] + outside[0], under + more[1] + outside[1]];
        for side in 0..2 {
            em[side] += more[side] + if part.level == 0 { 0.0 } else { outside[side] + part.marks[side] };
            edge[side] = edge[side].max(em[side]);
        }
        let reach = Reach { em, edge, shown };
        match found.levels.iter_mut().find(|(level, _)| *level == part.level) {
            Some((_, there)) => *there = there.with(reach),
            None => found.levels.push((part.level, reach)),
        }
    }
    boxes[unit].w = total - before - after;
    Some(found)
}
impl Pass<'_> {
    // How much of the columns a part is over an annotation beside its base takes, where the part is that base or over it alone.
    fn beside_width(&self, unit: usize, part: Part) -> Option<f64> {
        let mut width = 0.0;
        for (c, _) in self.parts(unit).filter(|(_, p)| p.kind == PART_BESIDE && part.span == 1 && p.column == part.column) {
            width += self.width(c)?;
        }
        Some(width)
    }
    // How far over and under the baseline of part `c`, `baseline` from its start, its content reaches: the em box of each of its
    // texts, centred in the content box of its font, and the margin box of each atomic; its own font's where it has none.
    fn em_reach(&self, c: usize, part: &Part, baseline: f64, boxes: &[Box], flip: impl Fn([f64; 2]) -> [f64; 2]) -> [f64; 2] {
        let mut reach: Option<[f64; 2]> = None;
        let mut take = |[over, under]: [f64; 2]| reach = Some(reach.map_or([over, under], |r| [r[0].max(over), r[1].max(under)]));
        for at in self.runs_of(c) {
            let run = &self.runs[at];
            match run.kind {
                RUN_TEXT if self.run_texts[at].as_deref().is_some_and(|t| t.iter().any(|&u| !is_ws_u16(u))) => {
                    let middle = run.asc - run.line_height / 2.0;
                    take([middle + run.size / 2.0, run.size / 2.0 - middle]);
                }
                RUN_ATOMIC if run.font >= 0 => {
                    let (k, b) = (self.inputs[run.font as usize].get(), &boxes[run.font as usize]);
                    take(flip([baseline - b.y + Input::m(k.mt), b.y + b.h + Input::m(k.mb) - baseline]));
                }
                _ => {}
            }
        }
        reach.unwrap_or_else(|| {
            let middle = part.content_asc - part.content_h / 2.0;
            [middle + part.size / 2.0, part.size / 2.0 - middle]
        })
    }
}

// The units of one segment on the lines of their block, each put on its run (`runs`, by the place in `units` beside each): their levels in line
// with one another, and the line's `line-height` made as much taller as the annotations need past it — CSS Ruby 1 §3.6 (csswg-drafts#5963), as
// Firefox has it: on the side they need it, where the two sides together have too little.
pub(super) fn settle(units: &[(usize, Measured)], runs: &mut [Run], pass: &Pass, boxes: &mut [Box]) {
    let mut levels: Vec<(i32, Reach)> = Vec::new();
    let mut line = [f64::NEG_INFINITY; 2];
    let mut marks = [0.0f64; 2];
    for (_, unit) in units {
        marks = [marks[0].max(unit.marks[0]), marks[1].max(unit.marks[1])];
        line = [line[0].max(unit.line[0]), line[1].max(unit.line[1])];
        for &(level, reach) in &unit.levels {
            match levels.iter_mut().find(|(l, _)| *l == level) {
                Some((_, there)) => *there = there.with(reach),
                None => levels.push((level, reach)),
            }
        }
    }
    let Some((_, first)) = units.first() else { return };
    levels.sort_unstable_by_key(|(level, _)| level.abs());
    // How far over the line's baseline that of each level is, and how far the outermost reach.
    let mut baselines = vec![(0, 0.0)];
    let mut needs = [first.head.content_asc, first.head.content_h - first.head.content_asc];
    let base = levels.iter().find(|(level, _)| *level == 0).map_or([0.0; 2], |(_, reach)| reach.em);
    let mut pen = base;
    let content = needs;
    for &(level, reach) in levels.iter().filter(|(level, _)| *level != 0) {
        let side = usize::from(level < 0);
        let away = pen[side] + reach.em[1 - side];
        baselines.push((level, if side == 0 { away } else { -away }));
        if reach.shown {
            pen[side] = away + reach.em[side];
            needs[side] = needs[side].max(away + reach.edge[side]);
        }
    }
    // (…the marks of the bases past the annotations: CSS Text Decoration 4 §3.4)
    for side in (0..2).filter(|&side| marks[side] > 0.0) {
        needs[side] = needs[side].max(pen[side] + marks[side]);
    }
    let need = [needs[0] - content[0], needs[1] - content[1]];
    let has = [line[0] - content[0], line[1] - content[1]];
    let mut room = has;
    if levels.iter().any(|(level, reach)| *level != 0 && reach.shown) || marks != [0.0; 2] {
        if need[0] > has[0] && need[1] > has[1] {
            room = need;
        } else {
            let short = need[0] + need[1] - has[0] - has[1];
            if short > 0.0 {
                room[usize::from(need[1] > has[1])] += short;
            }
        }
    }
    let [asc, desc] = [content[0] + room[0], content[1] + room[1]];
    for (at, unit) in units {
        let n = pass.inputs[unit.unit].get();
        let start = if n.over_is_end() { desc } else { asc };
        let mut spans: Vec<(i32, [f64; 2])> = Vec::new();
        for (c, part) in pass.parts(unit.unit).filter(|(_, part)| part.kind != PART_CONTAINER) {
            if part.kind == PART_BESIDE {
                // (…in the middle of its base's em box)
                let middle = (pen[0] - pen[1]) / 2.0;
                boxes[c].y = start + if n.over_is_end() { middle } else { -middle } - boxes[c].h / 2.0;
                continue;
            }
            if part.level == 0 && marks != [0.0; 2] {
                move_marks(c, [pen[0] - base[0], pen[1] - base[1]]);
            }
            let over = baselines.iter().find(|(level, _)| *level == part.level).map_or(0.0, |(_, over)| *over);
            boxes[c].y = start + if n.over_is_end() { over } else { -over } - boxes[c].first_baseline.unwrap_or(0.0);
            let of = [boxes[c].y, boxes[c].y + boxes[c].h];
            match spans.iter_mut().find(|(level, _)| *level == part.level) {
                Some((_, span)) => *span = [span[0].min(of[0]), span[1].max(of[1])],
                None => spans.push((part.level, of)),
            }
        }
        for (c, part) in pass.parts(unit.unit).filter(|(_, part)| part.kind == PART_CONTAINER) {
            let [top, bottom] = spans.iter().find(|(level, _)| *level == part.level).map_or([0.0; 2], |(_, span)| *span);
            (boxes[c].y, boxes[c].h) = (top, bottom - top);
        }
        let b = &mut boxes[unit.unit];
        (b.h, b.first_baseline, b.last_baseline) = (asc + desc, Some(start), Some(start));
        let run = &mut runs[*at];
        (run.asc, run.line_height, run.metric) = (run.asc + asc, asc + desc, b.w);
    }
}
impl Measured {
    pub(super) fn segment(&self) -> usize {
        self.head.segment
    }
    pub(super) fn space_after(&self) -> f64 {
        self.space_after
    }
}

// The one line of a base or an annotation spread over the `width` its columns have, by its `ruby-align` (§4.3): the free room at the ends and,
// but for `start` and `center`, between its characters where text is justified (`Gap`). What the text of a spread line covers is the whole
// width, each character's share after it, as Chrome and Firefox have it; of another its characters alone (Firefox).
pub(super) fn spread(ll: &mut LineLayout, runs: &[Run], run_texts: &[RunText], width: f64, align: u8, rtl: bool) -> Option<()> {
    // (…none in a line of nothing)
    let Some([left, right]) = ll.reach else { return Some(()) };
    let free = width - (right - left);
    if free <= LAYOUT_UNIT || ll.first != ll.last {
        return Some(());
    }
    struct Item {
        x: f64,
        w: f64,
        row: Option<(usize, usize, usize)>,
        // (…its first and last characters as they are drawn)
        edges: [Edge; 2],
    }
    let mut items: Vec<Item> = ll.atomics.iter().map(|a| Item { x: a.x, w: runs[a.run].metric, row: None, edges: [None; 2] }).collect();
    for (at, row) in ll.texts.iter().enumerate() {
        let (run, start, end) = (row[0] as usize, row[1] as usize, row[2] as usize);
        if row[10] as u8 & NO_PIECE != 0 {
            continue;
        }
        let text = run_texts[run].as_deref()?;
        if row[13] % 2.0 != 0.0 || start == end {
            let [first, ends_in] = if start == end { [Some(0x2D); 2] } else { edges_of(&text[start..end]) };
            items.push(Item { x: row[3], w: row[6], row: Some((at, start, end)), edges: if row[13] % 2.0 != 0.0 { [ends_in, first] } else { [first, ends_in] } });
            continue;
        }
        for piece in pieces(&text[start..end]) {
            let x = row[3] + measure_at(&runs[run], &text[start..start + piece.start], row[8])?;
            let w = measure_word(&runs[run], &text[start + piece.start..start + piece.end])?;
            items.push(Item { x, w, row: Some((at, start + piece.start, start + piece.end)), edges: edges_of(&text[start + piece.start..start + piece.end]) });
        }
    }
    items.sort_by(|a, b| a.x.total_cmp(&b.x));
    let last = items.len().saturating_sub(1);
    // (…whether white space is before each, the room there, and how much is before that)
    let spaced: Vec<bool> = (0..items.len()).map(|k| k > 0 && items[k].x > items[k - 1].x + items[k - 1].w + 0.01).collect();
    let gaps: Vec<Gap> = (0..items.len()).map(|k| if k == 0 { Gap::default() } else { Gap::between(items[k - 1].edges[1], spaced[k], items[k].edges[0]) }).collect();
    let shares: Vec<f64> = gaps.iter().scan(0, |sum, gap| { *sum += gap.count; Some(f64::from(*sum)) }).collect();
    let total = shares.last().copied().unwrap_or(0.0);
    let to_start = -left;
    let (lead, gap) = match align {
        ALIGN_START => (if rtl { free } else { 0.0 }, 0.0),
        ALIGN_BETWEEN if total > 0.0 => (0.0, free / total),
        ALIGN_AROUND => (free / (2.0 * (total + 1.0)), free / (total + 1.0)),
        _ => (free / 2.0, 0.0),
    };
    let moved = |k: usize| to_start + lead + shares.get(k).copied().unwrap_or(0.0) * gap;
    let spreads = matches!(align, ALIGN_AROUND | ALIGN_BETWEEN);
    // Where what is at `x` goes: with the first item at or after it, as an edge that opens before it does, or with the last one that ends there,
    // an edge that closes after it.
    let (starts, ends): (Vec<f64>, Vec<f64>) = items.iter().map(|i| (i.x, i.x + i.w)).unzip();
    // (…how much of the room before item `k` is its own)
    let own = |k: usize| if k == 0 && spreads { lead } else if spaced[k] { 0.0 } else { f64::from(gaps[k].count - gaps[k].before) * gap };
    let cell_start = |k: usize| starts[k] + moved(k) - own(k);
    let cell_end = |k: usize| match k == last {
        true => ends[k] + moved(k) + if align == ALIGN_AROUND { lead } else { 0.0 },
        false => ends[k] + moved(k) + f64::from(gaps[k + 1].before) * gap,
    };
    // (…past the last of them, at the end of its room)
    let past = |x: f64| ends.last().filter(|&&end| x >= end - 0.01).map_or(x + moved(last), |end| cell_end(last) + (x - end));
    let opens = |x: f64| starts.iter().position(|&s| s >= x - 0.01).map_or_else(|| past(x), |k| cell_start(k) - (starts[k] - x));
    let closes = |x: f64| ends.iter().rposition(|&e| e <= x + 0.01).map_or(x + to_start + lead, |k| cell_end(k) + (x - ends[k]));
    for f in &mut ll.frags {
        let (from, to) = (opens(f[1]), closes(f[1] + f[3]));
        (f[1], f[3]) = (from, (to - from).max(0.0));
    }
    for a in &mut ll.atomics {
        let k = starts.iter().position(|&s| s == a.x).unwrap_or(0);
        a.x += moved(k);
    }
    for (_, x, ..) in &mut ll.oofs {
        *x = opens(*x);
    }
    let rows = std::mem::take(&mut ll.texts);
    for (k, item) in items.iter().enumerate() {
        let Some((at, start, end)) = item.row else { continue };
        let mut row = rows[at];
        let x = item.x + moved(k);
        row[1] = start as f64;
        row[2] = end as f64;
        row[8] += item.x - row[3];
        row[3] = x;
        row[6] = cell_end(k) - x;
        row[7] = 0.0;
        row[10] = f64::from(rows[at][10] as u8 & ON_FIRST_LINE | if k > 0 { BESIDE_BEFORE } else { rows[at][10] as u8 & BESIDE_BEFORE } | if k < last { BESIDE_AFTER } else { rows[at][10] as u8 & BESIDE_AFTER });
        row[11] = ll.texts.len() as f64;
        row[TEXT_ROW_SPACES] = if spaced[k] { cell_end(k - 1) - x } else { 0.0 };
        row[TEXT_ROW_ROOM] = own(k);
        row[TEXT_ROW_ROOM + 1] = cell_end(k) - (x + item.w);
        ll.texts.push(row);
    }
    // (…its white space where it was, from the start)
    ll.texts.extend(rows.into_iter().filter(|r| r[10] as u8 & NO_PIECE != 0).map(|mut r| {
        r[3] = opens(r[3]);
        r
    }));
    ll.reach = Some(if spreads { [0.0, width] } else { [lead, lead + right - left] });
    Some(())
}

// MULTI-COLUMN layout (CSS Multi-column 1, CSS Fragmentation 3). A multicol container's content is laid out once, in one
// STRIP as wide as a column — the ordinary block flow, its floats and margins where that puts them — and the strip then cut
// into columns (`break_columns`): where a line or a box that is not to be split would cross the end of one, the next starts
// at its top. `place` puts everything where the strip has it, and `place_columns` moves it into its column last of all: a box
// a cut goes through has a PIECE in each column it reaches, and its own box is what holds them all.
//
// A `column-span: all` box is on the strip too, laid out at the container's width: the content before it and the content
// after are cut into rows of columns of their own (§6).

use super::*;
use crate::deep_stack::on_deep_stack;

// What the walk says of a box's breaks (`Input::breaks`): a forced break before or after it, one to avoid there, or inside;
// that it is a SPANNER — a `column-span: all` box in the formatting context of a multicol container — and, of a container,
// that its columns are filled one after the other (`column-fill: auto`); and that its content is painted in it alone (paint
// containment).
pub(crate) const BREAK_BEFORE: u8 = 1;
pub(crate) const BREAK_AFTER: u8 = 2;
pub(crate) const AVOID_BEFORE: u8 = 4;
pub(crate) const AVOID_AFTER: u8 = 8;
pub(crate) const AVOID_INSIDE: u8 = 16;
pub(crate) const SPANNER: u8 = 32;
pub(crate) const FILL_AUTO: u8 = 64;
pub(crate) const PAINT_CONTAINED: u8 = 128;

// The fewest lines of a paragraph a break leaves before it and after it: the initial values of `orphans` and `widows`, which
// the style engine has neither of.
const ORPHANS: usize = 2;
const WIDOWS: usize = 2;
// Two lengths this near are one: a strip's positions are summed box by box.
const EPS: f64 = 1e-6;
// How many times a row's columns are made longer by what the next box lacks before they are by a share of the strip instead.
const FINE_STEPS: usize = 64;
// The most columns a row has, however little of the strip each one shows: the last holds the rest.
const MOST_COLUMNS: usize = 10_000;

impl Input {
    pub(super) fn multicol(&self) -> bool {
        (self.column_count != 0 || !self.column_width.is_nan()) && matches!(self.display, DISPLAY_BLOCK | DISPLAY_TEXT_BLOCK)
    }
    pub(super) fn spans(&self) -> bool {
        self.breaks & SPANNER != 0
    }
    // The columns' number, width and gap in a content box `room` wide: §3.4's pseudo-algorithm.
    pub(super) fn column_plan(&self, room: f64) -> Option<ColumnPlan> {
        if !self.multicol() {
            return None;
        }
        let gap = bounded(self.flex_main_gap + self.flex_main_gap_frac * room, self.flex_main_gap_math, room).max(0.0);
        let fit = |width: f64| ((room + gap) / (width + gap).max(1.0) + LINE_FIT_EPS).floor().max(1.0);
        let count = match (self.column_count, crate::walk::f32_exact(self.column_width)) {
            (count, width) if is_auto(width) => f64::from(count),
            (0, width) => fit(width),
            (count, width) => fit(width).min(f64::from(count)),
        };
        Some(ColumnPlan { count: count as usize, width: ((room + gap) / count - gap).max(0.0), gap, room })
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ColumnPlan {
    pub(super) count: usize,
    pub(super) width: f64,
    gap: f64,
    // …and the content box they are in, which a spanner is as wide as.
    room: f64,
}
impl ColumnPlan {
    // Where column `k` starts across the content box.
    fn column_x(&self, k: usize, rtl: bool) -> f64 {
        let along = k as f64 * (self.width + self.gap);
        if rtl { self.room - self.width - along } else { along }
    }
}

// The intrinsic widths of a container whose content has the ones `(min, max)`, and whose spanners `spanners`: as many columns
// as it asks for by number, each that wide; with a `column-width`, that many so wide, and at the least one no wider. (The
// spec leaves it to Sizing, which says nothing of it. Firefox's, and css/css-multicol/multicol-width-005's; Chrome has the
// columns as wide as the content where that is wider.)
pub(super) fn intrinsic(n: &Input, (min, max): (f64, f64), spanners: (f64, f64)) -> (f64, f64) {
    let count = f64::from(n.column_count.max(1));
    let all = |width: f64| width * count + bounded(n.flex_main_gap, n.flex_main_gap_math, 0.0).max(0.0) * (count - 1.0);
    let width = crate::walk::f32_exact(n.column_width);
    let (min, max) = if is_auto(width) { (all(min), all(max)) } else { (min.min(width), all(width)) };
    (min.max(spanners.0), max.max(spanners.1))
}

// ── what the layout of a container leaves ────────────────────────────────────────────────────────────────────────────

// A line of a paragraph, `[top, bottom, baseline]` from its block's border edge.
type Line = [f64; 3];
// The columns a container's strip was cut into, all of it from the container's border box, in its own frame.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct UsedColumns {
    plan: ColumnPlan,
    rtl: bool,
    // The content box's left edge.
    left: f64,
    rows: Vec<Row>,
    // The lines of the blocks on the strip, and where across the content box each spanner is, by record counted from the
    // container's.
    lines: Vec<(usize, std::rc::Rc<[Line]>)>,
    spanners: Vec<(usize, f64)>,
}
// One row of columns, or one spanner, down the container.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    // Where it starts, and how tall it is.
    at: f64,
    height: f64,
    // Where on the strip each of its columns starts, which goes on to where the next one does, and how far down the row that
    // comes: its height, or more where something of one piece is longer.
    columns: Vec<[f64; 2]>,
    spanner: bool,
    // Whether its columns are filled one after the other to a height they are given, and not balanced; and which of the
    // container's the first of them is.
    filled: bool,
    first: usize,
}
#[derive(Default)]
struct Store {
    used: std::collections::BTreeMap<usize, UsedColumns>,
    // (…a line list for every block on a strip that is being laid out)
    lines: std::collections::BTreeMap<usize, std::rc::Rc<[Line]>>,
    pieces: std::collections::BTreeMap<usize, Vec<[f64; 4]>>,
}
thread_local! {
    static STORE: std::cell::RefCell<Option<Store>> = const { std::cell::RefCell::new(None) };
    // The width of the container the strip being laid out is in, which a spanner on it takes (NaN in a formatting context
    // of its own there), and None off any strip.
    static STRIP: Cell<Option<f64>> = const { Cell::new(None) };
}
pub(super) struct ColumnStore(Option<Store>);
impl ColumnStore {
    pub(super) fn install() -> Self {
        ColumnStore(STORE.with(|s| s.borrow_mut().replace(Store::default())))
    }
}
impl Drop for ColumnStore {
    fn drop(&mut self) {
        STORE.with(|s| *s.borrow_mut() = self.0.take());
    }
}
fn with_store<T>(f: impl FnOnce(&mut Store) -> T) -> Option<T> {
    STORE.with(|s| s.borrow_mut().as_mut().map(f))
}
// Whether any container was ever laid out, on any thread: the gate in front of a store most pages have nothing in.
static ANY_COLUMNS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
// Record `i`'s columns as a layout of it leaves them, or a kept measure put back over it: None for none.
pub(super) fn store_columns(i: usize, columns: Option<UsedColumns>) {
    if columns.is_some() {
        ANY_COLUMNS.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    with_store(|s| match columns {
        Some(columns) => s.used.insert(i, columns),
        None => s.used.remove(&i),
    });
}
// …and the ones the records `range` hold now, as `(offset into it, columns)`, in record order.
pub(super) fn columns_in(range: std::ops::Range<usize>) -> Vec<(usize, UsedColumns)> {
    if !ANY_COLUMNS.load(std::sync::atomic::Ordering::Relaxed) {
        return Vec::new();
    }
    let from = range.start;
    with_store(|s| s.used.range(range).map(|(&i, c)| (i - from, c.clone())).collect()).unwrap_or_default()
}
impl UsedColumns {
    // What it holds, as `Measured::rows` counts.
    pub(super) fn rows(&self) -> usize {
        1 + self.rows.len() + self.lines.iter().map(|(_, l)| l.len()).sum::<usize>()
    }
}

// How many strips are being laid out, on any thread: the gate in front of the thread's own, as `LINE_CLAMP_PASSES` is.
static STRIPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn strip() -> Option<f64> {
    if STRIPS.load(std::sync::atomic::Ordering::Relaxed) == 0 { None } else { STRIP.get() }
}
pub(super) fn on_strip() -> bool {
    strip().is_some()
}
// The width a spanner takes here, NaN where none does: one more condition a layout is asked under (`Asked`).
pub(super) fn spanner_room() -> f64 {
    strip().unwrap_or(f64::NAN)
}
// The strip while box `n` is measured: a container's own, no spanner's in a formatting context of its own on one, and what
// it was before when the measure ends.
pub(super) struct StripScope(Option<(Option<f64>, bool)>);
impl StripScope {
    pub(super) fn enter(n: &Input, plan: Option<&ColumnPlan>) -> Self {
        use std::sync::atomic::Ordering;
        if let Some(plan) = plan {
            STRIPS.fetch_add(1, Ordering::Relaxed);
            return StripScope(Some((STRIP.replace(Some(plan.room)), true)));
        }
        if on_strip() && (n.starts_bfc || !matches!(n.display, DISPLAY_BLOCK | DISPLAY_TEXT_BLOCK)) {
            return StripScope(Some((STRIP.replace(Some(f64::NAN)), false)));
        }
        StripScope(None)
    }
}
impl Drop for StripScope {
    fn drop(&mut self) {
        let Some((before, container)) = self.0 else { return };
        STRIP.set(before);
        if container {
            STRIPS.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}
// The lines of block `i` on a strip, whose content starts `top` down it.
pub(super) fn store_lines(i: usize, top: f64, lines: &[CountedLine]) {
    if on_strip() {
        with_store(|s| s.lines.insert(i, lines.iter().map(|l| [l.top, l.bottom, l.baseline].map(|y| top + y)).collect()));
    }
}
// Those of the records `range`, as a layout to be undone finds them (`MeasureState`).
pub(super) struct StripLines(Vec<(usize, std::rc::Rc<[Line]>)>);
impl StripLines {
    pub(super) fn of(range: std::ops::Range<usize>) -> Self {
        let lines = on_strip().then(|| with_store(|s| s.lines.range(range).map(|(&i, l)| (i, l.clone())).collect())).flatten();
        StripLines(lines.unwrap_or_default())
    }
    pub(super) fn restore(&self, range: std::ops::Range<usize>) {
        if on_strip() {
            with_store(|s| {
                range.for_each(|i| drop(s.lines.remove(&i)));
                s.lines.extend(self.0.iter().cloned());
            });
        }
    }
}
fn lines_of(i: usize) -> std::rc::Rc<[Line]> {
    with_store(|s| s.lines.get(&i).cloned()).flatten().unwrap_or_else(|| std::rc::Rc::new([]))
}

// What the spanners in block `i` on a strip take of it, their margins with them, and where the last ends down the block.
pub(super) fn spanned(i: usize, inputs: &[Cell<Input>], children: &[Vec<usize>], boxes: &[Box]) -> (f64, f64) {
    fn under(i: usize, top: f64, sum: &mut (f64, f64), inputs: &[Cell<Input>], children: &[Vec<usize>], boxes: &[Box]) {
        for &c in &children[i] {
            let (n, at) = (inputs[c].get(), top + boxes[c].y);
            if n.spans() {
                let end = at + boxes[c].h + Input::m(n.mb).max(0.0);
                *sum = (sum.0 + (end - (at - Input::m(n.mt).max(0.0)).max(sum.1)).max(0.0), end.max(sum.1));
            } else if in_flow(&n) && n.display == DISPLAY_BLOCK && !n.starts_bfc {
                on_deep_stack(|| under(c, at, sum, inputs, children, boxes));
            }
        }
    }
    let mut sum = (0.0, f64::NEG_INFINITY);
    if !spanner_room().is_nan() {
        under(i, 0.0, &mut sum, inputs, children, boxes);
    }
    sum
}

// ── the strip ────────────────────────────────────────────────────────────────────────────────────────────────────────

// Stretches of a strip, by where they start: how far down the ones that start before a point reach.
#[derive(Default)]
struct Spans(Vec<[f64; 2]>);
impl Spans {
    fn of(mut list: Vec<[f64; 2]>) -> Spans {
        list.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let mut reach = f64::NEG_INFINITY;
        list.iter_mut().for_each(|s| {
            reach = reach.max(s[1]);
            s[1] = reach;
        });
        Spans(list)
    }
    // …those that start before `at`, less than `slack` past it.
    fn reach(&self, at: f64, slack: f64) -> f64 {
        self.0[..self.0.partition_point(|s| s[0] <= at + slack)].last().map_or(f64::NEG_INFINITY, |s| s[1])
    }
}

// What a strip has to say of where it may be cut, from the container's border edge down.
#[derive(Default)]
struct Strip {
    // The stretches no cut goes through: lines and boxes of one piece.
    solids: Vec<[f64; 2]>,
    // Where one may go: the tops of the boxes and lines that something comes before, a line's with its paragraph.
    tops: Vec<(f64, Option<usize>)>,
    // The margins between boxes, which a cut in one takes with it (CSS Fragmentation 3 §5.2).
    margins: Vec<[f64; 2]>,
    // The stretches a cut is to avoid if it can: inside a box, `[top, bottom]`, or between two, both ends included.
    avoid_in: Vec<[f64; 2]>,
    avoid_at: Vec<[f64; 2]>,
    // …which of the first overflow a box around them of a height it is given, with nothing after that yet,
    beside: Vec<usize>,
    // (those by then, `[top, top of what is beside it, bottom]`)
    past: Vec<[f64; 3]>,
    // and both once they are all known, in order.
    avoided: [Spans; 2],
    // The forced breaks: where what comes before ends, and where the next column starts — above the margin of what follows.
    forced: Vec<[f64; 2]>,
    // …the lines of each paragraph,
    paragraphs: Vec<std::rc::Rc<[Line]>>,
    // …the ones of more than one, by where the first starts: that, how far down the last lines so far start, and which it is,
    long: Vec<(f64, f64, usize)>,
    // the spanners with their margins, where each is across the content box, and the lines of every block, by record.
    spanners: Vec<[f64; 2]>,
    across: Vec<(usize, f64)>,
    lines: Vec<(usize, std::rc::Rc<[Line]>)>,
    // Where the first column starts, and where the last box ends.
    start: f64,
    end: f64,
}
// A box no column end goes through: replaced, scrolling or clipping, of contained size, laid out across the strip or — a
// first stage's — into columns of its own (CSS Fragmentation 3 §4.1 "monolithic"; Chrome and Firefox take a box of
// `overflow: hidden` for one).
fn rigid(n: &Input) -> bool {
    n.replaced || n.form_control || n.is_button || n.clip & CLIP_SCROLLS != 0 || !is_auto(n.contain_size[1]) || n.orthogonal || n.line_clamp > 0 || n.multicol()
}
// Whether nothing past the end of a box is shown.
fn clips(n: &Input) -> bool {
    n.clip & CLIP_Y != 0 || n.breaks & PAINT_CONTAINED != 0
}
impl Strip {
    fn of(i: usize, inputs: &[Cell<Input>], children: &[Vec<usize>], boxes: &[Box]) -> Strip {
        let n = inputs[i].get();
        let top = n.bt + n.pt;
        let mut strip = Strip { start: top, ..Strip::default() };
        strip.contents(i, i, 0.0, Some(top), inputs, children, boxes);
        for list in [&mut strip.solids, &mut strip.margins, &mut strip.forced] {
            list.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
        }
        strip.tops.sort_by(|a, b| a.0.total_cmp(&b.0));
        strip.lines.sort_by_key(|l| l.0);
        strip.long = strip.paragraphs.iter().enumerate().filter(|(_, p)| p.len() > 1).map(|(k, p)| (p[0][0], p[p.len() - 1][0], k)).collect();
        strip.long.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut reach = f64::NEG_INFINITY;
        strip.long.iter_mut().for_each(|p| {
            reach = reach.max(p.1);
            p.1 = reach;
        });
        strip.avoided = [Spans::of(strip.avoid_in.clone()), Spans::of(std::mem::take(&mut strip.avoid_at))];
        strip
    }
    fn solid(&mut self, top: f64, bottom: f64) {
        self.end = self.end.max(bottom);
        let top = top.max(self.start);
        if bottom > top {
            self.solids.push([top, bottom]);
        }
    }
    // Box `c`, its border edge `top` down the strip — `glue` where the box around it starts, if nothing in that comes before
    // it: no break goes between the two.
    fn block(&mut self, of: usize, c: usize, top: f64, glue: Option<f64>, inputs: &[Cell<Input>], children: &[Vec<usize>], boxes: &[Box]) {
        let n = inputs[c].get();
        let bottom = top + boxes[c].h;
        self.end = self.end.max(bottom);
        // (…beside which what overflows a box before it is: a break here is none in that, if there is room for all of it)
        for k in std::mem::take(&mut self.beside) {
            let [from, to] = self.avoid_in[k];
            self.avoid_in[k] = [from.min(top), to.min(top)];
            self.past.push([from, top, to]);
        }
        if rigid(&n) {
            return self.solid(glue.unwrap_or(top), bottom);
        }
        // Its first border and padding go with what comes first in it, and its last with what comes last, where nothing of the
        // box is between the two: a break is not "between a box edge and its content" (CSS Fragmentation 3 §4.1).
        let (inner_top, mut inner_bottom) = (top + n.bt + n.pt, bottom - n.bb - n.pb);
        let (known, end) = (self.counts(), self.end);
        let glued = on_deep_stack(|| self.contents(of, c, top, Some(glue.unwrap_or(top)), inputs, children, boxes));
        if let Some(edge) = glued {
            self.solid(edge, inner_top.min(bottom));
        }
        // (…of what is past the end of one that clips it nothing is shown)
        if clips(&n) {
            self.end = end;
            self.end_at(bottom, known);
        }
        // (…what overflows it in it too)
        let reach = self.solids[known[0]..].iter().map(|s| s[1]).fold(bottom, f64::max);
        let last = self.margins[known[1]..].last().copied().filter(|m| (m[1] - inner_bottom).abs() <= EPS);
        if inner_bottom < bottom {
            let edge = inner_bottom;
            // (…with the margin before it: no break is between that and the edge either, but one before the two drops it)
            if let Some([ended, _]) = last {
                self.solid(inner_bottom, bottom);
                inner_bottom = ended;
            }
            let mut held = false;
            for s in self.solids[known[0]..].iter_mut().filter(|s| (s[1] - inner_bottom).abs() <= EPS) {
                (s[1], held) = (bottom, true);
            }
            if !held {
                self.solid(inner_bottom, bottom);
                // (…the last box in it one that may be broken, a bad place to break all the same)
                let last = children[c].iter().rev().find(|&&k| in_flow(&inputs[k].get()));
                if last.is_some_and(|&k| (top + boxes[k].y + boxes[k].h - inner_bottom).abs() <= EPS) {
                    self.avoid_at.push([inner_bottom, edge]);
                }
            }
        }
        if !is_auto(n.height) {
            let past = (known[3]..self.avoid_in.len()).filter(|&k| self.avoid_in[k][1] > bottom + EPS);
            self.beside.extend(past);
        }
        if n.breaks & AVOID_INSIDE != 0 && reach > top {
            self.avoid_in.push([top, reach]);
            // (…the last margin in one is at no break after it)
            if last.is_some() && inner_bottom == bottom {
                self.margins.pop();
            }
        }
    }
    // How much it has to say so far of solids, margins, places to break and to avoid, forced breaks, paragraphs and what is past a box,
    fn counts(&self) -> [usize; 8] {
        [self.solids.len(), self.margins.len(), self.tops.len(), self.avoid_in.len(), self.avoid_at.len(), self.forced.len(), self.paragraphs.len(), self.past.len()]
    }
    // …and nothing it said since `known` of what is past `bottom`.
    fn end_at(&mut self, bottom: f64, [solids, margins, tops, avoid_in, avoid_at, forced, paragraphs, past]: [usize; 8]) {
        for (list, known) in [(&mut self.solids, solids), (&mut self.margins, margins), (&mut self.avoid_in, avoid_in), (&mut self.avoid_at, avoid_at), (&mut self.forced, forced)] {
            let shown: Vec<[f64; 2]> = list.drain(known..).filter(|s| s[0] < bottom).map(|s| [s[0], s[1].min(bottom)]).collect();
            list.extend(shown);
        }
        self.beside.retain(|&k| k < avoid_in);
        for p in &mut self.past[past..] {
            p[2] = p[2].min(bottom);
        }
        let shown: Vec<_> = self.tops.drain(tops..).filter(|t| t.0 < bottom).collect();
        self.tops.extend(shown);
        for lines in &mut self.paragraphs[paragraphs..] {
            if lines.last().is_some_and(|l| l[0] >= bottom) {
                *lines = lines.iter().copied().filter(|l| l[0] < bottom).collect();
            }
        }
    }
    // The boxes and the lines in box `i`, the first of them to start at `glue`; what is left of that where nothing did.
    fn contents(&mut self, of: usize, i: usize, top: f64, glue: Option<f64>, inputs: &[Cell<Input>], children: &[Vec<usize>], boxes: &[Box]) -> Option<f64> {
        let n = inputs[i].get();
        if n.display == DISPLAY_TEXT_BLOCK {
            let own = lines_of(i);
            let lines: std::rc::Rc<[Line]> = own.iter().map(|l| l.map(|y| top + y)).collect();
            for (k, &[from, to, _]) in lines.iter().enumerate() {
                self.solid(glue.filter(|_| k == 0).map_or(from, |glue| glue.min(from)), to);
                if k > 0 {
                    self.tops.push((from, Some(self.paragraphs.len())));
                }
            }
            self.lines.push((i - of, own));
            let left = glue.filter(|_| lines.is_empty());
            self.paragraphs.push(lines);
            for &c in children[i].iter().filter(|&&c| inputs[c].get().float_kind != 0) {
                self.float(of, c, top + boxes[c].y, inputs, children, boxes);
            }
            return left;
        }
        // (…the items, cells and rows of any other container are flows side by side, each broken by itself)
        // (…but for a single-line flex column's items, one after the other as blocks are, its gaps as margins)
        let stacked = n.display == DISPLAY_FLEX && !n.flex_main_is_x && !n.flex_wrap && !n.flex_main_reverse;
        let flows = n.display != DISPLAY_BLOCK && !stacked;
        let first_flow = children[i].iter().filter(|&&c| flows && inputs[c].get().out_of_flow == 0).map(|&c| boxes[c].y).fold(f64::INFINITY, f64::min);
        // Where the last box in flow ended, and what it says of a break after it.
        let mut before: Option<(f64, u8)> = None;
        let mut glue = glue;
        for &c in &children[i] {
            let cn = inputs[c].get();
            let at = top + boxes[c].y;
            // (…a fieldset's legend is of one piece with its top border, the container's own above the strip)
            if cn.out_of_flow == OOF_LEGEND && i != of {
                self.solid(glue.take().map_or(at, |glue| glue.min(at)), at + boxes[c].h);
            }
            if cn.out_of_flow != 0 {
                continue;
            }
            if cn.spans() {
                // (…from where its margin starts, or the one it collapses with of a spanner right before it)
                let start = at - Input::m(cn.mt).max(0.0);
                let start = self.spanners.last().map_or(start, |last| start.max(last[1].min(at)));
                if let Some(edge) = glue.take() {
                    self.solid(edge, start);
                }
                if let Some((ended, _)) = before.take().filter(|b| b.0 < start) {
                    self.margins.push([ended, start]);
                }
                let end = at + boxes[c].h + Input::m(cn.mb).max(0.0);
                self.spanners.push([start, end.max(start)]);
                self.across.push((c - of, boxes[c].x));
                self.end = self.end.max(end);
                continue;
            }
            if cn.float_kind != 0 {
                self.float(of, c, at, inputs, children, boxes);
                continue;
            }
            if flows {
                if cn.display == DISPLAY_TABLE_ROW && boxes[c].h > 0.0 {
                    // (…a table's rows broken between, where they can be: Chrome)
                    self.avoid_in.push([at, at + boxes[c].h]);
                    self.tops.push((at, None));
                }
                self.block(of, c, at, glue.filter(|_| boxes[c].y == first_flow), inputs, children, boxes);
                continue;
            }
            if let Some((ended, after)) = before {
                let rule = after | first_break(c, inputs, children);
                // (…its own alone where it is below a float it clears)
                let margin = if cn.clear == 0 { ended } else { ended.max(at - Input::m(cn.mt).max(0.0)) };
                if at > margin {
                    self.margins.push([margin, at]);
                }
                self.tops.push((at, None));
                if rule & (BREAK_BEFORE | BREAK_AFTER) != 0 {
                    self.forced.push([ended, (at - Input::m(cn.mt).max(0.0)).max(ended)]);
                } else if rule & (AVOID_BEFORE | AVOID_AFTER) != 0 {
                    self.avoid_at.push([ended.min(at), at]);
                }
            }
            // (…nor between the two and its margin, but where clearance took it further down: §4.1's third kind of break)
            let glued = glue.take().filter(|edge| at - edge.max(top + n.bt + n.pt) <= Input::m(cn.mt).max(0.0) + EPS);
            if let Some(edge) = glued {
                self.solid(edge, at);
            }
            self.block(of, c, at, glued, inputs, children, boxes);
            before = Some((at + boxes[c].h, last_break(c, inputs, children)));
        }
        // (…and the last margin, where the box holds it)
        if let Some((ended, _)) = before.filter(|_| i != of) {
            let end = top + boxes[i].h - n.pb - n.bb;
            let last = children[i].iter().rev().map(|&c| inputs[c].get()).find(in_flow).map_or(0.0, |cn| Input::m(cn.mb));
            if last > 0.0 && end > ended {
                self.margins.push([ended, end.min(ended + last)]);
            }
        }
        glue.filter(|_| !flows || first_flow == f64::INFINITY)
    }
    // Float `c`, its border edge `top` down the strip, its margins its own.
    fn float(&mut self, of: usize, c: usize, top: f64, inputs: &[Cell<Input>], children: &[Vec<usize>], boxes: &[Box]) {
        let n = inputs[c].get();
        let (from, bottom) = (top - Input::m(n.mt).max(0.0), top + boxes[c].h);
        let to = bottom + Input::m(n.mb);
        if rigid(&n) {
            return self.solid(from, to.max(bottom));
        }
        self.block(of, c, top, Some(from), inputs, children, boxes);
        self.end = self.end.max(to);
    }
    // The stretch of it from `from` to `to`, between two spanners.
    fn between(&self, from: f64, to: f64) -> Section<'_> {
        let inside = |list: &[[f64; 2]]| -> Vec<[f64; 2]> { list.iter().copied().filter(|s| s[0] >= from - EPS && s[0] < to - EPS && s[1] > from).map(|s| [s[0], s[1].min(to)]).collect() };
        let margins = inside(&self.margins);
        Section {
            from,
            to,
            // (…the margin before a spanner is no content)
            end: margins.iter().find(|m| m[1] >= to - EPS).map_or(self.end.min(to), |m| m[0]).max(from),
            solids: inside(&self.solids),
            tops: self.tops.iter().filter(|t| t.0 > from + EPS && t.0 < to - EPS).map(|&(at, paragraph)| (at, paragraph, self.avoids(at))).collect(),
            gaps: Spans::of(margins),
            avoid_ends: {
                let mut ends: Vec<f64> = self.avoid_in.iter().map(|a| a[1]).chain(self.past.iter().map(|p| p[2])).filter(|&end| end > from && end < to).collect();
                ends.sort_by(f64::total_cmp);
                ends
            },
            forced: self.forced.iter().copied().filter(|f| f[1] > from + EPS && f[1] < to - EPS).collect(),
            strip: self,
        }
    }
    // Whether a box asks for no break at `at`.
    fn avoids(&self, at: f64) -> bool {
        self.avoided[0].reach(at, -2.0 * EPS) > at + EPS || self.avoided[1].reach(at, EPS) >= at - EPS
    }
}
// What a box says of a break before it, or its first child does, or that one's (CSS Fragmentation 3 §3.1: "propagated").
fn first_break(c: usize, inputs: &[Cell<Input>], children: &[Vec<usize>]) -> u8 {
    let mut rule = 0;
    let mut at = Some(c);
    while let Some(c) = at {
        let n = inputs[c].get();
        rule |= n.breaks & (BREAK_BEFORE | AVOID_BEFORE);
        at = if n.display == DISPLAY_BLOCK && !rigid(&n) { children[c].iter().copied().find(|&k| in_flow(&inputs[k].get())) } else { None };
    }
    rule
}
fn last_break(c: usize, inputs: &[Cell<Input>], children: &[Vec<usize>]) -> u8 {
    let mut rule = 0;
    let mut at = Some(c);
    while let Some(c) = at {
        let n = inputs[c].get();
        rule |= n.breaks & (BREAK_AFTER | AVOID_AFTER);
        at = if n.display == DISPLAY_BLOCK && !rigid(&n) { children[c].iter().rev().copied().find(|&k| in_flow(&inputs[k].get())) } else { None };
    }
    rule
}
fn in_flow(n: &Input) -> bool {
    n.out_of_flow == 0 && n.float_kind == 0
}

// ── where it is cut ──────────────────────────────────────────────────────────────────────────────────────────────────

struct Section<'a> {
    from: f64,
    to: f64,
    end: f64,
    solids: Vec<[f64; 2]>,
    // (…and whether a break at each is one to avoid)
    tops: Vec<(f64, Option<usize>, bool)>,
    gaps: Spans,
    // Where the boxes that ask for no break in them end.
    avoid_ends: Vec<f64>,
    forced: Vec<[f64; 2]>,
    strip: &'a Strip,
}
// A stretch cut into columns of one height: them, the worst break among them (`Section::appeal`) and how much longer they
// have to be for one of the breaks to move.
struct Cut {
    columns: Vec<[f64; 2]>,
    worst: u8,
    lacks: f64,
}
impl Section<'_> {
    // The strip cut every `height`: the column that starts at `from` ends where the first thing it has no room for starts, or
    // at a better break before that.
    fn cut(&self, height: f64) -> Cut {
        let mut cut = Cut { columns: Vec::new(), worst: 0, lacks: f64::INFINITY };
        let mut from = self.from;
        let (mut solid, mut forced) = (0, 0);
        loop {
            // (…a pixel of it at the least: columns of no height have their content one pixel to each, in Chrome and Firefox)
            let limit = from + height.max(1.0);
            while self.solids.get(solid).is_some_and(|s| s[0] < from - EPS) {
                solid += 1;
            }
            // Where the first solid that does not fit starts; one that starts the column is in it all the same, and pushes
            // the end of it down.
            let (mut reach, mut crossing) = (limit, f64::INFINITY);
            for s in &self.solids[solid..] {
                if s[0] <= from + EPS {
                    reach = reach.max(s[1]);
                } else if s[0] >= reach - EPS {
                    break;
                } else if s[1] > reach + EPS {
                    crossing = s[0];
                    break;
                }
            }
            cut.columns.push([from, reach - from]);
            if cut.columns.len() == MOST_COLUMNS {
                return cut;
            }
            while self.forced.get(forced).is_some_and(|f| f[1] <= from + EPS) {
                forced += 1;
            }
            if let Some(forced) = self.forced.get(forced).filter(|f| f[0] <= reach.min(crossing) + EPS) {
                from = forced[1];
                continue;
            }
            if crossing == f64::INFINITY && self.end <= reach + EPS {
                return cut;
            }
            let last = crossing.min(reach);
            let last = Some(self.gaps.reach(last, EPS)).filter(|&end| last < end - EPS).unwrap_or(last);
            // (…columns of no height, with nothing in them to push their end down)
            if last <= from + EPS {
                return cut;
            }
            let (appeal, at) = self.best_break(from, last, limit);
            cut.worst = cut.worst.max(appeal);
            // (…something more of one piece in it, the rest of a box to be kept in one, or another place to break it where this
            // one is bad)
            let mut next = self.end;
            for s in &self.solids[solid..] {
                if s[0] >= next {
                    break;
                }
                if s[1] > limit + EPS {
                    next = next.min(s[1]);
                }
            }
            let next = self.avoid_ends.get(self.avoid_ends.partition_point(|&end| end <= limit + EPS)).map_or(next, |&end| next.min(end));
            let next = self.tops.get(self.tops.partition_point(|t| t.0 <= limit + EPS)).filter(|_| appeal > 0).map_or(next, |t| next.min(t.0));
            if next > limit + EPS {
                cut.lacks = cut.lacks.min(next - limit);
            }
            from = at;
        }
    }
    // The best place to break a column that starts at `from` and has room to `last`, and how bad it is: 0 for a good one, 1
    // where it leaves too few lines of a paragraph on one side, 2 where a box asks for none there (CSS Fragmentation 3 §4.3,
    // whose rules are dropped in that order) — the last of the least bad ones.
    fn best_break(&self, from: f64, last: f64, limit: f64) -> (u8, f64) {
        // (…what is to be kept together and goes on beside what follows, past the end of the column)
        let past: Vec<&[f64; 3]> = self.strip.past.iter().filter(|p| p[0] >= from - EPS && p[0] < last - EPS && p[2] > limit + EPS).collect();
        let past = |at: f64| past.iter().any(|p| p[0] < at - EPS && p[1] <= at + EPS && at < p[2] - EPS);
        // (…too few after it only where an earlier break would leave enough before that one: Chrome's three-line paragraph is
        // broken after its second line, if it has to be)
        let few = |lines: &[Line], at: f64| {
            let above = |y: f64| lines.partition_point(|l| l[0] < y - EPS);
            let (first, cut) = (above(from), above(at));
            cut > first && cut < lines.len() && (cut - first < ORPHANS || cut > (first + ORPHANS).max(lines.len().saturating_sub(WIDOWS)))
        };
        let paragraphs = &self.strip.paragraphs;
        let long = &self.strip.long;
        let mut cut = long[..long.partition_point(|p| p.0 < last - EPS)].iter().rev().take_while(|p| p.1 >= last - EPS);
        let mut best = (if self.strip.avoids(last) || past(last) { 2 } else { u8::from(cut.any(|p| few(&paragraphs[p.2], last))) }, last);
        for &(at, paragraph, avoid) in self.tops[..self.tops.partition_point(|t| t.0 < last - EPS)].iter().rev().take_while(|t| t.0 > from + EPS) {
            if best.0 == 0 {
                break;
            }
            let appeal = if avoid || past(at) { 2 } else { u8::from(paragraph.is_some_and(|p| few(&paragraphs[p], at))) };
            if appeal < best.0 {
                best = (appeal, at);
            }
        }
        best
    }
    // How long each run of it between two forced breaks is, the last to `flow`, in one column.
    fn runs(&self, flow: f64) -> impl Iterator<Item = (f64, usize)> + '_ {
        let starts = std::iter::once(self.from).chain(self.forced.iter().map(|f| f[1]));
        starts.zip(self.forced.iter().map(|f| f[0]).chain(std::iter::once(flow))).map(|(from, to)| (to - from, 1))
    }
    // …into `count` columns as short as they can be, and no longer than `most` (CSS Multi-column 1 §7.1): from what the
    // content comes to shared out among them — by the runs its forced breaks make of it, `flow` its height with its last margin
    // — lengthened by the least that lets something more into one of them, while they are too many or broken badly.
    fn balanced(&self, count: usize, flow: f64, most: f64) -> (f64, Cut) {
        let mut runs: Vec<(f64, usize)> = self.runs(flow).collect();
        let share = |&(length, columns): &(f64, usize)| length / columns as f64;
        for _ in runs.len()..count {
            if let Some(longest) = runs.iter_mut().max_by(|a, b| share(a).total_cmp(&share(b))) {
                longest.1 += 1;
            }
        }
        let whole = |list: &[[f64; 2]]| list.iter().map(|s| s[1] - s[0]).fold(0.0, f64::max);
        let avoided: Vec<[f64; 2]> = self.strip.avoid_in.iter().copied().filter(|a| a[0] >= self.from - EPS && a[1] <= self.to + EPS).collect();
        let past = self.strip.past.iter().filter(|p| p[0] >= self.from - EPS && p[2] <= self.to + EPS).map(|p| p[2] - p[0]).fold(0.0, f64::max);
        let longest = (flow - self.from).max(whole(&self.solids));
        let mut height = runs.iter().map(share).fold(whole(&self.solids).max(whole(&avoided)).max(past), f64::max).min(most);
        let mut steps = 0;
        loop {
            let cut = self.cut(height);
            let settled = cut.columns.len() <= count.max(runs.len()) && cut.worst == 0;
            if settled || height >= most.min(longest) || !cut.lacks.is_finite() {
                return (height, cut);
            }
            steps += 1;
            height = (height + if steps > FINE_STEPS { cut.lacks.max(longest / FINE_STEPS as f64) } else { cut.lacks }).min(most);
        }
    }
}

// Cuts container `i`'s strip, just laid out — `flow` down it, its last margin with it — into `plan`'s columns, in a content
// box that may be `most` tall (infinitely so where nothing bounds it): what the content comes to in them.
#[cold]
#[inline(never)]
pub(super) fn break_columns(i: usize, n: &Input, plan: ColumnPlan, flow: f64, most: f64, inputs: &[Cell<Input>], children: &[Vec<usize>], boxes: &mut [Box]) -> f64 {
    let strip = Strip::of(i, inputs, children, boxes);
    let top = n.bt + n.pt;
    let flow = flow.max(top);
    let mut rows: Vec<Row> = Vec::new();
    let (mut from, mut at) = (top, top);
    for k in 0..=strip.spanners.len() {
        let spanner = strip.spanners.get(k).copied();
        let to = spanner.map_or(flow.max(strip.end), |s| s[0].max(from));
        let last = spanner.is_none();
        if to > from + EPS || (last && k == 0) || (last && strip.tops.iter().any(|t| (t.0 - from).abs() <= EPS)) {
            let section = strip.between(from, if last { f64::INFINITY } else { to });
            let room = (top + most - at).max(0.0);
            // (…"auto" fills the columns one after the other, in a height it has: the content before a spanner is balanced
            // whatever it says, and of no height there is nothing to fill — Chrome's and Firefox's one long column)
            let fills = last && n.breaks & FILL_AUTO != 0;
            let filled = fills && room.is_finite();
            let (height, cut) = if fills {
                // (…a height nothing but a bound gives them no more than the content is long)
                let longest = section.runs(to).map(|(length, _)| length).fold(0.0, f64::max);
                let height = if is_auto(n.height) { room.min(longest) } else { room };
                (height, section.cut(height))
            } else {
                section.balanced(plan.count, to, room)
            };
            rows.push(Row { at, height, columns: cut.columns, spanner: false, filled, first: 0 });
            at += height;
        }
        if let Some([start, end]) = spanner {
            rows.push(Row { at, height: end - start, columns: vec![[start, end - start]], spanner: true, filled: false, first: 0 });
            at += end - start;
            from = end;
        }
    }
    let used = UsedColumns { plan, rtl: n.from_right(), left: n.bl + n.pl, rows, lines: strip.lines, spanners: strip.across };
    let b = &mut boxes[i];
    let highest = used.baseline(used.rows.first(), &strip.paragraphs, false);
    let lowest = used.baseline(used.rows.last(), &strip.paragraphs, true);
    b.first_baseline = b.first_baseline.map(|y| highest.map_or(used.down(y), |highest| highest.min(used.down(y))));
    for y in [&mut b.last_baseline, &mut b.inline_block_baseline] {
        *y = y.map(|y| lowest.map_or(used.down(y), |lowest| lowest.max(used.down(y))));
    }
    store_columns(i, Some(used));
    exact(at - top)
}
// The columns of container `i` moved down it with its contents (`align_contents`).
pub(super) fn shift_columns(i: usize, shift: f64) {
    with_store(|s| s.used.get_mut(&i).map(|used| used.rows.iter_mut().for_each(|row| row.at += shift)));
}

// ── into the columns ─────────────────────────────────────────────────────────────────────────────────────────────────

impl UsedColumns {
    // The row and the column of it that shows `y` of the strip.
    fn locate(&self, y: f64) -> (usize, usize) {
        let row = self.rows.partition_point(|r| r.columns[0][0] <= y + EPS).max(1) - 1;
        (row, self.rows[row].columns.partition_point(|c| c[0] <= y + EPS).max(1) - 1)
    }
    // …and how far it moves there, across and down (a spanner across from its own place: `Placing::block`).
    fn shift(&self, y: f64) -> [f64; 2] {
        let (row, column) = self.locate(y);
        let r = &self.rows[row];
        [self.across(r, column), r.at - r.columns[column][0]].map(exact)
    }
    fn across(&self, row: &Row, column: usize) -> f64 {
        if row.spanner { 0.0 } else { self.plan.column_x(row.first + column, self.rtl) }
    }
    fn down(&self, y: f64) -> f64 {
        y + self.shift(y)[1]
    }
    // The pieces of a box `[x, y, w, h]` on the strip, one in each column it reaches: to the end of all of them but the last,
    // whatever the break leaves empty there (CSS Fragmentation 3 §5.1), and from the top of all but the first.
    fn pieces(&self, [x, y, w, h]: [f64; 4]) -> Vec<[f64; 4]> {
        let bottom = y + h;
        // (…the next column of the content, past a spanner between two rows)
        let next = |(row, column): (usize, usize)| if column + 1 < self.rows[row].columns.len() { Some((row, column + 1)) } else { (row + 1..self.rows.len()).find(|&k| !self.rows[k].spanner).map(|k| (k, 0)) };
        let start = |(row, column): (usize, usize)| self.rows[row].columns[column][0];
        let (mut at, mut top) = (self.locate(y), y);
        // (…a box a spanner comes first in starts below it, where there is any more of it)
        if self.rows[at.0].spanner {
            match next(at).filter(|&next| bottom > start(next) + EPS) {
                Some(next) => (at, top) = (next, start(next)),
                None => return vec![[x, self.down(y), w, 0.0]],
            }
        }
        let mut pieces = Vec::new();
        loop {
            let r = &self.rows[at.0];
            let [from, extent] = r.columns[at.1];
            let next = next(at).map(|next| (next, start(next)));
            let end = match next {
                Some((_, start)) if bottom > start + EPS => extent.max(top - from),
                // (…one that ends in the margin a break took with it with the column)
                Some((_, start)) if bottom > start - EPS => extent.min(bottom - from).max(top - from),
                _ => bottom - from,
            };
            pieces.push([x + self.across(r, at.1), r.at + top - from, w, end - (top - from)]);
            match next {
                Some((next, start)) if bottom > start + EPS => (at, top) = (next, start),
                _ => return pieces,
            }
        }
    }
    // The baseline of the highest first line of the columns of `row`, or of the `last` one of all, in the container: the first
    // row's is the container's first and the last row's its last (CSS Box Alignment 3 §9.1).
    fn baseline(&self, row: Option<&Row>, paragraphs: &[std::rc::Rc<[Line]>], last: bool) -> Option<f64> {
        let row = row.filter(|r| !r.spanner)?;
        let lines = paragraphs.iter().flat_map(|lines| &lines[lines.partition_point(|l| l[0] < row.columns[0][0] - EPS)..]);
        lines.map(|l| {
            let column = row.columns.partition_point(|c| c[0] <= l[0] + EPS).max(1) - 1;
            row.at + l[2] - row.columns[column][0]
        }).reduce(if last { f64::max } else { f64::min })
    }
    // The columns an out-of-flow box at `rect` of the strip is in, where the ones its containing block starts in are filled one
    // after the other: that box from `top` to `bottom` of the strip, it is as far down them from its top — or, `hung`, up from
    // its bottom — as it is from there on the strip, whatever the breaks between left empty, in as many more as it needs.
    fn filled_from(&self, [top, bottom]: [f64; 2], rect: [f64; 4], hung: bool) -> Option<UsedColumns> {
        let (row, _) = self.locate(top);
        let row = &self.rows[row];
        if !row.filled || row.height <= EPS {
            return None;
        }
        // (…how far down the row's columns, one under the other, `y` is: the end of one at its foot)
        let down = |y: f64, end: bool| {
            let k = row.columns.partition_point(|c| if end { c[0] < y - EPS } else { c[0] <= y + EPS }).max(1) - 1;
            (row.first + k) as f64 * row.height + if end { (y - row.columns[k][0]).min(row.height) } else { y - row.columns[k][0] }
        };
        let to = if hung { down(bottom, true) + rect[1] - bottom } else { down(top, false) + rect[1] - top };
        let first = ((to + EPS) / row.height).floor().max((down(top, false) / row.height).floor());
        let start = rect[1] - (to - first * row.height);
        let count = ((rect[1] + rect[3] - start - EPS) / row.height).ceil().clamp(1.0, MOST_COLUMNS as f64);
        let columns = (0..count as usize).map(|k| [start + k as f64 * row.height, row.height]).collect();
        Some(UsedColumns { rows: vec![Row { columns, first: first as usize, ..row.clone() }], lines: Vec::new(), spanners: Vec::new(), ..*self })
    }
    // The column that shows a box of no height at `y`, which one at a break is before,
    fn locate_end(&self, y: f64) -> (usize, usize) {
        let (row, column) = self.locate(y);
        (row, if column > 0 && y <= self.rows[row].columns[column][0] + EPS { column - 1 } else { column })
    }
    // …what room that has left there,
    fn room_at(&self, y: f64) -> f64 {
        let (row, column) = self.locate_end(y);
        let [start, height] = self.rows[row].columns[column];
        start + height - y
    }
    // …and how far it moves there.
    fn end_shift(&self, y: f64) -> [f64; 2] {
        let (row, column) = self.locate_end(y);
        let r = &self.rows[row];
        [self.across(r, column), r.at + (y - r.columns[column][0]).min(r.columns[column][1]) - y].map(exact)
    }
    // How far each column is down all of them one after the other in one, `from` where the first is, the spanners between them
    // no part of that.
    fn feet(&self, from: f64) -> Vec<Vec<f64>> {
        let mut before = from;
        self.rows.iter().map(|r| r.columns.iter().map(|c| {
            let foot = before;
            if !r.spanner {
                before += c[1];
            }
            foot
        }).collect()).collect()
    }
    // The gaps between the columns, where the rules are (CSS Multi-column 1 §4), as tall as the row — the last row's to `bottom`,
    // where the container's content box ends.
    fn gaps(&self, bottom: f64) -> Vec<[f64; 4]> {
        let gap = self.plan.gap;
        let last = self.rows.len().saturating_sub(1);
        let rows = self.rows.iter().enumerate().filter(|(_, r)| !r.spanner).map(|(k, r)| (r, if k == last { r.height.max(bottom - r.at) } else { r.height }));
        rows.flat_map(|(r, height)| (1..r.columns.len()).map(move |k| {
            let x = self.left + self.plan.column_x(k, self.rtl);
            [if self.rtl { x + self.plan.width } else { x - gap }, r.at, gap, height]
        })).collect()
    }
}
// What the columns of a pass leave, by record, on the page.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct LaidColumns {
    // The pieces of each box that is in more than one column,
    pub(crate) pieces: Vec<(usize, Vec<[f64; 4]>)>,
    // the gaps between the columns of each container, where its rules are,
    pub(crate) gaps: Vec<(usize, Vec<[f64; 4]>)>,
    // and each box in the columns as it would be with them one after the other in one: all on the strip but the spanners.
    pub(crate) stitched: Vec<(usize, Stitched)>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Stitched {
    pub(crate) rect: [f64; 4],
    // …how far its lines reach, and the anonymous boxes of its content, `[left, top, right, bottom]`,
    pub(crate) content: Option<[f64; 4]>,
    // and whether what is in it is in columns by itself, or moved with it.
    pub(crate) open: bool,
}

// A length without what its last digits are out by after a trip to the strip and back, or a column's share of the width: ten
// columns of 50px end at 500, as the engines' fixed point has it.
fn exact(length: f64) -> f64 {
    const GRID: f64 = (1u64 << 36) as f64;
    (length * GRID).round() / GRID
}
fn union(rects: &[[f64; 4]]) -> [f64; 4] {
    let edge = |f: fn(f64, f64) -> f64, of: fn(&[f64; 4]) -> f64| rects.iter().map(of).reduce(f).unwrap_or(0.0);
    let (left, top) = (edge(f64::min, |r| r[0]), edge(f64::min, |r| r[1]));
    [left, top, edge(f64::max, |r| r[0] + r[2]) - left, edge(f64::max, |r| r[1] + r[3]) - top]
}

// The frame a container lays its content out in, on the page.
fn frame_of(n: &Input, b: &Box) -> Frame {
    Frame { origin: [b.x, b.y], wm: n.wm, size: if crate::writing_modes::is_vertical(n.wm) { [b.h, b.w] } else { [b.w, b.h] } }
}
// Everything on the strips of the pass moved into its column, once all of it is placed — the containers inside others first,
// each then moved whole with what is in it.
pub(super) fn place_columns(inputs: &[Cell<Input>], children: &[Vec<usize>], boxes: &mut [Box]) -> LaidColumns {
    let used = with_store(|s| std::mem::take(&mut s.used)).unwrap_or_default();
    let mut stitched = Vec::new();
    for (&i, used) in used.iter().rev() {
        let n = inputs[i].get();
        let mut placing = Placing { of: i, frame: frame_of(&n, &boxes[i]), used, feet: used.feet(0.0), until: f64::INFINITY, given: f64::INFINITY, inputs, children, boxes, strips: Default::default(), stitched: &mut stitched };
        placing.lines(i, &n, 0.0, [0.0; 2]);
        let b = placing.boxes[i];
        placing.boxes[i].line_rect = b.line_rect.map(|r| placing.line_rect(r, &b, &b, [0.0; 2]));
        placing.contents(i, 0.0, [0.0; 2], false);
    }
    let gaps = used.iter().map(|(&i, used)| {
        let n = inputs[i].get();
        let frame = frame_of(&n, &boxes[i]);
        (i, used.gaps(frame.size[1] - n.pb - n.bb).into_iter().map(|gap| frame.to_page(gap)).collect())
    }).collect();
    LaidColumns { pieces: with_store(|s| std::mem::take(&mut s.pieces)).unwrap_or_default().into_iter().collect(), gaps, stitched }
}
struct Placing<'a> {
    of: usize,
    frame: Frame,
    used: &'a UsedColumns,
    inputs: &'a [Cell<Input>],
    children: &'a [Vec<usize>],
    boxes: &'a mut [Box],
    // Where on the strip each box in pieces was, from where to where: what an out-of-flow box placed against it goes by.
    strips: rustc_hash::FxHashMap<usize, [f64; 2]>,
    // How far down all the columns, one after the other, each one is (`UsedColumns::feet`), and each box there, by record.
    feet: Vec<Vec<f64>>,
    stitched: &'a mut Vec<(usize, Stitched)>,
    // Where a box around ends that shows nothing past that: what is there stays with its end.
    until: f64,
    // Where a box around of a height it is given ends: what is after it is beside what overflows it.
    given: f64,
}
impl Placing<'_> {
    // A rectangle of the page as the strip has it, the relative offsets it was moved by, `rel` in all, taken off,
    fn on_strip(&self, rect: [f64; 4], rel: [f64; 2]) -> [f64; 4] {
        let [x, y, w, h] = self.frame.from_page(rect);
        [x - rel[0], y - rel[1], w, h]
    }
    // …and one in a column, put back on the page with them.
    fn on_page(&self, [x, y, w, h]: [f64; 4], rel: [f64; 2]) -> [f64; 4] {
        self.frame.to_page([x + rel[0], y + rel[1], w, h].map(exact))
    }
    // `y` of the strip with the columns one after the other in one.
    fn stitch(&self, y: f64) -> f64 {
        let (row, column) = self.used.locate(y);
        self.feet[row][column] + y - self.used.rows[row].columns[column][0]
    }
    // …and of a box that ends a column there, or starts at its end.
    fn stitch_end(&self, y: f64) -> f64 {
        let (row, column) = self.used.locate_end(y);
        self.feet[row][column] + y + self.used.end_shift(y)[1] - self.used.rows[row].at
    }
    // Box `c`, `rect` on the strip, moved whole by `shift`, with what is at `y`.
    fn whole_at(&mut self, c: usize, rect: [f64; 4], rel: [f64; 2], y: f64, shift: [f64; 2]) {
        let rect = self.on_page([rect[0], self.stitch(y) + rect[1] - y, rect[2], rect[3]], rel);
        self.stitched.push((c, Stitched { rect, content: None, open: false }));
        self.whole(c, shift);
    }
    // The boxes in box `i`, whose border edge is `top` down the strip and which `rel` moved — one that `ended` a column.
    fn contents(&mut self, i: usize, top: f64, rel: [f64; 2], ended: bool) {
        let lines = self.inputs[i].get().display == DISPLAY_TEXT_BLOCK;
        for &c in &self.children[i] {
            let n = self.inputs[c].get();
            let b = &self.boxes[c];
            let own = if n.placed_after() { rel } else { [rel[0] + n.rel_x, rel[1] + n.rel_y] };
            let rect = self.on_strip([b.x, b.y, b.w, b.h], own);
            let middle = rect[1] + rect[3] / 2.0;
            // (…where a break is one of no height with nothing of any in it, after something, ends the column before that)
            let after = !lines && rect[1] > top + EPS;
            let after_break = (after || ended) && self.used.locate_end(rect[1]) != self.used.locate(rect[1]);
            let ends = after_break && self.empty(c, rect[1]);
            if n.placed_after() {
                self.out_of_flow(c, &n, rect, rel, after);
            } else if n.out_of_flow == OOF_LEGEND {
                // (…the container's own is in its border, off the strip)
                if i != self.of {
                    self.whole_at(c, rect, own, rect[1], self.used.shift(rect[1]));
                }
            } else if n.spans() {
                let across = self.used.spanners.iter().find(|s| s.0 == c - self.of).map_or(0.0, |s| self.used.left + s.1 - rect[0]);
                self.whole(c, [across, self.used.shift(rect[1])[1]]);
            } else if lines && n.float_kind == 0 {
                // (…an atomic inline, with its line)
                let line = self.line_at(i, top, middle);
                self.whole_at(c, rect, own, line, self.used.shift(line));
            } else if rect[1] >= self.until - EPS {
                let y = self.until - 2.0 * EPS;
                self.whole_at(c, rect, own, y, self.used.shift(y));
            } else if rigid(&n) || n.breaks & AVOID_INSIDE != 0 && self.beside(rect) {
                let shift = if ends { self.used.end_shift(rect[1]) } else { self.used.shift(rect[1]) };
                self.whole_at(c, rect, own, rect[1], shift);
            } else {
                self.block(c, &n, rect, own, ends, after_break && !ends && self.used.room_at(rect[1]) > EPS && self.led(c, rect[1]));
            }
        }
    }
    // Whether a box to be kept together, `rect` on the strip, overflows a box around it, and fits a column: a break past the end
    // of that one, in what it is beside, is none in it.
    fn beside(&self, rect: [f64; 4]) -> bool {
        let at = self.used.locate(rect[1]);
        rect[1] + rect[3] > self.given + EPS && rect[3] <= self.used.rows[at.0].height + EPS && self.used.locate((self.given - 2.0 * EPS).max(rect[1])) == at
    }
    // Whether nothing in the flow of box `c`, `y` down the strip, that is shown has a height, itself included — but for one line, which stays with a
    // box right at the end of a column where more would go on in the next.
    fn empty(&self, c: usize, y: f64) -> bool {
        let b = &self.boxes[c];
        (if crate::writing_modes::is_vertical(self.frame.wm) { b.w } else { b.h }) == 0.0 && (clips(&self.inputs[c].get()) || self.one_line(c, y) && self.children[c].iter().all(|&k| self.inputs[k].get().out_of_flow != 0 || self.empty(k, y)))
    }
    fn one_line(&self, c: usize, y: f64) -> bool {
        let Ok(at) = self.used.lines.binary_search_by_key(&(c - self.of), |l| l.0) else { return true };
        let count = self.used.lines[at].1.len();
        count == 0 || count == 1 && self.used.room_at(y) >= -EPS
    }
    // Whether the first box in the flow of box `c`, at its very top, is one of no height, a break after which, `y` down the strip, is in box `c`: not
    // one to be kept together, nor where the column is full already.
    fn led(&self, c: usize, y: f64) -> bool {
        let n = self.inputs[c].get();
        n.display == DISPLAY_BLOCK && !rigid(&n) && n.breaks & AVOID_INSIDE == 0 && n.pt + n.bt == 0.0 && self.children[c].iter().find(|&&k| in_flow(&self.inputs[k].get())).is_some_and(|&k| self.empty(k, y) || self.led(k, y))
    }
    // Box `c`, `rect` on the strip, in pieces — one that `ends` a column, or one `led` by a box that does.
    fn block(&mut self, c: usize, n: &Input, rect: [f64; 4], rel: [f64; 2], ends: bool, led: bool) {
        let until = self.until;
        if clips(n) {
            self.until = until.min(rect[1] + rect[3]);
        }
        // (…and what overflows a box of no height, with it)
        if ends {
            self.until = until.min(rect[1]);
        }
        self.lines(c, n, rect[1], rel);
        let mut pieces = if ends {
            let [across, down] = self.used.end_shift(rect[1]);
            vec![[rect[0] + across, rect[1] + down, rect[2], rect[3]]]
        } else if led {
            // (…from the end of that column, whose room is some of the height it is given: Chrome and Firefox)
            let content = self.children[c].iter().filter(|&&k| in_flow(&self.inputs[k].get())).map(|&k| {
                let b = &self.boxes[k];
                self.on_strip([b.x, b.y, b.w, b.h], rel)
            }).fold(0.0, |end: f64, [_, y, _, h]| end.max(y + h - rect[1]));
            let spare = if !is_auto(n.height) { rect[3] } else { (rect[3] - content - n.pb - n.bb).max(0.0) };
            let taken = self.used.room_at(rect[1]).min(spare);
            if taken >= rect[3] - EPS {
                let [across, down] = self.used.end_shift(rect[1]);
                vec![[rect[0] + across, rect[1] + down, rect[2], rect[3]]]
            } else {
                self.pieces([rect[0], rect[1] - 2.0 * EPS, rect[2], rect[3] - taken + 2.0 * EPS])
            }
        } else {
            self.pieces(rect)
        };
        // (…one broken right before its end padding and border has no more to go to the end of that column with: Chrome)
        let end = n.pb + n.bb;
        if let [.., before, last] = &mut pieces[..] {
            let inner = rect[1] + rect[3] - end;
            if end > 0.0 && (last[3] - end).abs() <= EPS && self.used.locate_end(inner) != self.used.locate(inner) {
                before[3] -= self.used.room_at(inner).max(0.0);
            }
        }
        self.strips.insert(c, [rect[1], rect[1] + rect[3]]);
        let given = self.given;
        if !is_auto(n.height) {
            self.given = given.min(rect[1] + rect[3]);
        }
        let was = self.boxes[c];
        let mut b = was;
        // (…a whole one by no more than its shift: a figure taken to the strip and back is out in its last digits)
        let [dx, dy] = self.used.shift(rect[1]);
        let near = |[x, y, w, h]: [f64; 4]| [x - rect[0] - dx, y - rect[1] - dy, w - rect[2], h - rect[3]].iter().all(|d| d.abs() <= EPS);
        if pieces.len() == 1 && near(pieces[0]) {
            let [dx, dy] = crate::writing_modes::physical_vec(self.frame.wm, [dx, dy]);
            (b.x, b.y) = (exact(b.x + dx), exact(b.y + dy));
        } else {
            [b.x, b.y, b.w, b.h] = self.on_page(union(&pieces), rel);
        }
        b.line_rect = was.line_rect.map(|r| self.line_rect(r, &was, &b, rel));
        let top = if ends || led { self.stitch_end(rect[1]) } else { self.stitch(rect[1]) };
        // (…its lines from the top of the first to the foot of the last)
        let content = was.line_rect.map(|[l, t, r, b]| {
            let [x, y, w, h] = self.on_strip([was.x + l, was.y + t, r - l, b - t], rel);
            let (first, last) = (self.line_at(c, rect[1], y), self.line_at(c, rect[1], y + h - 2.0 * EPS));
            let from = self.stitch(first) + y - first;
            let [x, y, w, h] = self.on_page([x, from, w, self.stitch(last) + y + h - last - from], rel);
            [x, y, x + w, y + h]
        });
        let own = self.on_page([rect[0], top, rect[2], pieces.iter().map(|p| p[3]).sum()], rel);
        self.stitched.push((c, Stitched { rect: own, content, open: true }));
        self.boxes[c] = b;
        if pieces.len() > 1 {
            let pieces = pieces.into_iter().map(|p| self.on_page(p, rel)).collect();
            with_store(|s| s.pieces.insert(c, pieces));
        }
        on_deep_stack(|| self.contents(c, rect[1], rel, ends || led));
        (self.until, self.given) = (until, given);
    }
    // Where the line around `y` of block `i`, `top` down the strip, starts: `y` itself where it has none.
    fn line_at(&self, i: usize, top: f64, y: f64) -> f64 {
        let Ok(at) = self.used.lines.binary_search_by_key(&(i - self.of), |l| l.0) else { return y };
        let lines = &self.used.lines[at].1;
        let at = lines[..lines.partition_point(|l| top + l[0] <= y + EPS)].last().or(lines.first()).map_or(y, |l| top + l[0]);
        at.min(self.until - 2.0 * EPS)
    }
    // The pieces of `rect` on the strip, what is past where the content is to stay in the last.
    fn pieces(&self, rect: [f64; 4]) -> Vec<[f64; 4]> {
        let [x, y, w, h] = rect;
        if y + h <= self.until + EPS {
            return self.used.pieces(rect);
        }
        let shown = (self.until - y).max(0.0);
        let mut pieces = if shown > EPS { self.used.pieces([x, y, w, shown]) } else {
            let [dx, dy] = self.used.shift(self.until - 2.0 * EPS);
            vec![[x + dx, y + dy, w, shown]]
        };
        if let Some(last) = pieces.last_mut() {
            last[3] += h - shown;
        }
        pieces
    }
    // What `rect`, `[left, top, right, bottom]` from the box `was` of a block, covers once its lines are in their columns, from
    // the box it `is` then.
    fn line_rect(&self, [l, t, r, b]: [f64; 4], was: &Box, is: &Box, rel: [f64; 2]) -> [f64; 4] {
        let pieces = self.pieces(self.on_strip([was.x + l, was.y + t, r - l, b - t], rel));
        let [x, y, w, h] = self.on_page(union(&pieces), rel);
        [x - is.x, y - is.y, x - is.x + w, y - is.y + h]
    }
    // The inline boxes' fragments and the text on the lines of block `i`, each with its line — or, of a block an inline box is
    // broken around, the fragment around those blocks in pieces as they are.
    fn lines(&self, i: usize, n: &Input, top: f64, rel: [f64; 2]) {
        FRAG_PASS.with(|m| {
            let mut pass = m.borrow_mut();
            let Some(p) = pass.as_mut() else { return };
            if let Some(rows) = p.rows.get_mut(i).filter(|rows| !rows.is_empty()) {
                let table = &p.table;
                *rows = rows.iter().flat_map(|&[at, x, y, w, h]| {
                    let own = table.get(at as usize).map_or(0.0, |b| b.rel_y);
                    let rel = [rel[0], rel[1] + own];
                    let rect = self.on_strip([x, y, w, h], rel);
                    if n.display == DISPLAY_TEXT_BLOCK {
                        let [dx, dy] = crate::writing_modes::physical_vec(self.frame.wm, self.used.shift(self.line_at(i, top, rect[1] + rect[3] / 2.0)));
                        return vec![[at, x + dx, y + dy, w, h]];
                    }
                    self.used.pieces(rect).into_iter().map(|r| {
                        let [x, y, w, h] = self.on_page(r, rel);
                        [at, x, y, w, h]
                    }).collect()
                }).collect();
            }
            for r in p.texts.as_mut().and_then(|t| t.get_mut(i)).into_iter().flatten() {
                // (…its baseline, on the page or — a vertical block's — in the block's frame)
                let baseline = if self.frame.turns() { top + r[5] } else { r[5] - self.frame.origin[1] - rel[1] };
                let [dx, dy] = self.used.shift(self.line_at(i, top, baseline));
                r[3] += dx;
                r[4] += dy;
                r[5] += dy;
            }
        });
    }
    // Out-of-flow box `c`, `rect` on the strip: in the columns with its containing block where that is on it, and otherwise
    // moved with its static position alone.
    fn out_of_flow(&mut self, c: usize, n: &Input, rect: [f64; 4], rel: [f64; 2], after: bool) {
        // (…at its static position at the end of what it comes `after`, where a break is there)
        let hangs = after && n.static_corner == 0 && is_auto(n.inset_top) && is_auto(n.inset_bottom);
        let place = if hangs { self.used.end_shift(rect[1]) } else { self.used.shift(rect[1]) };
        if !self.placed_in(self.of + 1, n) {
            return self.hang(c, n, place);
        }
        let at = if n.static_corner == STATIC_CORNER_MARKER { rect[1] + rect[3] / 2.0 } else { rect[1] };
        let around = self.strips.get(&(n.cb_index.max(0) as usize)).copied();
        if let Some(filled) = around.and_then(|around| self.used.filled_from(around, rect, is_auto(n.inset_top) && !is_auto(n.inset_bottom))) {
            let (inputs, children) = (self.inputs, self.children);
            let row = self.used.locate(around.map_or(rect[1], |around| around[0])).0;
            let feet = filled.feet(self.feet[row][0] + (filled.rows[0].first - self.used.rows[row].first) as f64 * self.used.rows[row].height);
            let mut placing = Placing { of: self.of, frame: self.frame, used: &filled, feet, until: self.until, given: self.given, inputs, children, boxes: &mut *self.boxes, strips: std::mem::take(&mut self.strips), stitched: &mut *self.stitched };
            if rigid(n) { placing.whole_at(c, rect, rel, rect[1], filled.shift(rect[1])) } else { placing.block(c, n, rect, rel, false, false) }
            self.strips = placing.strips;
            return;
        }
        if !rigid(n) && self.used.pieces(rect).len() > 1 {
            return self.block(c, n, rect, rel, false, false);
        }
        // (…and one that reaches out of that box from the column of the edge it does over: balanced columns are as long as it
        // needs in Chrome and Firefox)
        let at = around.map_or(at, |[top, bottom]| at.min(bottom - 2.0 * EPS).max(top));
        self.whole_at(c, rect, rel, at, if hangs { place } else { self.used.shift(at) });
    }
    // Whether out-of-flow box `n` is placed against a box from record `root` on: as an ancestor of it is, one in `root`.
    fn placed_in(&self, root: usize, n: &Input) -> bool {
        match n.cb_index {
            _ if n.out_of_flow == OOF_FOREIGN => true,
            CB_INLINE => FRAG_PASS.with(|m| m.borrow().as_ref().and_then(|p| p.owner.get(n.cb_rect[0] as usize).copied())).is_some_and(|o| o != usize::MAX && o >= root),
            cb => cb >= root as i32,
        }
    }
    // …one placed against a box the columns are not in, whose static position moved by `shift`.
    fn hang(&mut self, c: usize, n: &Input, [across, down]: [f64; 2]) {
        let static_in = |a: f64, b: f64| n.static_corner == 0 && is_auto(a) && is_auto(b);
        self.whole(c, [if static_in(n.inset_left, n.inset_right) { across } else { 0.0 }, if static_in(n.inset_top, n.inset_bottom) { down } else { 0.0 }]);
    }
    // Box `c` moved by `shift` in the container's frame, and everything in it.
    fn whole(&mut self, c: usize, shift: [f64; 2]) {
        self.carry(c, c, shift, crate::writing_modes::physical_vec(self.frame.wm, shift));
    }
    fn carry(&mut self, root: usize, c: usize, shift: [f64; 2], [dx, dy]: [f64; 2]) {
        self.boxes[c].x += dx;
        self.boxes[c].y += dy;
        with_store(|s| s.pieces.get_mut(&c).map(|p| p.iter_mut().for_each(|r| {
            r[0] += dx;
            r[1] += dy;
        })));
        carry_lines(c, [dx, dy]);
        for &k in &self.children[c] {
            let n = self.inputs[k].get();
            if !n.placed_after() || self.placed_in(root, &n) {
                on_deep_stack(|| self.carry(root, k, shift, [dx, dy]));
            } else if self.placed_in(self.of + 1, &n) {
                let b = &self.boxes[k];
                self.out_of_flow(k, &n, self.on_strip([b.x, b.y, b.w, b.h], [0.0; 2]), [0.0; 2], false);
            } else {
                self.hang(k, &n, shift);
            }
        }
    }
}
// The fragments and text pieces of record `i`, on the page, moved there by `[dx, dy]`: a vertical line's text by its frame.
fn carry_lines(i: usize, [dx, dy]: [f64; 2]) {
    FRAG_PASS.with(|m| {
        let mut pass = m.borrow_mut();
        let Some(p) = pass.as_mut() else { return };
        for r in p.rows.get_mut(i).into_iter().flatten() {
            r[1] += dx;
            r[2] += dy;
        }
        for r in p.texts.as_mut().and_then(|t| t.get_mut(i)).into_iter().flatten() {
            if r[TEXT_ROW_WM] == 0.0 {
                r[3] += dx;
                r[4] += dy;
                r[5] += dy;
            } else {
                r[TEXT_ROW_WM + 1] += dx;
                r[TEXT_ROW_WM + 2] += dy;
            }
        }
    });
}

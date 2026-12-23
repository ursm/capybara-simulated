// MULTI-COLUMN layout (CSS Multi-column 1, CSS Fragmentation 3). A multicol container's content is laid out once, in one
// STRIP as wide as a column — the ordinary block flow, its floats and margins where that puts them — and the strip then cut
// into columns (`break_columns`): where a line or a box that is not to be split would cross the end of one, the next starts
// at its top. `place` puts everything where the strip has it, and `place_columns` moves it into its column last of all: a box
// a cut goes through has a PIECE in each column it reaches, and its own box is what holds them all.
//
// What goes on side by side on the strip — the items of a flex line or a grid row, the cells of a table row, a float and
// what is beside it, the content of a box of a given height and what follows the box — is a FORK of it into flows, each
// cut by itself into the same columns (§4.4 "parallel fragmentation flows").
//
// A `column-span: all` box is on the strip too, laid out at the container's width: the content before it and the content
// after are cut into rows of columns of their own (§6).

use super::*;
use crate::deep_stack::on_deep_stack;
use std::rc::Rc;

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

// Two lengths this near are one: a strip's positions are summed box by box.
const EPS: f64 = 1e-6;
// How many times a row's columns are made longer by what the next box lacks before they are by a share of the strip instead.
const FINE_STEPS: usize = 64;
// The most columns a row has, however little of the strip each one shows: the last holds the rest.
const MOST_COLUMNS: usize = 10_000;
// The most stretches a strip's flows are cut into, and the most pieces the boxes of a page are in: hundreds of tall boxes side
// by side in short columns, or one in the other, would come to that many each. (Chrome and Firefox have no bound, but for the
// tallest length there is, and stop answering.)
const MOST_PIECES: usize = 1 << 20;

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
    // The flows beside the strip's own that were cut by themselves, and what is in each: the boxes that start one, and the
    // ones whose content is one, by record counted from the container's (`outside`, `inside`), in order.
    lanes: Vec<CutLane>,
    keys: Vec<(usize, usize, Option<f64>)>,
    // The lines of the blocks on the strip, and where across the content box each spanner is, by record.
    lines: Vec<(usize, Rc<[Line]>)>,
    spanners: Vec<(usize, f64)>,
    // The boxes above the end of what their flow waited for, though they are after it, and where that is (`Strip::raised`).
    raised: Vec<(usize, f64)>,
}
// A place in a row of columns: which of them, and how far down it.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
struct Place {
    column: usize,
    y: f64,
}
impl Place {
    fn down(self, by: f64) -> Place {
        Place { y: self.y + by, ..self }
    }
    fn across(self, by: usize) -> Place {
        Place { column: self.column + by, ..self }
    }
    fn past(self, other: Place) -> bool {
        self.column > other.column || self.y > other.y + EPS
    }
}
// A stretch of a flow in one column: where on the strip it starts, where that is put, and how far down the column goes: to its
// height, or more where something of one piece is longer. The next one starts at a break — or, `joined`, where a flow beside
// it that it waited for ended. What comes before it goes on to where it `ended`, further down than what a negative margin takes
// up beside that starts.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stretch {
    from: f64,
    at: Place,
    extent: f64,
    joined: bool,
    ended: f64,
}
impl Stretch {
    // Where `y` of the strip is, in its column. (…by how far on it is: added to a place first, one of no end would be at none)
    fn place(&self, y: f64) -> Place {
        self.at.down(y - self.from)
    }
}
// One row of columns, or one spanner, down the container.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    // Which of the container's it is, where it starts, how tall it is, and how many columns there are in it.
    index: usize,
    at: f64,
    height: f64,
    count: usize,
    stretches: Vec<Stretch>,
    // …where what is in it ends, the last margin before a spanner no part of that — nothing is in a spanner's,
    foot: Place,
    spanner: bool,
    // Whether its columns are filled one after the other to a height they are given, and not balanced; and which of the
    // container's the first of them is.
    filled: bool,
    first: usize,
}
// A flow cut by itself: the row it is in, of its own stretches, how far the ones side by side with it go, for a box that is
// as tall as the longest, and the last column anything in it is in.
#[derive(Clone, Debug, PartialEq)]
struct CutLane {
    rows: [Row; 1],
    end: Option<Place>,
    last: usize,
}
fn outside(record: usize) -> usize {
    2 * record
}
fn inside(record: usize) -> usize {
    2 * record + 1
}
#[derive(Default)]
struct Store {
    used: std::collections::BTreeMap<usize, UsedColumns>,
    // (…a line list for every block on a strip that is being laid out)
    lines: std::collections::BTreeMap<usize, Rc<[Line]>>,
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
        1 + self.rows.len() + self.lanes.len() + self.lines.iter().map(|(_, l)| l.len()).sum::<usize>()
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
pub(super) struct StripLines(Vec<(usize, Rc<[Line]>)>);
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
fn lines_of(i: usize) -> Rc<[Line]> {
    with_store(|s| s.lines.get(&i).cloned()).flatten().unwrap_or_else(|| Rc::new([]))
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

// One FLOW of a strip: what comes one thing after another in it, and so breaks at one place — what it has to say of where that
// may be, from the container's border edge down.
#[derive(Default)]
struct Flow {
    // The stretches no cut goes through: lines and boxes of one piece.
    solids: Vec<[f64; 2]>,
    // Where one may go: the tops of the boxes and lines that something comes before, a line's with its paragraph.
    tops: Vec<(f64, Option<usize>)>,
    // The margins between boxes, which a cut in one takes with it (CSS Fragmentation 3 §5.2).
    margins: Vec<[f64; 2]>,
    // The stretches a cut is to avoid if it can: inside a box, `[top, bottom]`, or between two, both ends included,
    avoid_in: Vec<[f64; 2]>,
    avoid_at: Vec<[f64; 2]>,
    // and both once they are all known, in order.
    avoided: [Spans; 2],
    // The forced breaks: where what comes before ends, and where the next column starts — above the margin of what follows.
    forced: Vec<[f64; 2]>,
    // …the lines of each paragraph, with the fewest a break leaves of them before and after (`Input::lines_kept`),
    paragraphs: Vec<(Rc<[Line]>, [usize; 2])>,
    // …the ones of more than one, by where the first starts: that, how far down the last lines so far start, and which it is.
    long: Vec<(f64, f64, usize)>,
    // Where it parts, and where what follows waits for the floats above it — a box that clears them, the end of the one that
    // contains them — with where the last box before that ends.
    forks: Vec<Fork>,
    stops: Vec<[f64; 2]>,
    // Where it starts, and the last box in it ends.
    start: f64,
    end: f64,
    // How far down it has waited for what is beside it, which what comes after is after though a negative margin takes it up
    // beside that (`Strip::raised`) — but where nothing of it broke, that is no further down: the boxes of one piece and the tops
    // above it, each with how far that is.
    waited: f64,
    raised: Vec<([f64; 2], f64)>,
    raised_tops: Vec<[f64; 2]>,
}
// Where flows go on side by side, each broken by itself (CSS Fragmentation 3 §4.4 "parallel fragmentation flows"): the
// items of a flex line or a grid row, the cells of a table row; a float, and the content of a box of a height that is not its
// content's, beside what follows it.
struct Fork {
    // Where they part, and where the column starts that one of them has no room to start before the end of: with what is of one
    // piece with it above.
    top: f64,
    push: f64,
    // Where what follows waits for all of them to end, and how far down that is at the least; none where it goes on beside.
    then: Option<f64>,
    least: f64,
    // Where a float ends, its margin with it,
    float: Option<f64>,
    // the end of a box that shows nothing past it,
    clip: Option<f64>,
    // how far down anything in it reaches, and whether a break is forced there.
    reach: f64,
    forces: bool,
    // How far down the flow had waited before it (`Flow::waited`).
    waited: f64,
    // Whether one that starts further down than they part goes to the next column by itself: an item in the middle or at the
    // end of a flex line, but not one in its grid area, which takes all of the row there (Chrome and Firefox).
    loose: bool,
    lanes: Vec<Lane>,
}
struct Lane {
    id: usize,
    // Where the first box in it starts, and the last ends, its margin with it: none that ends what follows.
    from: f64,
    bottom: Option<f64>,
    flow: Flow,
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
impl Flow {
    fn solid(&mut self, top: f64, bottom: f64) {
        self.end = self.end.max(bottom);
        let top = top.max(self.start);
        if bottom > top {
            self.solids.push([top, bottom]);
            if top < self.waited - EPS {
                self.raised.push(([top, bottom], self.waited));
            }
        }
    }
    // How much it has to say so far of each kind,
    fn counts(&self) -> [usize; 8] {
        [self.solids.len(), self.margins.len(), self.tops.len(), self.avoid_in.len(), self.avoid_at.len(), self.forced.len(), self.paragraphs.len(), self.forks.len()]
    }
    // …and nothing it said since `known` of what is past `bottom`, where a box that shows nothing past its end does, the flow
    // no longer than to `end`.
    fn end_at(&mut self, bottom: f64, end: f64, [solids, margins, tops, avoid_in, avoid_at, forced, paragraphs, forks]: [usize; 8]) {
        self.end = self.end.min(end);
        for (list, known) in [(&mut self.solids, solids), (&mut self.margins, margins), (&mut self.avoid_in, avoid_in), (&mut self.avoid_at, avoid_at), (&mut self.forced, forced)] {
            let shown: Vec<[f64; 2]> = list.drain(known..).filter(|s| s[0] < bottom).map(|s| [s[0], s[1].min(bottom)]).collect();
            list.extend(shown);
        }
        // (…of one piece, whatever is above the end)
        self.raised.iter_mut().filter(|r| r.0[0] < bottom).for_each(|r| r.0[1] = r.0[1].min(bottom));
        let shown: Vec<_> = self.tops.drain(tops..).filter(|t| t.0 < bottom).collect();
        self.tops.extend(shown);
        for (lines, _) in &mut self.paragraphs[paragraphs..] {
            if lines.last().is_some_and(|l| l[0] >= bottom) {
                *lines = lines.iter().copied().filter(|l| l[0] < bottom).collect();
            }
        }
        for fork in self.forks.drain(forks..).filter(|f| f.top < bottom).collect::<Vec<_>>() {
            let clip = Some(fork.clip.map_or(bottom, |clip| clip.min(bottom)));
            self.forks.push(Fork { clip, ..fork });
        }
    }
    // All of it known, in the order it is asked in.
    fn done(mut self) -> Flow {
        for list in [&mut self.solids, &mut self.margins, &mut self.forced] {
            list.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
        }
        self.tops.sort_by(|a, b| a.0.total_cmp(&b.0));
        self.forks.sort_by(|a, b| a.top.max(a.waited).total_cmp(&b.top.max(b.waited)));
        self.stops.sort_by(|a, b| a[1].total_cmp(&b[1]));
        self.long = self.paragraphs.iter().enumerate().filter(|(_, (p, _))| p.len() > 1).map(|(k, (p, _))| (p[0][0], p[p.len() - 1][0], k)).collect();
        self.long.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut reach = f64::NEG_INFINITY;
        self.long.iter_mut().for_each(|p| {
            reach = reach.max(p.1);
            p.1 = reach;
        });
        self.avoided = [Spans::of(self.avoid_in.clone()), Spans::of(std::mem::take(&mut self.avoid_at))];
        self
    }
    // How far down anything in it reaches, what is beside it with it.
    fn reach(&self) -> f64 {
        self.forks.iter().map(|f| f.reach).fold(self.end, f64::max)
    }
    fn forces(&self) -> bool {
        !self.forced.is_empty() || self.forks.iter().any(|f| f.forces)
    }
    // Whether a box asks for no break at `at`.
    fn avoids(&self, at: f64) -> bool {
        self.avoided[0].reach(at, -2.0 * EPS) > at + EPS || self.avoided[1].reach(at, EPS) >= at - EPS
    }
}
// The strip of container `of` as it is read: the flow it is at, and what is known of all of them by record.
struct Strip<'a> {
    of: usize,
    inputs: &'a [Cell<Input>],
    children: &'a [Vec<usize>],
    boxes: &'a [Box],
    flow: Flow,
    lines: Vec<(usize, Rc<[Line]>)>,
    // The flows beside another so far, and which each box starts, or has its content in: with the margin after it, one that is
    // as tall as the longest beside it.
    lanes: usize,
    keys: Vec<(usize, usize, Option<f64>)>,
    // The spanners with their margins, and where each is across the content box.
    spanners: Vec<[f64; 2]>,
    across: Vec<(usize, f64)>,
    // The boxes above where the flow they are in last waited to before them, by record, and where that is.
    raised: Vec<(usize, f64)>,
    // …and how far the flows around that one had waited.
    above: f64,
    // The tallest a table's row is that asks for no break in it.
    whole_row: f64,
}
// The last box or row of a flow so far: where it ended, and what it says of a break after it.
type Before = Option<(f64, u8)>;
impl<'a> Strip<'a> {
    fn of(i: usize, whole_row: f64, inputs: &'a [Cell<Input>], children: &'a [Vec<usize>], boxes: &'a [Box]) -> Strip<'a> {
        let mut strip = Strip { of: i, inputs, children, boxes, flow: Flow::default(), lines: Vec::new(), lanes: 0, keys: Vec::new(), spanners: Vec::new(), across: Vec::new(), raised: Vec::new(), above: f64::NEG_INFINITY, whole_row };
        let n = inputs[i].get();
        (strip.flow.start, strip.flow.waited) = (n.bt + n.pt, f64::NEG_INFINITY);
        strip.contents(i, 0.0, Some(strip.flow.start));
        strip.flow = std::mem::take(&mut strip.flow).done();
        strip.lines.sort_by_key(|l| l.0);
        strip.raised.sort_by_key(|r| r.0);
        strip
    }
    // The flow of what `read` reads, beside the one it is at.
    fn aside(&mut self, from: f64, read: impl FnOnce(&mut Self)) -> Lane {
        let above = self.above;
        self.above = above.max(self.flow.waited);
        let around = std::mem::take(&mut self.flow);
        (self.flow.start, self.flow.end, self.flow.waited) = (from, from, f64::NEG_INFINITY);
        read(self);
        self.above = above;
        let flow = std::mem::replace(&mut self.flow, around).done();
        self.lanes += 1;
        Lane { id: self.lanes - 1, from, bottom: None, flow }
    }
    fn fork(&mut self, fork: Fork) {
        let reach = fork.lanes.iter().map(|l| l.flow.reach()).fold(fork.top, f64::max);
        let reach = fork.clip.map_or(reach, |clip| reach.min(clip));
        let forces = fork.lanes.iter().any(|l| l.flow.forces());
        // (…at the start of the flow at the least, wherever a negative margin takes it: what is above that takes no room)
        let [top, push] = [fork.top, fork.push].map(|y| y.max(self.flow.start));
        let least = (fork.least - (top - fork.top)).max(0.0);
        let waited = self.flow.waited;
        self.flow.waited = fork.then.map_or(waited, |then| then.max(waited));
        self.flow.forks.push(Fork { top, push, least, reach, forces, waited, ..fork });
    }
    // Box `c`, `top` down the strip, is after the last wait though it is above where that ends.
    fn raise(&mut self, c: usize, top: f64) {
        let waited = self.flow.waited.max(self.above);
        if top < waited - EPS {
            self.raised.push((c - self.of, waited));
        }
    }
    // The flow waits at `y` for the floats above it, what is before that ending `ended`.
    fn stop(&mut self, ended: f64, y: f64) {
        self.flow.stops.push([ended.min(y), y]);
        self.flow.waited = self.flow.waited.max(y);
    }
    // The margins box `c` hands on past its end: its own, and what is left open there of its last child's.
    fn trailing(&self, c: usize) -> f64 {
        let (mut most, mut at) = (0.0_f64, Some(c));
        while let Some(c) = at {
            let n = self.inputs[c].get();
            most = most.max(Input::m(n.mb));
            let open = n.display == DISPLAY_BLOCK && !n.starts_bfc && is_auto(n.height) && n.pb + n.bb == 0.0;
            at = self.children[c].iter().rev().copied().find(|&k| open && in_flow(&self.inputs[k].get()));
        }
        most
    }
    // Where what is in box `c` ends, from its border edge, with the last margin and the floats and without; none where nothing is.
    fn natural(&self, c: usize, n: &Input) -> Option<[f64; 2]> {
        let kids = self.children[c].iter().filter(|&&k| {
            let kn = self.inputs[k].get();
            // (…one of no height with nothing in it is none, wherever a margin leaves it, but one below a float)
            let nothing = n.display == DISPLAY_BLOCK && kn.clear == 0 && self.boxes[k].h == 0.0 && self.children[k].is_empty();
            kn.out_of_flow == 0 && kn.display != DISPLAY_TABLE_COLUMN && (n.starts_bfc || kn.float_kind == 0 && !nothing)
        });
        let ends = kids.map(|&k| {
            let end = self.boxes[k].y + self.boxes[k].h;
            [end + if n.display == DISPLAY_BLOCK { self.trailing(k) } else { Input::m(self.inputs[k].get().mb) }, end]
        });
        let lines = if n.display == DISPLAY_TEXT_BLOCK { lines_of(c).last().map(|l| [l[1]; 2]) } else { None };
        ends.chain(lines).reduce(|a, b| [a[0].max(b[0]), a[1].max(b[1])])
    }
    // Box `c`, its border edge `top` down the strip — `glue` where the box around it starts, if nothing in that comes before
    // it: no break goes between the two.
    fn block(&mut self, c: usize, top: f64, glue: Option<f64>) {
        let n = self.inputs[c].get();
        let bottom = top + self.boxes[c].h;
        self.raise(c, top);
        self.flow.end = self.flow.end.max(bottom);
        if rigid(&n) {
            return self.flow.solid(glue.unwrap_or(top), bottom);
        }
        let (inner_top, mut inner_bottom) = (top + n.bt + n.pt, bottom - n.bb - n.pb);
        // (A box a spanner is in is cut with what is around it, in the rows that makes, and a table's height is its rows' and
        // the spacing around them: the height of neither is one to go on beside.)
        let rows = matches!(n.display, DISPLAY_TABLE | DISPLAY_TABLE_ROW_GROUP);
        let natural = self.natural(c, &n).filter(|_| !rows && spanned(c, self.inputs, self.children, self.boxes).1 == f64::NEG_INFINITY);
        let given = !n.height_is_floor && n.display != DISPLAY_TABLE_ROW && (n.border_height(n.height) - self.boxes[c].h).abs() <= EPS;
        let given = given || natural.is_some_and(|[_, end]| top + end > inner_bottom + EPS);
        if let Some(natural) = natural.map(|[end, _]| top + end).filter(|&end| given || end < inner_bottom - EPS) {
            return self.apart(c, &n, [top, inner_top, inner_bottom, bottom], glue, natural, given);
        }
        // Its first border and padding go with what comes first in it, and its last with what comes last, where nothing of the
        // box is between the two: a break is not "between a box edge and its content" (CSS Fragmentation 3 §4.1).
        let (known, end, waited) = (self.flow.counts(), self.flow.end, self.flow.waited);
        let glued = on_deep_stack(|| self.contents(c, top, Some(glue.unwrap_or(top))));
        let flow = &mut self.flow;
        if let Some(edge) = glued {
            flow.solid(edge, inner_top.min(bottom));
        }
        if clips(&n) {
            flow.end_at(bottom, end, known);
        }
        // (…what overflows it in it too, a float)
        let beside = flow.forks[known[7]..].iter().filter(|f| f.float.is_some()).map(|f| f.reach);
        let reach = flow.solids[known[0]..].iter().map(|s| s[1]).chain(beside).fold(bottom, f64::max);
        let last = flow.margins[known[1]..].last().copied().filter(|m| (m[1] - inner_bottom).abs() <= EPS);
        if inner_bottom < bottom {
            let edge = inner_bottom;
            // (…with the margin before it: no break is between that and the edge either, but one before the two drops it)
            if let Some([ended, _]) = last {
                flow.solid(inner_bottom, bottom);
                inner_bottom = ended;
            }
            let mut held = false;
            for s in flow.solids[known[0]..].iter_mut().chain(flow.raised.iter_mut().map(|r| &mut r.0).filter(|s| s[0] >= top - EPS)).filter(|s| (s[1] - inner_bottom).abs() <= EPS) {
                (s[1], held) = (bottom, true);
            }
            if !held {
                flow.solid(inner_bottom, bottom);
                // (…a box in it, or a float, that goes to its end one that may be broken, a bad place to break all the same)
                let kids = self.children[c].iter().filter(|&&k| in_flow(&self.inputs[k].get()));
                let floats = flow.forks[known[7]..].iter().filter_map(|f| f.float);
                let mut ends = kids.map(|&k| top + self.boxes[k].y + self.boxes[k].h).chain(floats);
                if ends.any(|end| (end - inner_bottom).abs() <= EPS) {
                    flow.avoid_at.push([inner_bottom, edge]);
                }
            }
        }
        if n.breaks & AVOID_INSIDE != 0 && reach > top {
            flow.avoid_in.push([top, reach]);
            // (…the last margin in one is at no break after it)
            if last.is_some() && inner_bottom == bottom {
                flow.margins.pop();
            }
        }
        // (…what comes after a box with a wait in it after all of that)
        if flow.waited > waited {
            flow.waited = flow.waited.max(bottom);
        }
    }
    // …one whose height is not what its content comes to, which ends `natural`: the two go on side by side, and what follows the
    // box waits for the height it is `given` alone — or for the content too, where that is only the least it is.
    fn apart(&mut self, c: usize, n: &Input, [top, inner_top, inner_bottom, bottom]: [f64; 4], glue: Option<f64>, natural: f64, given: bool) {
        let push = glue.unwrap_or(top);
        let mut lane = self.aside(top, |s| {
            if let Some(edge) = on_deep_stack(|| s.contents(c, top, Some(top))) {
                s.flow.solid(edge, inner_top.min(bottom));
            }
            if clips(n) {
                s.flow.end_at(bottom, bottom, [0; 8]);
            }
        });
        if n.breaks & AVOID_INSIDE != 0 {
            let reach = lane.flow.reach().max(bottom);
            lane.flow.avoided[0] = Spans::of(vec![[top, reach]]);
            lane.flow.avoid_in.push([top, reach]);
            self.flow.avoid_in.push([top, bottom]);
        }
        lane.bottom = (!given).then_some(natural);
        self.keys.push((inside(c - self.of), lane.id, None));
        self.flow.solid(push, inner_top.min(bottom));
        self.flow.solid(inner_bottom, bottom);
        self.fork(Fork { top, push, then: (!given).then_some(inner_bottom), least: inner_bottom - top, float: None, clip: clips(n).then_some(bottom), reach: 0.0, forces: false, waited: 0.0, loose: false, lanes: vec![lane] });
    }
    // The boxes and the lines in box `i`, the first of them to start at `glue`; what is left of that where nothing did.
    fn contents(&mut self, i: usize, top: f64, glue: Option<f64>) -> Option<f64> {
        let (inputs, children, boxes) = (self.inputs, self.children, self.boxes);
        let n = inputs[i].get();
        if n.display == DISPLAY_TEXT_BLOCK {
            let own = lines_of(i);
            let lines: Rc<[Line]> = own.iter().map(|l| l.map(|y| top + y)).collect();
            for (k, &[from, to, _]) in lines.iter().enumerate() {
                self.flow.solid(glue.filter(|_| k == 0).map_or(from, |glue| glue.min(from)), to);
                if k > 0 {
                    self.flow.tops.push((from, Some(self.flow.paragraphs.len())));
                }
            }
            self.lines.push((i - self.of, own));
            let left = glue.filter(|_| lines.is_empty());
            self.flow.paragraphs.push((lines, n.lines_kept.map(|k| k as usize)));
            for &c in children[i].iter().filter(|&&c| inputs[c].get().float_kind != 0) {
                self.float(c, top + boxes[c].y);
            }
            return left;
        }
        let known = self.flow.forks.len();
        // (…a single-line flex column's items are one after the other as blocks are, its gaps as margins)
        let stacked = n.display == DISPLAY_FLEX && !n.flex_main_is_x && !n.flex_wrap && !n.flex_main_reverse;
        if n.display != DISPLAY_BLOCK && !stacked {
            return self.side_by_side(i, &n, top, glue);
        }
        let mut before: Before = None;
        let mut glue = glue;
        for (k, &c) in children[i].iter().enumerate() {
            let cn = inputs[c].get();
            let at = top + boxes[c].y;
            // (…a fieldset's legend is of one piece with its top border, the container's own above the strip)
            if cn.out_of_flow == OOF_LEGEND && i != self.of {
                self.flow.solid(glue.take().map_or(at, |glue| glue.min(at)), at + boxes[c].h);
            }
            if cn.out_of_flow != 0 {
                continue;
            }
            if cn.spans() {
                // (…from where its margin starts, or the one it collapses with of a spanner right before it)
                let start = at - Input::m(cn.mt).max(0.0);
                let start = self.spanners.last().map_or(start, |last| start.max(last[1].min(at)));
                if let Some(edge) = glue.take() {
                    self.flow.solid(edge, start);
                }
                if let Some((ended, _)) = before.take().filter(|b| b.0 < start) {
                    self.flow.margins.push([ended, start]);
                }
                let end = at + boxes[c].h + Input::m(cn.mb).max(0.0);
                self.spanners.push([start, end.max(start)]);
                self.across.push((c - self.of, boxes[c].x));
                self.flow.end = self.flow.end.max(end);
                continue;
            }
            if cn.float_kind != 0 {
                self.float(c, at);
                continue;
            }
            if cn.clear != 0 {
                self.stop(before.map_or(at, |b| b.0), at);
            }
            let above = Input::m(cn.mt).max(0.0);
            // (…its own margin alone goes with a break where it is below a float it clears)
            before = before.map(|(ended, after)| (if cn.clear != 0 { ended.max(at - above) } else { ended }, after));
            if let Some((ended, _)) = before {
                let rule = first_break(c, inputs, children);
                if stacked {
                    // (…no margin of an item goes with a break)
                    let below = children[i][..k].iter().rev().map(|&c| inputs[c].get()).find(|cn| cn.out_of_flow == 0).map_or(0.0, |cn| Input::m(cn.mb).max(0.0));
                    self.follow(before, [ended + below, at - above], [at - above, at], rule);
                } else {
                    self.follow(before, [ended, at], [at - above, at], rule);
                }
            }
            // (…nor between the two and its margin, but where clearance took it further down: §4.1's third kind of break)
            let glued = glue.take().filter(|edge| at - edge.max(top + n.bt + n.pt) <= above + EPS);
            if let Some(edge) = glued {
                self.flow.solid(edge, at);
            }
            self.block(c, at, glued);
            before = Some((at + boxes[c].h, last_break(c, inputs, children)));
        }
        let end = top + boxes[i].h - n.pb - n.bb;
        // (…and the last margin, where the box holds it)
        if let Some((ended, _)) = before.filter(|_| i != self.of) {
            let last = children[i].iter().rev().copied().find(|&c| in_flow(&inputs[c].get())).map_or(0.0, |c| self.trailing(c));
            if last > 0.0 && end > ended {
                self.flow.margins.push([ended, end.min(ended + last)]);
            }
        }
        if n.starts_bfc && i != self.of && self.flow.forks[known..].iter().any(|f| f.float.is_some()) {
            self.stop(before.map_or(top + n.bt + n.pt, |b| b.0), end);
        }
        glue
    }
    // What starts `at`, its own margin from `head` on, comes after `before`, the margins between them or the gap from `gap` to
    // `next`: a break may go there, which takes that with it, or is to avoid or forced, by the `rule` of the two — a forced one
    // leaves the margin after it (CSS Fragmentation 3 §5.2).
    fn follow(&mut self, before: Before, [gap, next]: [f64; 2], [head, at]: [f64; 2], rule: u8) {
        let Some((ended, after)) = before else { return };
        if next > gap {
            self.flow.margins.push([gap, next]);
        }
        self.flow.tops.push((at, None));
        if at < self.flow.waited - EPS {
            self.flow.raised_tops.push([at, self.flow.waited]);
        }
        let rule = rule | after;
        if rule & (BREAK_BEFORE | BREAK_AFTER) != 0 {
            self.flow.forced.push([ended, head.max(ended)]);
        } else if rule & (AVOID_BEFORE | AVOID_AFTER) != 0 {
            self.flow.avoid_at.push([ended.min(at), at]);
        }
    }
    // The items of a flex or grid container, or the rows or the cells of a table's box: the ones side by side each a flow — one
    // with those under it — and those one after the other, whole rows of them, as blocks are.
    fn side_by_side(&mut self, i: usize, n: &Input, top: f64, glue: Option<f64>) -> Option<f64> {
        let (inputs, children, boxes) = (self.inputs, self.children, self.boxes);
        let mut items: Vec<usize> = children[i].iter().copied().filter(|&c| inputs[c].get().out_of_flow == 0 && inputs[c].get().display != DISPLAY_TABLE_COLUMN).collect();
        let head = |c: usize| boxes[c].y - Input::m(inputs[c].get().mt).max(0.0);
        items.sort_by(|&a, &b| head(a).total_cmp(&head(b)));
        let foot = |c: usize| boxes[c].y + boxes[c].h + Input::m(inputs[c].get().mb).max(0.0);
        let (row, grid) = (n.display == DISPLAY_TABLE_ROW, n.display == DISPLAY_GRID);
        let mut before: Before = None;
        let mut glue = glue;
        let mut rest = &items[..];
        while let Some((&first, _)) = rest.split_first() {
            // (…a row's cells are in it, however far down the rows one spans)
            let mut end = if row { boxes[i].h } else { foot(first) };
            let count = if row { rest.len() } else {
                1 + rest[1..].iter().take_while(|&&c| {
                    let beside = head(c) < end - EPS || head(c) <= head(first) + EPS;
                    end = if beside { end.max(foot(c)) } else { end };
                    beside
                }).count()
            };
            let (group, below) = rest.split_at(count);
            rest = below;
            let at = top + head(first);
            let rule = |of: fn(usize, &[Cell<Input>], &[Vec<usize>]) -> u8| group.iter().fold(0, |rule, &c| rule | of(c, inputs, children));
            if let Some((ended, _)) = before {
                // (…of a table's, the spacing: what a height given it leaves empty is no gap)
                let gap = if n.display == DISPLAY_TABLE { ended.max(at - n.sp_y) } else { ended };
                self.follow(before, [gap, at], [at, at], rule(first_break));
            }
            before = Some((top + end, rule(last_break)));
            let glue = glue.take().unwrap_or(at);
            // (…an item as tall as its line no shorter than that was, whatever margin in it a break takes: Chrome and Firefox)
            let tallest = group.iter().filter(|&&c| stretched(&inputs[c].get(), n)).map(|&c| foot(c)).reduce(f64::max);
            let least = tallest.map_or(0.0, |tallest| top + tallest - at);
            if let [c] = *group && !row && !(least > 0.0 && self.natural(c, &inputs[c].get()).is_some_and(|[end, content]| end > content + EPS)) {
                if inputs[c].get().display == DISPLAY_TABLE_ROW && boxes[c].h > 0.0 && boxes[c].h <= self.whole_row + EPS {
                    self.flow.avoid_in.push([at, at + boxes[c].h]);
                }
                self.item(c, n, [top + boxes[c].y, at], glue);
                continue;
            }
            let mut lanes: Vec<([f64; 2], Vec<usize>)> = Vec::new();
            for &c in group {
                let mut lane = ([boxes[c].x, boxes[c].x + boxes[c].w], vec![c]);
                lanes.retain_mut(|(over, items)| {
                    let apart = over[1] <= lane.0[0] + EPS || over[0] >= lane.0[1] - EPS;
                    if !apart {
                        lane.0 = [over[0].min(lane.0[0]), over[1].max(lane.0[1])];
                        lane.1.splice(0..0, items.drain(..));
                    }
                    apart
                });
                lanes.push(lane);
            }
            let lanes = lanes.into_iter().map(|(_, mut items)| {
                items.sort_by(|&a, &b| boxes[a].y.total_cmp(&boxes[b].y));
                let start = top + if grid { head(items[0]) } else { boxes[items[0]].y };
                let mut lane = self.aside(start, |s| {
                    let mut before: Before = None;
                    for &c in &items {
                        let at = top + boxes[c].y;
                        s.follow(before, [at, at], [top + head(c), at], first_break(c, inputs, children));
                        s.item(c, n, [at, top + head(c)], top + head(c));
                        before = Some((at + boxes[c].h, last_break(c, inputs, children)));
                    }
                });
                lane.bottom = items.iter().map(|&c| foot(c)).filter(|&foot| foot <= end + EPS).reduce(f64::max).map(|foot| top + foot);
                for &c in &items {
                    let cn = inputs[c].get();
                    let fills = (foot(c) - end).abs() <= EPS && (row || stretched(&cn, n) || n.display == DISPLAY_FLEX && !n.flex_main_is_x && is_auto(cn.height));
                    self.keys.push((outside(c - self.of), lane.id, fills.then_some(Input::m(cn.mb).max(0.0))));
                }
                lane
            }).collect();
            self.flow.end = self.flow.end.max(top + end);
            self.flow.solid(glue, at);
            self.fork(Fork { top: at, push: glue, then: Some(top + end), least, float: None, clip: None, reach: 0.0, forces: false, waited: 0.0, loose: n.display == DISPLAY_FLEX, lanes });
        }
        glue
    }
    // Item `c` of container `n`, its border edge `top` down the strip, its margin before that from `head` on, and `glue` where what
    // it is of one piece with starts: a grid's margin is, and a flex container's no more than room (Chrome and Firefox).
    fn item(&mut self, c: usize, n: &Input, [top, head]: [f64; 2], glue: f64) {
        let whole = n.display == DISPLAY_GRID || head == top;
        self.flow.solid(glue, if whole { top } else { head });
        self.block(c, top, whole.then_some(glue));
    }
    // Float `c`, its border edge `top` down the strip, its margins its own.
    fn float(&mut self, c: usize, top: f64) {
        let n = self.inputs[c].get();
        let (from, bottom) = (top - Input::m(n.mt).max(0.0), top + self.boxes[c].h);
        let to = (bottom + Input::m(n.mb)).max(bottom);
        if rigid(&n) {
            self.raise(c, top);
            return self.flow.solid(from, to);
        }
        let mut lane = self.aside(from, |s| s.block(c, top, Some(from)));
        lane.bottom = Some(to);
        self.keys.push((outside(c - self.of), lane.id, None));
        self.flow.end = self.flow.end.max(to);
        self.fork(Fork { top: from, push: from, then: None, least: 0.0, float: Some(to), clip: None, reach: 0.0, forces: false, waited: 0.0, loose: false, lanes: vec![lane] });
    }
}
// What a box says of a break before it, or its first child does, or that one's (CSS Fragmentation 3 §3.1: "propagated") — and
// any of a table row's cells.
fn first_break(c: usize, inputs: &[Cell<Input>], children: &[Vec<usize>]) -> u8 {
    end_break(c, BREAK_BEFORE | AVOID_BEFORE, |kids| kids.iter().copied().find(|&k| in_flow(&inputs[k].get())), inputs, children)
}
fn last_break(c: usize, inputs: &[Cell<Input>], children: &[Vec<usize>]) -> u8 {
    end_break(c, BREAK_AFTER | AVOID_AFTER, |kids| kids.iter().rev().copied().find(|&k| in_flow(&inputs[k].get())), inputs, children)
}
// …the ones of `sides`, down the child there that `end` finds.
fn end_break(c: usize, sides: u8, end: impl Fn(&[usize]) -> Option<usize> + Copy, inputs: &[Cell<Input>], children: &[Vec<usize>]) -> u8 {
    let mut rule = 0;
    let mut at = Some(c);
    while let Some(c) = at {
        let n = inputs[c].get();
        rule |= n.breaks & sides;
        at = match n.display {
            _ if rigid(&n) => None,
            DISPLAY_TABLE_ROW => return children[c].iter().fold(rule, |rule, &k| rule | on_deep_stack(|| end_break(k, sides, end, inputs, children))),
            DISPLAY_BLOCK | DISPLAY_TABLE | DISPLAY_TABLE_ROW_GROUP => end(&children[c]),
            _ => None,
        };
    }
    rule
}
// Whether item `n` of grid or flex container `around` is as tall as its area or its line.
fn stretched(n: &Input, around: &Input) -> bool {
    is_auto(n.height) && match around.display {
        DISPLAY_GRID => matches!(n.grid_self[1], GRID_STRETCH | GRID_BY_RATIO) && n.auto_margins & 12 == 0,
        DISPLAY_FLEX => around.flex_main_is_x && n.flex_stretch,
        _ => false,
    }
}
fn in_flow(n: &Input) -> bool {
    n.out_of_flow == 0 && n.float_kind == 0
}

// ── where it is cut ──────────────────────────────────────────────────────────────────────────────────────────────────

// The stretch of a flow from `from` to `to`, between two spanners, with what goes on beside it.
struct Section<'a> {
    // How many more stretches the strip may be cut into.
    left: &'a Cell<usize>,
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
    forks: Vec<(&'a Fork, Vec<Section<'a>>)>,
    flow: &'a Flow,
    // What it was cut into, by where in a column it started, `held` or not, for the height being tried: the flow around asks
    // again wherever it breaks before this one, or one beside it does, and is itself asked again.
    cuts: std::cell::RefCell<Vec<((u64, bool), Rc<Cut>)>>,
}
// A flow cut into columns of one height, counted from the one it starts in: its stretches in them, the flows beside it that were
// cut by themselves, the last column anything is in, the columns something of one piece makes longer, the worst break of all
// (`Section::best_break`) and how much longer the columns have to be for one of the breaks to move.
struct Cut {
    stretches: Vec<Stretch>,
    lanes: Vec<LaneCut>,
    last: usize,
    longer: rustc_hash::FxHashMap<usize, f64>,
    worst: u8,
    lacks: f64,
    // The first break of all: how bad it is, and whether nothing comes before it.
    first: Option<u8>,
    pushed: bool,
}
// …one of those flows: which it is, the column it starts in, how far the ones side by side go, the last column it shows
// anything in, and where on the strip it ends.
struct LaneCut {
    id: usize,
    column: usize,
    cut: Rc<Cut>,
    end: Option<Place>,
    last: usize,
    foot: f64,
}
// …and that one in the columns of the whole row.
struct PlacedLane {
    id: usize,
    stretches: Vec<Stretch>,
    end: Option<Place>,
    last: usize,
    foot: f64,
}
// A fork in the column that is being filled, its flows cut from there where one of them does not fit it, each from its column.
struct Aside<'a, 'b> {
    fork: &'b Fork,
    lanes: &'b [Section<'a>],
    // Where they part, one a negative margin takes up beside what the flow waited for no further up than it went on from.
    top: f64,
    at: Place,
    cuts: Vec<(usize, Rc<Cut>)>,
    end: Place,
    // …how much longer the columns have to be for one of the breaks in them to move.
    lacks: f64,
}
// Where a flow waits for the ones beside it: from where to where on the strip, and the place it goes on at.
struct Pause {
    at: f64,
    to: f64,
    end: Place,
}
// The column on each side of which there is a break, and how far down it something at `y` of the strip ends.
fn end_in(stretches: &[Stretch], y: f64) -> Place {
    let mut k = stretches.partition_point(|s| s.ended < y - EPS);
    while stretches.get(k).is_some_and(|s| s.joined && s.from <= y + EPS) {
        k += 1;
    }
    let k = k.max(1) - 1;
    let s = stretches[k];
    let down = s.place(y).y;
    // (…in the margin a break took with it, with the column)
    let cut = stretches.get(k + 1).is_some_and(|next| !next.joined && next.from <= y + EPS);
    Place { column: s.at.column, y: if cut { down.min(s.extent.max(s.at.y)) } else { down } }
}
// How tall the columns of a row are: all as tall as each other, but where something of one piece in one is longer.
struct Heights {
    each: f64,
    longer: rustc_hash::FxHashMap<usize, f64>,
}
impl Heights {
    // (…a pixel at the least: columns of no height have their content one pixel to each, in Chrome and Firefox)
    fn all(height: f64) -> Heights {
        Heights { each: height.max(1.0), longer: Default::default() }
    }
    fn of(&self, column: usize) -> f64 {
        self.longer.get(&column).map_or(self.each, |&longer| longer.max(self.each))
    }
    fn lengthen(&mut self, column: usize, height: f64) {
        if height > self.each + EPS {
            let longer = self.longer.entry(column).or_insert(0.0);
            *longer = longer.max(height);
        }
    }
    // The place `by` further than `at` down the columns, one after the other.
    fn further(&self, at: Place, by: f64) -> Place {
        let (mut at, mut by) = (at, by);
        while at.y + by > self.of(at.column) + EPS && at.column < MOST_COLUMNS {
            by -= (self.of(at.column) - at.y).max(0.0);
            at = Place { column: at.column + 1, y: 0.0 };
        }
        at.down(by)
    }
    // …of what starts there: at the top of the next column, not at the end of one.
    fn start(&self, at: Place, by: f64) -> Place {
        let start = self.further(at, by);
        if by > EPS && start.y >= self.of(start.column) - EPS { Place { column: start.column + 1, y: 0.0 } } else { start }
    }
}
impl<'a> Section<'a> {
    fn of(flow: &'a Flow, from: f64, to: f64, left: &'a Cell<usize>) -> Section<'a> {
        let inside = |list: &[[f64; 2]]| -> Vec<[f64; 2]> { list.iter().copied().filter(|s| s[0] >= from - EPS && s[0] < to - EPS && s[1] > from).map(|s| [s[0], s[1].min(to)]).collect() };
        let margins = inside(&flow.margins);
        Section {
            left,
            from,
            to,
            // (…the margin before a spanner is no content)
            end: margins.iter().find(|m| m[1] >= to - EPS).map_or(flow.end.min(to), |m| m[0]).max(from),
            solids: inside(&flow.solids),
            tops: flow.tops.iter().filter(|t| t.0 > from + EPS && t.0 < to - EPS).map(|&(at, paragraph)| (at, paragraph, flow.avoids(at))).collect(),
            gaps: Spans::of(margins),
            avoid_ends: {
                let mut ends: Vec<f64> = flow.avoid_in.iter().map(|a| a[1]).filter(|&end| end > from && end < to).collect();
                ends.sort_by(f64::total_cmp);
                ends
            },
            forced: flow.forced.iter().copied().filter(|f| f[1] > from + EPS && f[1] < to - EPS).collect(),
            forks: flow.forks.iter().filter(|f| f.top >= from - EPS && f.top < to - EPS).map(|f| (f, f.lanes.iter().map(|l| on_deep_stack(|| Section::of(&l.flow, l.from, f64::INFINITY, left))).collect())).collect(),
            flow,
            cuts: Default::default(),
        }
    }
    // The section and what is beside it cut every `height` from the top of the first column on.
    fn cut_all(&self, height: f64) -> Cut {
        self.left.set(MOST_PIECES);
        self.forget();
        self.cut_from(0.0, false, height)
    }
    fn forget(&self) {
        self.cuts.borrow_mut().clear();
        self.forks.iter().flat_map(|f| &f.1).for_each(|lane| on_deep_stack(|| lane.forget()));
    }
    // …or from `y` down its first column on.
    fn cut(&self, y: f64, held: bool, height: f64) -> Rc<Cut> {
        let key = (y.to_bits(), held);
        if let Some((_, cut)) = self.cuts.borrow().iter().find(|c| c.0 == key) {
            return cut.clone();
        }
        let cut = Rc::new(on_deep_stack(|| self.cut_from(y, held, height)));
        self.cuts.borrow_mut().push((key, cut.clone()));
        cut
    }
    // The column the flow is at ends where the first thing it has no room for starts, or at a better break before that. Where
    // nothing better is left than for it to start there, it is `held`.
    fn cut_from(&self, y: f64, held: bool, height: f64) -> Cut {
        let mut heights = Heights::all(height);
        let mut cut = self.cut_into(&mut heights, y, held, height);
        cut.stretches.iter().for_each(|s| heights.lengthen(s.at.column, s.extent));
        cut.longer = heights.longer;
        cut
    }
    fn cut_into(&self, heights: &mut Heights, y: f64, held: bool, height: f64) -> Cut {
        let start = Place { column: 0, y };
        let mut cut = Cut::of(Vec::new());
        let (mut from, mut at, mut joined, mut ended) = (self.from, start, false, self.from);
        let (mut solid, mut forced, mut fork) = (0, 0, 0);
        let mut floats: Vec<(f64, Place)> = Vec::new();
        loop {
            cut.last = cut.last.max(at.column);
            if at.column >= MOST_COLUMNS || self.left.get() == 0 {
                cut.stretches.push(Stretch { from, at, extent: height, joined, ended });
                return cut;
            }
            self.left.set(self.left.get() - 1);
            let limit = from + (heights.of(at.column) - at.y).max(0.0);
            let top = at.y <= EPS || held && cut.stretches.is_empty();
            while self.solids.get(solid).is_some_and(|s| s[0] < ended - EPS) {
                solid += 1;
            }
            // Where the first solid that does not fit starts; one that starts the column is in it all the same, and pushes
            // the end of it down.
            let (mut reach, mut crossing) = (limit, f64::INFINITY);
            // (…with what a negative margin takes up beside what the flow waited for)
            let raised = |y: f64, waited: f64| y < ended - EPS && waited >= ended - EPS;
            let above = self.flow.raised.iter().filter(|r| raised(r.0[0], r.1) && r.0[1] > from).map(|r| r.0);
            for s in above.chain(self.solids[solid..].iter().copied()) {
                if s[0] <= from + EPS && top {
                    reach = reach.max(s[1]);
                } else if s[0] >= reach - EPS && s[0] > from + EPS {
                    break;
                } else if s[1] > reach + EPS && !self.flow.raised.iter().any(|r| r.0 == s && r.1 > reach + EPS) {
                    // (…but one a negative margin takes up beside what does not fit either comes after that)
                    crossing = s[0];
                    break;
                }
            }
            // (…nor does what starts at its end or past it, beside something that is longer than it)
            let past = self.tops[self.tops.partition_point(|t| t.0 < limit - EPS || t.0 <= from + EPS)..].first().map_or(f64::INFINITY, |t| t.0);
            if past < reach - EPS {
                crossing = crossing.min(past);
            }
            // (…a box in the margin a break took ends what is before that, and a float is with what comes after)
            while self.forks.get(fork).is_some_and(|(f, _)| f.top < ended - EPS && f.float.is_none() && !raised(f.top, f.waited)) {
                fork += 1;
            }
            let mut beside: Vec<Aside> = Vec::new();
            let (mut pause, mut pushed): (Option<Pause>, bool) = (None, false);
            for (f, lanes) in &self.forks[fork..] {
                let above = raised(f.top, f.waited);
                let (head, push) = if above { (f.top.max(from), f.push) } else { (f.top, f.push.max(from)) };
                if head < f.waited - EPS && f.waited > reach + EPS {
                    break;
                }
                if head > from + EPS && head >= crossing.min(reach) - EPS {
                    // (…one right at the end of the column starts in the next, with what is of one piece with it: a box of no
                    // height, too, that ends the flow, whose content is past it)
                    let ends = head <= crossing.min(reach) + EPS && f.reach > head + EPS;
                    if ends && (push < head - EPS || head >= self.end - EPS) && (push > from + EPS || !top) {
                        crossing = crossing.min(push);
                    }
                    break;
                }
                // (…one in the margin the break took, where the column starts)
                let place = at.down((head - from).max(0.0));
                let mut aside = Aside { fork: f, lanes, top: head, at: place, cuts: Vec::new(), end: place, lacks: f64::INFINITY };
                // (…past the end of the column, where something of one piece in that is longer)
                let past = place.y > heights.of(at.column) + EPS;
                if past || f.reach > limit + EPS || f.forces {
                    if past || aside.cut(false, height) {
                        if push > from + EPS || !top {
                            (crossing, pushed) = (crossing.min(push), true);
                            cut.lacks = cut.lacks.min(aside.lacks);
                            break;
                        }
                        aside.cut(true, height);
                    }
                    let end = aside.end;
                    let longer = aside.cuts.iter().flat_map(|(column, c)| c.stretches.iter().filter(move |s| column + s.at.column == at.column)).map(|s| from + (s.extent - at.y));
                    reach = longer.fold(reach, f64::max);
                    beside.push(aside);
                    // (…further down than what follows is on the strip, or not as far where a break took a margin of it)
                    if let Some(then) = f.then.filter(|&then| end.past(at.down(then - from)) || then > limit + EPS) {
                        pause = Some(Pause { at: head, to: then, end });
                        break;
                    }
                } else {
                    beside.push(aside);
                }
            }
            if past < reach - EPS && pause.is_none() {
                crossing = crossing.min(past);
            }
            // …or where what clears a float is no further down than that ends
            floats.retain(|&(to, end)| to >= from - EPS || end.past(at));
            let known = beside.iter().filter(|a| !a.cuts.is_empty()).filter_map(|a| a.fork.float.map(|to| (to, a.end)));
            let known: Vec<(f64, Place)> = floats.iter().copied().chain(known).collect();
            if !known.is_empty() {
                let before = pause.as_ref().map_or(crossing.min(reach), |p| p.at);
                let lowest = known.iter().map(|f| f.0).fold(before, f64::max);
                let waits = |&[ended, y]: &[f64; 2]| {
                    let above = known.iter().filter(|f| f.0 <= y + EPS);
                    // (…no further from what comes before it than that ends, where it is a float it is there for)
                    let own = if above.clone().any(|f| f.0 >= y - EPS) { ended.max(from) } else { y };
                    let end = above.map(|f| f.1).fold(at.down(own - from), |a, b| if b > a { b } else { a });
                    let place = at.down(y - from);
                    (own <= before + EPS && (end.past(place) || place.past(end))).then_some(Pause { at: y, to: y, end })
                };
                let stop = self.flow.stops[self.flow.stops.partition_point(|s| s[1] < ended - EPS)..].iter().take_while(|s| s[1] < self.to && s[1] <= lowest + EPS).find_map(waits);
                if let Some(stop) = stop {
                    beside.retain(|a| a.top < stop.at - EPS);
                    pause = Some(stop);
                }
            }
            let stretch = Stretch { from, at, extent: at.down(reach - from).y, joined, ended };
            // (…one right where the flow went on after what is beside it is still to come)
            while self.forced.get(forced).is_some_and(|f| f[1] <= from + EPS && !(joined && f[0] >= from - EPS)) {
                forced += 1;
            }
            // (…one after a box that waits for the float in it comes after that wait, one before what is side by side ahead of it)
            let ends = pause.as_ref().map_or(reach.min(crossing) + EPS, |p| if p.to > p.at { p.at } else { p.at - EPS });
            if let Some(&[stop, next]) = self.forced.get(forced).filter(|f| f[0] <= ends) {
                cut.stretches.push(stretch);
                let ends = stop.max(from + 2.0 * EPS);
                // (…one that goes on past the break is what comes after it)
                beside.retain(|a| a.top < stop - EPS || a.fork.float.is_some() || a.fork.then.unwrap_or(a.fork.top + a.fork.least) <= stop + EPS);
                fork += beside.iter().filter(|a| a.top < ends - EPS).count();
                beside.into_iter().for_each(|a| cut.take(a, ends, stop, &mut floats, heights));
                (from, at, joined, ended) = (next, Place { column: at.column + 1, y: 0.0 }, false, next);
                forced += 1;
                continue;
            }
            let done = pause.is_none() && crossing == f64::INFINITY && self.end <= reach + EPS;
            let last = match &pause {
                Some(pause) => pause.at,
                None if done => f64::INFINITY,
                None => {
                    // (…but that something beside goes on in the next one from there)
                    let last = crossing.min(reach);
                    Some(self.gaps.reach(last, EPS)).filter(|&end| !pushed && last >= from - EPS && last < end - EPS).unwrap_or(last)
                }
            };
            // (…columns of no height, with nothing in them to push their end down)
            if last <= from + EPS && top && pause.is_none() {
                cut.stretches.push(stretch);
                beside.into_iter().for_each(|a| cut.take(a, f64::INFINITY, f64::INFINITY, &mut floats, heights));
                return cut;
            }
            let (appeal, better) = self.best_break([from, ended], joined && !top, last, reach, pause.is_none() && !done, &beside);
            let breaks = better.is_some() || !done && pause.as_ref().is_none_or(|p| p.end.column > at.column) || beside.iter().any(|a| self.breaks_in(a).is_some());
            if breaks {
                cut.worst = cut.worst.max(appeal);
                cut.first.get_or_insert(appeal);
                cut.lacks = cut.lacks.min(self.lacks(solid, limit, appeal));
            }
            cut.stretches.push(stretch);
            match better {
                None if done => {
                    beside.into_iter().for_each(|a| cut.take(a, f64::INFINITY, f64::INFINITY, &mut floats, heights));
                    return cut;
                }
                None if pause.is_some() => {
                    let Some(pause) = pause else { return cut };
                    let forks = beside.len();
                    beside.into_iter().for_each(|a| cut.take(a, f64::INFINITY, pause.at, &mut floats, heights));
                    (from, at, joined, ended) = (pause.to, pause.end, true, pause.to);
                    fork += forks;
                }
                next => {
                    let next = next.unwrap_or(last);
                    cut.pushed |= cut.stretches.len() == 1 && !top && next <= from + EPS;
                    fork += beside.iter().filter(|a| a.top < next - EPS).count();
                    beside.into_iter().for_each(|a| cut.take(a, next, next, &mut floats, heights));
                    ended = self.flow.raised_tops.iter().filter(|t| (t[0] - next).abs() <= EPS).map(|t| t[1]).fold(next.max(if next < from { ended } else { next }), f64::max);
                    (from, at, joined) = (next, Place { column: at.column + 1, y: 0.0 }, false);
                }
            }
        }
    }
    // How bad the first break in the flows of `aside` is, one in a box around it that asks for none too: none where they are
    // not broken.
    fn breaks_in(&self, aside: &Aside) -> Option<u8> {
        let fork = aside.fork;
        let end = fork.then.or(fork.float).unwrap_or(fork.top + fork.least);
        // (…one that starts in a further column is, before it)
        let own = aside.cuts.iter().filter_map(|(column, cut)| cut.first.or((*column > 0).then_some(0))).max()?;
        Some(if self.flow.avoided[0].reach(fork.top, EPS) >= end - EPS { 2 } else { own })
    }
    // How much further than `limit` a column has to go for the break in it to move, `solid` the first it may hold: to something
    // more of one piece in it, the rest of a box to be kept in one, or another place to break it where this one is bad.
    fn lacks(&self, solid: usize, limit: f64, appeal: u8) -> f64 {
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
        if next > limit + EPS { next - limit } else { f64::INFINITY }
    }
    // The best place to break a column that starts at `from` and has room to `last`, where one is better than to go on to that —
    // and `break` there, or go on in the flows `beside` — and how bad it is: 0 for a good one, 1 where it leaves too few lines of
    // a paragraph on one side, 2 where a box asks for none there (CSS Fragmentation 3 §4.3, whose rules are dropped in that
    // order) — the last of the least bad ones, right at `from` too in a flow that has `waited` for what is beside it.
    fn best_break(&self, [from, ended]: [f64; 2], waited: bool, last: f64, reach: f64, breaks: bool, beside: &[Aside]) -> (u8, Option<f64>) {
        // (…too few after it only where an earlier break would leave enough before that one: Chrome's three-line paragraph is
        // broken after its second line, if it has to be)
        let few = |(lines, [orphans, widows]): &(Rc<[Line]>, [usize; 2]), at: f64| {
            let above = |y: f64| lines.partition_point(|l| l[0] < y - EPS);
            let (first, cut) = (above(from), above(at));
            cut > first && cut < lines.len() && (cut - first < *orphans || cut > (first + orphans).max(lines.len().saturating_sub(*widows)))
        };
        let paragraphs = &self.flow.paragraphs;
        // (…and what is broken beside it is, wherever this one is below where that starts)
        let around = |at: f64| beside.iter().filter(|a| a.top < at - EPS).filter_map(|a| self.breaks_in(a)).fold(0, u8::max);
        let own = if !breaks {
            0
        } else if self.flow.avoids(last) {
            2
        } else {
            let long = &self.flow.long;
            let mut cut = long[..long.partition_point(|p| p.0 < last - EPS)].iter().rev().take_while(|p| p.1 >= last - EPS);
            u8::from(cut.any(|p| few(&paragraphs[p.2], last)))
        };
        let mut best = (own.max(around(if breaks { last } else { f64::INFINITY })), None);
        // (…before all that goes on beside, too)
        let below = if breaks { last - EPS } else { last + EPS };
        for &(at, paragraph, avoid) in self.tops[..self.tops.partition_point(|t| t.0 < below)].iter().rev().take_while(|t| t.0 > from + if waited { -EPS } else { EPS }) {
            if best.0 == 0 {
                break;
            }
            // (…none before what a negative margin takes up, but where what is above that ends in the column)
            let own = self.flow.raised_tops.iter().find(|t| t[0] == at);
            if own.map_or(at < ended - EPS, |t| t[1] > reach + EPS || t[1] < ended - EPS) {
                continue;
            }
            let own = if avoid { 2 } else { u8::from(paragraph.is_some_and(|p| few(&paragraphs[p], at))) };
            let appeal = own.max(around(at));
            if appeal < best.0 {
                best = (appeal, Some(at));
            }
        }
        // (…or before what a negative margin takes up above where it went on)
        for &[at, _] in self.flow.raised_tops.iter().filter(|t| waited && t[0] < from - EPS && t[1] >= from - EPS) {
            let own = if self.flow.avoids(at) { 2 } else { 0 };
            if own < best.0 {
                best = (own, Some(at));
            }
        }
        best
    }
    // How long each run of it between two forced breaks is, the last to `flow` or to the end of what is beside it, in one column.
    fn runs(&self, flow: f64) -> impl Iterator<Item = (f64, usize)> + '_ {
        let flow = self.forks.iter().map(|f| f.0.reach).fold(flow, f64::max);
        let starts = std::iter::once(self.from).chain(self.forced.iter().map(|f| f[1]));
        starts.zip(self.forced.iter().map(|f| f[0]).chain(std::iter::once(flow))).map(|(from, to)| (to - from, 1))
    }
    // …where some are in what is beside it: how long each column is with no other.
    fn lengths(&self, flow: f64) -> Vec<(f64, usize)> {
        let cut = self.cut_all(f64::INFINITY);
        let mut runs = vec![(0.0_f64, 1); cut.last + 1];
        let placed = cut.placed();
        let lanes = placed.iter().map(|l| (&l.stretches, l.foot));
        for (stretches, foot) in std::iter::once((&cut.stretches, flow)).chain(lanes) {
            for (k, s) in stretches.iter().enumerate() {
                let end = stretches.get(k + 1).map_or(foot, |next| next.ended.min(foot));
                // (…past the last where a box shows nothing of it)
                if let Some(run) = runs.get_mut(s.at.column) {
                    run.0 = run.0.max(s.at.y + (end - s.from).max(0.0));
                }
            }
        }
        runs
    }
    // How long the longest stretch is that nothing breaks, or that asks for no break, of what is past `least`.
    fn whole(&self, least: f64) -> f64 {
        let avoided = self.flow.avoid_in.iter().filter(|a| a[0] >= self.from - EPS && a[1] <= self.to + EPS);
        let own = self.solids.iter().chain(avoided).map(|s| s[1] - s[0].max(least));
        own.chain(self.forks.iter().flat_map(|(f, lanes)| lanes.iter().map(|lane| on_deep_stack(|| lane.whole(f.top))))).fold(0.0, f64::max)
    }
    // …into `count` columns as short as they can be, and no longer than `most` (CSS Multi-column 1 §7.1): from what the
    // content comes to shared out among them — by the runs its forced breaks make of it, `flow` its height with its last margin
    // — lengthened by the least that lets something more into one of them, while they are too many or broken badly.
    fn balanced(&self, count: usize, flow: f64, most: f64) -> (f64, Cut) {
        let mut runs: Vec<(f64, usize)> = if self.forks.iter().any(|f| f.0.forces) { self.lengths(flow) } else { self.runs(flow).collect() };
        let share = |&(length, columns): &(f64, usize)| length / columns as f64;
        for _ in runs.len()..count {
            if let Some(longest) = runs.iter_mut().max_by(|a, b| share(a).total_cmp(&share(b))) {
                longest.1 += 1;
            }
        }
        let whole = self.whole(self.from);
        let mut height = runs.iter().map(share).fold(whole, f64::max).min(most);
        let longest = self.forks.iter().map(|f| f.0.reach).fold(flow, f64::max).max(self.from + whole) - self.from;
        let mut steps = 0;
        loop {
            let cut = self.cut_all(height);
            // (…to the end of the longest thing in them, too)
            let over = Some(cut.longer.values().copied().fold(height, f64::max) - height).filter(|&over| over > EPS);
            let settled = cut.last < count.max(runs.len()) && cut.worst == 0 && over.is_none();
            let lacks = over.map_or(cut.lacks, |over| over.min(cut.lacks));
            if settled || height >= most.min(longest) || !lacks.is_finite() {
                return (height, cut);
            }
            steps += 1;
            height = (height + if steps > FINE_STEPS { lacks.max(longest / FINE_STEPS as f64) } else { lacks }).min(most);
        }
    }
}
impl Aside<'_, '_> {
    // Its flows cut from where they start: how far the longest of them goes, or the box they are in at the least. Whether there
    // is no room for them to start: for any of them, but in a `loose` row for one at the very top, or for all.
    fn cut(&mut self, held: bool, height: f64) -> bool {
        let (at, top) = (self.at, self.top);
        let mut heights = Heights::all(height);
        let lower = |l: &Lane| self.fork.loose && l.from > top + EPS;
        self.cuts = self.lanes.iter().zip(&self.fork.lanes).map(|(s, l)| {
            let start = heights.start(at, l.from - top);
            (start.column, s.cut(start.y, held && !lower(l), height))
        }).collect();
        self.lacks = self.cuts.iter().map(|c| c.1.lacks).fold(f64::INFINITY, f64::min);
        let pushed = |(c, l): (&(usize, Rc<Cut>), &Lane)| c.1.pushed && !lower(l);
        if !held && (self.cuts.iter().zip(&self.fork.lanes).any(pushed) || self.cuts.iter().all(|c| c.1.pushed)) {
            return true;
        }
        // (…or where that breaks it at a better place)
        for (((column, cut), s), _) in self.cuts.iter_mut().zip(self.lanes).zip(&self.fork.lanes).filter(|((c, _), l)| lower(l) && (c.1.pushed || c.1.first > Some(0))) {
            let next = s.cut(0.0, false, height);
            if cut.pushed || next.first < cut.first {
                (*column, *cut) = (*column + 1, next);
            }
        }
        for (column, c) in &self.cuts {
            c.stretches.iter().for_each(|s| heights.lengthen(column + s.at.column, s.extent));
        }
        let ends = self.cuts.iter().zip(&self.fork.lanes).filter_map(|((column, c), l)| l.bottom.map(|bottom| end_in(&c.stretches, bottom).across(*column)));
        let least = heights.further(at, (self.fork.top + self.fork.least - top).max(0.0));
        self.end = ends.fold(least, |a, b| if b > a { b } else { a });
        false
    }
}
impl Cut {
    fn of(stretches: Vec<Stretch>) -> Cut {
        Cut { stretches, lanes: Vec::new(), last: 0, longer: Default::default(), worst: 0, lacks: f64::INFINITY, first: None, pushed: false }
    }
    // What is beside it from a place on, where the flow is broken at `next` and shows what is `within` before that.
    fn take(&mut self, aside: Aside, next: f64, within: f64, floats: &mut Vec<(f64, Place)>, heights: &mut Heights) {
        let Aside { fork, top, at, cuts, end, lacks, .. } = aside;
        // (…in columns longer by what lets more of that in, it may not be)
        self.lacks = self.lacks.min(lacks);
        if top >= next - EPS {
            return;
        }
        if cuts.is_empty() {
            // (…all of it in the column, which it says where the flow has something of it elsewhere: past the break, beside what is
            // after the wait, above that, or in the margin the last break took)
            let Some(&Stretch { from, extent, .. }) = self.stretches.last() else { return };
            if fork.reach > within + EPS || fork.lanes.iter().any(|l| l.from < from - EPS) {
                self.lanes.extend(fork.lanes.iter().map(|l| {
                    let stretch = Stretch { from: l.from, at: Place { column: 0, ..at.down(l.from - top) }, extent, joined: false, ended: l.from };
                    LaneCut { id: l.id, column: at.column, cut: Rc::new(Cut::of(vec![stretch])), end: None, last: at.column, foot: l.flow.end }
                }));
            }
            return;
        }
        let shown = fork.clip.map_or(usize::MAX, |_| end.column);
        for ((column, cut), l) in cuts.into_iter().zip(&fork.lanes) {
            let last = (column + cut.last).min(shown).max(at.column);
            self.last = self.last.max(last);
            self.worst = self.worst.max(cut.worst);
            cut.longer.iter().for_each(|(at, &longer)| heights.lengthen(column + at, longer));
            self.lanes.push(LaneCut { id: l.id, column, cut, end: fork.then.map(|_| end), last, foot: l.flow.end });
        }
        floats.extend(fork.float.map(|to| (to, end)));
    }
    // All the flows cut by themselves in it, those in others too.
    fn placed(&self) -> Vec<PlacedLane> {
        fn under(cut: &Cut, by: usize, placed: &mut Vec<PlacedLane>) {
            for l in &cut.lanes {
                let column = by + l.column;
                on_deep_stack(|| under(&l.cut, column, placed));
                let stretches = l.cut.stretches.iter().map(|s| Stretch { at: s.at.across(column), ..*s }).collect();
                placed.push(PlacedLane { id: l.id, stretches, end: l.end.map(|end| end.across(by)), last: by + l.last, foot: l.foot });
            }
        }
        let mut placed = Vec::new();
        under(self, 0, &mut placed);
        placed
    }
}

// Cuts container `i`'s strip, just laid out — `flow` down it, its last margin with it — into `plan`'s columns, in a content
// box that may be `most` tall (infinitely so where nothing bounds it): what the content comes to in them.
#[cold]
#[inline(never)]
pub(super) fn break_columns(i: usize, n: &Input, plan: ColumnPlan, flow: f64, most: f64, inputs: &[Cell<Input>], children: &[Vec<usize>], boxes: &mut [Box]) -> f64 {
    // ("…user agents must attempt to preserve the table rows unfragmented if … their height is at least twice smaller than both
    // the fragmentainer height and width": CSS Tables 3 §6.1. Firefox keeps every row, and Chrome none)
    let strip = Strip::of(i, plan.width.min(most) / 2.0, inputs, children, boxes);
    let top = n.bt + n.pt;
    let flow = flow.max(top);
    let mut rows: Vec<Row> = Vec::new();
    let mut lanes: Vec<CutLane> = Vec::new();
    // (…which of those each flow is)
    let mut cuts: rustc_hash::FxHashMap<usize, usize> = Default::default();
    let (mut from, mut at, left) = (top, top, Cell::new(0));
    for k in 0..=strip.spanners.len() {
        let spanner = strip.spanners.get(k).copied();
        let to = spanner.map_or(flow.max(strip.flow.end), |s| s[0].max(from));
        let last = spanner.is_none();
        if to > from + EPS || (last && k == 0) || (last && strip.flow.tops.iter().any(|t| (t.0 - from).abs() <= EPS)) {
            let section = Section::of(&strip.flow, from, if last { f64::INFINITY } else { to }, &left);
            let room = (top + most - at).max(0.0);
            // (…"auto" fills the columns one after the other, in a height it has: the content before a spanner is balanced
            // whatever it says, and of no height there is nothing to fill — Chrome's and Firefox's one long column)
            let fills = last && n.breaks & FILL_AUTO != 0;
            let filled = fills && room.is_finite();
            let (height, cut) = if fills {
                // (…a height nothing but a bound gives them no more than the content is long)
                let longest = section.runs(to).map(|(length, _)| length).fold(0.0, f64::max);
                let height = if is_auto(n.height) { room.min(longest) } else { room };
                (height, section.cut_all(height))
            } else {
                section.balanced(plan.count, to, room)
            };
            let foot = cut.stretches.last().map_or(Place { column: 0, y: 0.0 }, |s| s.at.down((section.end - s.from).max(0.0)));
            let row = |stretches| Row { index: rows.len(), at, height, count: cut.last + 1, stretches, foot, spanner: false, filled, first: 0 };
            for PlacedLane { id, stretches, end, last, .. } in cut.placed() {
                cuts.insert(id, lanes.len());
                lanes.push(CutLane { rows: [row(stretches)], end, last });
            }
            let row = row(cut.stretches);
            rows.push(row);
            at += height;
        }
        if let Some([start, end]) = spanner {
            let extent = end - start;
            let top = Place { column: 0, y: 0.0 };
            rows.push(Row { index: rows.len(), at, height: extent, count: 1, stretches: vec![Stretch { from: start, at: top, extent, joined: false, ended: start }], foot: top, spanner: true, filled: false, first: 0 });
            at += extent;
            from = end;
        }
    }
    let mut keys: Vec<(usize, usize, Option<f64>)> = strip.keys.iter().filter_map(|&(key, id, fills)| Some((key, *cuts.get(&id)?, fills))).collect();
    keys.sort_by_key(|k| k.0);
    let used = UsedColumns { plan, rtl: n.from_right(), left: n.bl + n.pl, rows, lanes, keys, lines: strip.lines, spanners: strip.across, raised: strip.raised };
    let course = used.course();
    let highest = course.baseline(&strip.flow, &cuts, used.rows.first(), false);
    let lowest = course.baseline(&strip.flow, &cuts, used.rows.last(), true);
    let b = &mut boxes[i];
    b.first_baseline = b.first_baseline.map(|y| highest.map_or(course.down(y), |highest| highest.min(course.down(y))));
    for y in [&mut b.last_baseline, &mut b.inline_block_baseline] {
        *y = y.map(|y| lowest.map_or(course.down(y), |lowest| lowest.max(course.down(y))));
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
    fn course(&self) -> Course<'_> {
        Course { used: self, rows: &self.rows, waited: None }
    }
    // The flow a box starts, or its content is, where that is one cut by itself — with the margin after a box that goes as far
    // as the longest beside it.
    fn lane(&self, key: usize) -> Option<(usize, Option<f64>)> {
        let at = self.keys.binary_search_by_key(&key, |k| k.0).ok()?;
        let (_, lane, fills) = self.keys[at];
        Some((lane, fills))
    }
    fn waited(&self, record: usize) -> Option<f64> {
        let at = self.raised.binary_search_by_key(&record, |r| r.0).ok()?;
        Some(self.raised[at].1)
    }
    // How far each column is down all of them one after the other in one, `from` where the first is, the spanners between them
    // no part of that.
    fn feet(&self, from: f64) -> Vec<Vec<f64>> {
        let mut before = from;
        let course = self.course();
        self.rows.iter().map(|r| (0..r.count).map(|column| {
            let foot = before;
            if !r.spanner {
                before += course.extent(r, column);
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
        rows.flat_map(|(r, height)| (1..r.count).map(move |k| {
            let x = self.left + self.plan.column_x(k, self.rtl);
            [if self.rtl { x + self.plan.width } else { x - gap }, r.at, gap, height]
        })).collect()
    }
}
// The strip as one flow of it goes through the columns.
#[derive(Clone, Copy)]
struct Course<'a> {
    used: &'a UsedColumns,
    rows: &'a [Row],
    // …for a box that is after a wait, though above where that ends (`UsedColumns::raised`).
    waited: Option<f64>,
}
impl Course<'_> {
    // The row and the stretch in it that show `y` of the strip.
    fn locate(&self, y: f64) -> (usize, usize) {
        let after = self.waited.map_or(y, |waited| waited.max(y));
        let row = self.rows.partition_point(|r| r.stretches[0].from <= after + EPS).max(1) - 1;
        let stretches = &self.rows[row].stretches;
        if self.waited.is_none() {
            return (row, stretches.partition_point(|s| s.ended <= y + EPS).max(1) - 1);
        }
        let mut at = stretches.partition_point(|s| s.from <= after + EPS).max(1) - 1;
        // (…where that broke nothing, no further than any box)
        while at > 0 && !stretches[at].joined && stretches[at].from > y + EPS {
            at -= 1;
        }
        (row, at)
    }
    fn put(&self, (row, stretch): (usize, usize), y: f64) -> (usize, Place) {
        let s = &self.rows[row].stretches[stretch];
        (row, s.place(y))
    }
    // …and how far it moves there, across and down (a spanner across from its own place: `Placing::block`).
    fn shift(&self, y: f64) -> [f64; 2] {
        self.moved(self.put(self.locate(y), y), y)
    }
    fn moved(&self, (row, at): (usize, Place), y: f64) -> [f64; 2] {
        let r = &self.rows[row];
        [self.across(r, at.column), r.at + at.y - y].map(exact)
    }
    fn across(&self, row: &Row, column: usize) -> f64 {
        if row.spanner { 0.0 } else { self.used.plan.column_x(row.first + column, self.used.rtl) }
    }
    fn down(&self, y: f64) -> f64 {
        y + self.shift(y)[1]
    }
    // How far down a column of `row` its content goes: the height of one only flows beside this one are in.
    fn extent(&self, row: &Row, column: usize) -> f64 {
        let first = row.stretches.partition_point(|s| s.at.column < column);
        row.stretches[first..].iter().take_while(|s| s.at.column == column).map(|s| s.extent).reduce(f64::max).unwrap_or(row.height)
    }
    // Where a box that ends at `y` does,
    fn end(&self, y: f64) -> (usize, Place) {
        if self.waited.is_some_and(|waited| y < waited - EPS) {
            return self.put(self.locate(y - 2.0 * EPS), y);
        }
        let row = self.rows.partition_point(|r| r.stretches[0].from < y - EPS).max(1) - 1;
        // (…a spanner's end is no end of anything before it)
        let row = if self.rows[row].spanner { (0..row).rev().find(|&k| !self.rows[k].spanner).unwrap_or(row) } else { row };
        let r = &self.rows[row];
        let at = end_in(&r.stretches, y);
        // (…in the margin a spanner after the row, or a break with it, took)
        let cut = self.rows.get(row + 1).is_some_and(|next| next.stretches[0].from <= y + EPS);
        (row, if cut { Place { y: at.y.min(self.extent(r, at.column)), ..at } } else { at })
    }
    // Whether all of box `rect` is in the column it starts in, one something of one piece makes longer.
    fn holds(&self, rect: [f64; 4]) -> bool {
        let (row, at) = self.put(self.locate(rect[1]), rect[1]);
        let row = &self.rows[row];
        let extent = self.extent(row, at.column);
        extent > row.height + EPS && at.y + rect[3] <= extent + EPS
    }
    // The place `by` above `at` in `row`: in the column before, where that is as far as its top or further.
    fn before(&self, row: usize, at: Place, by: f64) -> Place {
        let (mut at, mut by) = (at, by);
        while by > EPS && by >= at.y - EPS && at.column > 0 {
            by -= at.y;
            at = Place { column: at.column - 1, y: self.extent(&self.rows[row], at.column - 1) };
        }
        at.down(-by)
    }
    // The pieces of a box `[x, y, w, h]` on the strip, one in each column it reaches: to the end of all of them but the last,
    // whatever the break leaves empty there (CSS Fragmentation 3 §5.1), and from the top of all but the first.
    fn pieces(&self, [x, y, w, h]: [f64; 4]) -> Vec<[f64; 4]> {
        let at = self.locate(y);
        let r = &self.rows[at.0];
        // (…one of no height right after a spanner that nothing follows, below that)
        if r.spanner && h == 0.0 && r.height > EPS && y >= r.stretches[0].from + r.height - EPS {
            return vec![[x, r.at + r.height, w, 0.0]];
        }
        let last = self.rows.partition_point(|r| r.stretches[0].from < y + h - EPS).max(at.0 + 1) - 1;
        let content = |rows: std::ops::Range<usize>| rows.rev().find(|&k| !self.rows[k].spanner);
        // (…of one that starts with a spanner or ends with one, one of no height on that side of it, where the content around
        // it breaks: Chrome and Firefox)
        let start = match self.rows[at.0].spanner {
            true if at.0 > 0 && !self.rows[at.0 - 1].spanner => (at.0 - 1, self.rows[at.0 - 1].foot),
            true => (at.0, Place { column: 0, y: 0.0 }),
            false => self.put(at, y),
        };
        if !self.rows[last].spanner {
            return self.between(x, w, start, self.end(y + h));
        }
        // (…and none after it of one of no height right before a spanner)
        if h == 0.0 && r.height > EPS && start.0 < at.0 && y <= r.stretches[0].from + EPS {
            return self.between(x, w, start, start);
        }
        let mut pieces = match content(start.0..last) {
            Some(row) => self.between(x, w, start, (row, self.rows[row].foot)),
            None => self.between(x, w, start, start),
        };
        pieces.push([x, self.rows[last].at + self.rows[last].height, w, 0.0]);
        pieces
    }
    // …of one between two places in the columns, where it goes past the spanners between two rows.
    fn between(&self, x: f64, w: f64, start: (usize, Place), end: (usize, Place)) -> Vec<[f64; 4]> {
        let ((mut row, mut at), end) = (start, if end < start { start } else { end });
        let mut pieces = Vec::new();
        loop {
            let r = &self.rows[row];
            let last = (row, at.column) == (end.0, end.1.column);
            let foot = if last { end.1.y } else if row < end.0 && at.column >= r.foot.column { if at.column == r.foot.column { r.foot.y } else { 0.0 } } else { self.extent(r, at.column) };
            pieces.push([x + self.across(r, at.column), r.at + at.y, w, (foot - at.y).max(0.0)]);
            if last {
                return pieces;
            }
            at = Place { column: at.column + 1, y: 0.0 };
            if row < end.0 && at.column >= r.count {
                let Some(next) = (row + 1..=end.0).find(|&k| !self.rows[k].spanner) else { return pieces };
                (row, at.column) = (next, 0);
            }
        }
    }
    // The baseline of the highest first line of the columns of `row`, or of the `last` one of all, in the container: the first
    // row's is the container's first and the last row's its last (CSS Box Alignment 3 §9.1).
    fn baseline(&self, flow: &Flow, cuts: &rustc_hash::FxHashMap<usize, usize>, row: Option<&Row>, last: bool) -> Option<f64> {
        let row = row.filter(|r| !r.spanner)?;
        let least = if last { f64::max } else { f64::min };
        fn within(course: Course, flow: &Flow, cuts: &rustc_hash::FxHashMap<usize, usize>, at: f64, least: fn(f64, f64) -> f64) -> Option<f64> {
            let own = flow.paragraphs.iter().flat_map(|(lines, _)| lines.iter()).filter_map(|l| {
                let (row, line) = course.put(course.locate(l[0]), l[0]);
                let r = &course.rows[row];
                (r.at == at && !r.spanner).then_some(r.at + line.y + l[2] - l[0])
            });
            let beside = flow.forks.iter().flat_map(|f| &f.lanes).filter_map(|l| {
                let course = cuts.get(&l.id).map_or(course, |&k| Course { rows: &course.used.lanes[k].rows, ..course });
                on_deep_stack(|| within(course, &l.flow, cuts, at, least))
            });
            own.chain(beside).reduce(least)
        }
        within(*self, flow, cuts, row.at, least)
    }
    // The columns an out-of-flow box at `rect` of the strip is in, where the ones its containing block starts in are filled one
    // after the other: that box from `top` to `bottom` of the strip, which is at `end`, it is as far down them from its top —
    // or, `hung`, up from its bottom — as it is from there on the strip, whatever the breaks between left empty, or starts where
    // it is `put`, its static position, in as many more as it needs. (None past the last of balanced ones, which Chrome
    // and Firefox lengthen for it.)
    fn filled_from(&self, [top, bottom]: [f64; 2], end: (usize, Place), rect: [f64; 4], [hung, spans]: [bool; 2], put: Option<(usize, Place)>) -> Option<(Row, f64)> {
        let (at, _) = self.locate(top);
        let row = &self.rows[at];
        if row.spanner || row.height <= EPS {
            return None;
        }
        // (…how far down the row's columns, one under the other, a place is)
        let down = |at: Place| (row.first + at.column) as f64 * row.height + at.y.min(row.height);
        let from = down(self.put(self.locate(top), top).1);
        let put = put.filter(|put| put.0 == at).map(|put| (row.first + put.1.column) as f64 * row.height + put.1.y);
        let to = match put {
            Some(put) => put,
            // (…and one past the end of the box, down from that; one wholly above it, up from its top)
            None if hung && rect[1] + rect[3] > top + EPS || rect[1] >= bottom - EPS => down(if end.0 == at { end.1 } else { row.foot }) + rect[1] - bottom,
            None => from + rect[1] - top,
        };
        // (…as far as its other inset leaves it, where it is as tall as both do)
        let height = if spans && end.0 == at { (down(end.1) - (bottom - rect[1] - rect[3]) - to).max(0.0) } else { rect[3] };
        if !row.filled && (end.0 != at || to < (from / row.height).floor() * row.height - EPS || to + height > (row.first + row.count) as f64 * row.height + EPS) {
            return None;
        }
        let first = ((to + if height > EPS { EPS } else { -EPS }) / row.height).floor().max((from / row.height).floor()).max(0.0);
        let start = rect[1] - (to - first * row.height);
        let count = ((rect[1] + height - start - EPS) / row.height).ceil().clamp(1.0, MOST_COLUMNS as f64) as usize;
        let stretches = (0..count).map(|k| (k, start + k as f64 * row.height)).map(|(k, from)| Stretch { from, at: Place { column: k, y: 0.0 }, extent: row.height, joined: false, ended: from }).collect();
        Some((Row { stretches, count, first: first as usize, ..row.clone() }, height))
    }
    // The place of a box of no height at `y`, which one at a break is before,
    fn locate_end(&self, y: f64) -> (usize, usize) {
        let (row, stretch) = self.locate(y);
        let s = &self.rows[row].stretches[stretch];
        (row, if stretch > 0 && !s.joined && y <= s.from + EPS { stretch - 1 } else { stretch })
    }
    // …what room that has left there,
    fn room_at(&self, y: f64) -> f64 {
        let (row, stretch) = self.locate_end(y);
        let s = &self.rows[row].stretches[stretch];
        s.extent - s.place(y).y
    }
    // …and how far it moves there.
    fn end_shift(&self, y: f64) -> [f64; 2] {
        let (row, stretch) = self.locate_end(y);
        let s = &self.rows[row].stretches[stretch];
        self.moved((row, Place { y: s.place(y).y.min(s.extent), ..s.at }), y)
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
    let (mut stitched, left) = (Vec::new(), Cell::new(MOST_PIECES));
    for (&i, used) in used.iter().rev() {
        let n = inputs[i].get();
        let mut placing = Placing { of: i, frame: frame_of(&n, &boxes[i]), used, lane: None, waited: None, feet: used.feet(0.0), until: f64::INFINITY, left: &left, inputs, children, boxes, strips: Default::default(), stitched: &mut stitched };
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
// Where on the strip a box in pieces was, from where to where, in which flow and after what wait, and the place its end is at.
#[derive(Clone, Copy)]
struct Strips {
    across: [f64; 2],
    end: (usize, Place),
    lane: Option<usize>,
    waited: Option<f64>,
}
struct Placing<'a> {
    of: usize,
    frame: Frame,
    used: &'a UsedColumns,
    // …which flow of it is being placed: one cut by itself, or the strip's own,
    lane: Option<usize>,
    // …and where what it waited for before the box being placed ends, for one above that,
    waited: Option<f64>,
    inputs: &'a [Cell<Input>],
    children: &'a [Vec<usize>],
    boxes: &'a mut [Box],
    // Where on the strip each box in pieces was: what an out-of-flow box placed against
    // it goes by.
    strips: rustc_hash::FxHashMap<usize, Strips>,
    // How far down all the columns, one after the other, each one is (`UsedColumns::feet`), and each box there, by record.
    feet: Vec<Vec<f64>>,
    stitched: &'a mut Vec<(usize, Stitched)>,
    // Where a box around ends that shows nothing past that: what is there stays with its end.
    until: f64,
    // How many more pieces the boxes may be in.
    left: &'a Cell<usize>,
}
impl<'a> Placing<'a> {
    fn course(&self) -> Course<'a> {
        self.course_of(self.lane, self.waited)
    }
    fn course_of(&self, lane: Option<usize>, waited: Option<f64>) -> Course<'a> {
        Course { used: self.used, rows: lane.and_then(|k| self.used.lanes.get(k)).map_or(&self.used.rows, |lane| &lane.rows), waited }
    }
    fn rows(&self) -> &'a [Row] {
        self.course().rows
    }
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
        self.stitched_at(self.course().put(self.course().locate(y), y))
    }
    // …and of a box that ends a column there, or starts at its end.
    fn stitch_end(&self, y: f64) -> f64 {
        let row = self.course().locate_end(y);
        self.stitched_at((row.0, Place { y: y + self.course().end_shift(y)[1] - self.rows()[row.0].at, ..self.course().put(row, y).1 }))
    }
    fn stitched_at(&self, (row, at): (usize, Place)) -> f64 {
        // (…past the columns of a flow around it, each as tall as they are)
        let (feet, r) = (&self.feet[self.rows()[row].index], &self.rows()[row]);
        let column = at.column.min(feet.len() - 1);
        feet[column] + (at.column - column) as f64 * r.height + at.y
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
        let (around, waited) = (self.lane, self.waited);
        // (…and where what is in the flow before a box ends)
        let mut behind = None;
        for &c in &self.children[i] {
            self.lane = self.used.lane(outside(c - self.of)).map(|(lane, _)| lane).or(around);
            let n = self.inputs[c].get();
            // (…a line's boxes with it, and an out-of-flow one's static position)
            self.waited = self.used.waited(c - self.of).or(waited.filter(|_| lines || n.placed_after()));
            let b = &self.boxes[c];
            let own = if n.placed_after() { rel } else { [rel[0] + n.rel_x, rel[1] + n.rel_y] };
            let rect = self.on_strip([b.x, b.y, b.w, b.h], own);
            let middle = rect[1] + rect[3] / 2.0;
            // (…where a break is one of no height with nothing of any in it, after something, ends the column before that)
            let after = !lines && rect[1] > top + EPS;
            let after_break = (after || ended) && self.course().locate_end(rect[1]) != self.course().locate(rect[1]);
            let ends = after_break && self.empty(c, rect[1]);
            if n.placed_after() {
                self.out_of_flow(c, &n, rect, rel, after, behind);
            } else if n.out_of_flow == OOF_LEGEND {
                // (…the container's own is in its border, off the strip)
                if i != self.of {
                    self.whole_at(c, rect, own, rect[1], self.course().shift(rect[1]));
                }
            } else if n.spans() {
                let across = self.used.spanners.iter().find(|s| s.0 == c - self.of).map_or(0.0, |s| self.used.left + s.1 - rect[0]);
                self.whole(c, [across, self.course().shift(rect[1])[1]]);
            } else if lines && n.float_kind == 0 {
                // (…an atomic inline, with its line)
                let line = self.line_at(i, top, middle);
                self.whole_at(c, rect, own, line, self.course().shift(line));
            } else if rect[1] >= self.until - EPS {
                let y = self.until - 2.0 * EPS;
                self.whole_at(c, rect, own, y, self.course().shift(y));
            } else if rigid(&n) {
                let shift = if ends { self.course().end_shift(rect[1]) } else { self.course().shift(rect[1]) };
                self.whole_at(c, rect, own, rect[1], shift);
            } else {
                self.block(c, &n, rect, own, ends, after_break && !ends && self.course().room_at(rect[1]) > EPS && self.led(c, rect[1]));
            }
            if in_flow(&n) && !lines {
                behind = Some((rect[1] + rect[3], n.spans(), self.waited));
            }
        }
        (self.lane, self.waited) = (around, waited);
    }
    // Whether nothing in the flow of box `c`, `y` down the strip, that is shown has a height, itself included — but for one
    // line, which stays with a box right at the end of a column where more would go on in the next.
    fn empty(&self, c: usize, y: f64) -> bool {
        let b = &self.boxes[c];
        (if crate::writing_modes::is_vertical(self.frame.wm) { b.w } else { b.h }) == 0.0 && (clips(&self.inputs[c].get()) || self.one_line(c, y) && self.children[c].iter().all(|&k| self.inputs[k].get().out_of_flow != 0 || self.empty(k, y)))
    }
    fn one_line(&self, c: usize, y: f64) -> bool {
        let Ok(at) = self.used.lines.binary_search_by_key(&(c - self.of), |l| l.0) else { return true };
        let count = self.used.lines[at].1.len();
        count == 0 || count == 1 && self.course().room_at(y) >= -EPS
    }
    // Whether the first box in the flow of box `c`, at its very top, is one of no height, a break after which, `y` down the
    // strip, is in box `c`: not one to be kept together, nor where the column is full already.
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
        // (…one stretched along what is beside it, as far as the longest of that: Chrome)
        let beside = self.used.lane(outside(c - self.of)).and_then(|(lane, fills)| Some((self.used.lanes[lane].end?, fills?))).filter(|_| !self.course().holds(rect)).map(|(end, fills)| {
            let (row, _) = self.course().locate(rect[1]);
            (row, self.course().before(row, end, fills))
        });
        let mut pieces = if ends {
            let [across, down] = self.course().end_shift(rect[1]);
            vec![[rect[0] + across, rect[1] + down, rect[2], rect[3]]]
        } else if led {
            // (…from the end of that column, whose room is some of the height it is given: Chrome and Firefox)
            let content = self.children[c].iter().filter(|&&k| in_flow(&self.inputs[k].get())).map(|&k| {
                let b = &self.boxes[k];
                self.on_strip([b.x, b.y, b.w, b.h], rel)
            }).fold(0.0, |end: f64, [_, y, _, h]| end.max(y + h - rect[1]));
            let spare = if !is_auto(n.height) { rect[3] } else { (rect[3] - content - n.pb - n.bb).max(0.0) };
            let taken = self.course().room_at(rect[1]).min(spare);
            if taken >= rect[3] - EPS {
                let [across, down] = self.course().end_shift(rect[1]);
                vec![[rect[0] + across, rect[1] + down, rect[2], rect[3]]]
            } else {
                self.pieces([rect[0], rect[1] - 2.0 * EPS, rect[2], rect[3] - taken + 2.0 * EPS])
            }
        } else if let Some(end) = beside {
            self.course().between(rect[0], rect[2], self.course().put(self.course().locate(rect[1]), rect[1]), end)
        } else {
            self.pieces(rect)
        };
        // (…one broken right before its end padding and border has no more to go to the end of that column with: Chrome)
        let end = n.pb + n.bb;
        if let [.., before, last] = &mut pieces[..] {
            let inner = rect[1] + rect[3] - end;
            if end > 0.0 && (last[3] - end).abs() <= EPS && self.course().locate_end(inner) != self.course().locate(inner) {
                before[3] -= self.course().room_at(inner).max(0.0);
            }
        }
        let end = beside.unwrap_or_else(|| self.course().end(rect[1] + rect[3]));
        self.strips.insert(c, Strips { across: [rect[1], rect[1] + rect[3]], end, lane: self.lane, waited: self.waited });
        // (…what is in it by itself, where it is — the box in every column that reaches, of no height past its own end)
        let around = self.lane;
        if let Some((lane, _)) = self.used.lane(inside(c - self.of)).filter(|_| !ends) {
            let start = self.course().put(self.course().locate(rect[1]), rect[1]);
            let end = self.course().end(rect[1] + rect[3]);
            let (row, end) = if end < start { start } else { end };
            let r = &self.rows()[row];
            let past = (end.column + 1..=self.used.lanes[lane].last).map(|column| [rect[0] + self.course().across(r, column), r.at, rect[2], 0.0]);
            pieces.extend(past.filter(|_| !clips(n)));
            (self.lane, self.waited) = (Some(lane), None);
        }
        self.lines(c, n, rect[1], rel);
        let was = self.boxes[c];
        let mut b = was;
        // (…a whole one by no more than its shift: a figure taken to the strip and back is out in its last digits)
        let [dx, dy] = self.course().shift(rect[1]);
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
        let pieces = self.kept(pieces);
        if pieces.len() > 1 {
            let pieces = pieces.into_iter().map(|p| self.on_page(p, rel)).collect();
            with_store(|s| s.pieces.insert(c, pieces));
        }
        on_deep_stack(|| self.contents(c, rect[1], rel, ends || led));
        (self.until, self.lane) = (until, around);
    }
    // Where the line around `y` of block `i`, `top` down the strip, starts: `y` itself where it has none.
    fn line_at(&self, i: usize, top: f64, y: f64) -> f64 {
        let Ok(at) = self.used.lines.binary_search_by_key(&(i - self.of), |l| l.0) else { return y };
        let lines = &self.used.lines[at].1;
        let at = lines[..lines.partition_point(|l| top + l[0] <= y + EPS)].last().or(lines.first()).map_or(y, |l| top + l[0]);
        at.min(self.until - 2.0 * EPS)
    }
    // The pieces a box is to keep, or the one around them all where there are too many.
    fn kept(&self, pieces: Vec<[f64; 4]>) -> Vec<[f64; 4]> {
        match self.left.get().checked_sub(pieces.len()) {
            Some(left) => {
                self.left.set(left);
                pieces
            }
            None => vec![union(&pieces)],
        }
    }
    // The pieces of `rect` on the strip, what is past where the content is to stay in the last.
    fn pieces(&self, rect: [f64; 4]) -> Vec<[f64; 4]> {
        let [x, y, w, h] = rect;
        if y + h <= self.until + EPS {
            return self.course().pieces(rect);
        }
        let shown = (self.until - y).max(0.0);
        let mut pieces = if shown > EPS { self.course().pieces([x, y, w, shown]) } else {
            let [dx, dy] = self.course().shift(self.until - 2.0 * EPS);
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
                        let [dx, dy] = crate::writing_modes::physical_vec(self.frame.wm, self.course().shift(self.line_at(i, top, rect[1] + rect[3] / 2.0)));
                        return vec![[at, x + dx, y + dy, w, h]];
                    }
                    self.kept(self.course().pieces(rect)).into_iter().map(|r| {
                        let [x, y, w, h] = self.on_page(r, rel);
                        [at, x, y, w, h]
                    }).collect()
                }).collect();
            }
            for r in p.texts.as_mut().and_then(|t| t.get_mut(i)).into_iter().flatten() {
                // (…its baseline, on the page or — a vertical block's — in the block's frame)
                let baseline = if self.frame.turns() { top + r[5] } else { r[5] - self.frame.origin[1] - rel[1] };
                let [dx, dy] = self.course().shift(self.line_at(i, top, baseline));
                r[3] += dx;
                r[4] += dy;
                r[5] += dy;
            }
        });
    }
    // Out-of-flow box `c`, `rect` on the strip: in the columns with its containing block where that is on it, and otherwise
    // moved with its static position alone.
    fn out_of_flow(&mut self, c: usize, n: &Input, rect: [f64; 4], rel: [f64; 2], after: bool, behind: Option<(f64, bool, Option<f64>)>) {
        // (…at its static position at the end of what it comes `after`, where a break is there)
        let hangs = after && n.static_corner == 0 && is_auto(n.inset_top) && is_auto(n.inset_bottom);
        let place = if hangs { self.course().end_shift(rect[1]) } else { self.course().shift(rect[1]) };
        if !self.placed_in(self.of + 1, n) {
            // (…across with what it comes after, wherever an inset puts it down)
            let inset = !(is_auto(n.inset_top) && is_auto(n.inset_bottom));
            let across = behind.filter(|_| inset).map_or(place[0], |(y, spans, waited)| if spans { 0.0 } else { {
                let course = self.course_of(self.lane, waited);
                course.moved(course.end(y), y)[0]
            } });
            return self.hang(c, n, [across, place[1]]);
        }
        let at = if n.static_corner == STATIC_CORNER_MARKER { rect[1] + rect[3] / 2.0 } else { rect[1] };
        let around = self.strips.get(&(n.cb_index.max(0) as usize)).copied();
        if let Some(Strips { across: around, end, lane, waited }) = around {
            if !hangs {
                self.waited = waited;
            }
            let course = self.course_of(lane, waited);
            // (…of balanced ones, but one at its static position with what it comes after)
            let [from_top, from_bottom] = [n.inset_top, n.inset_bottom].map(|inset| !is_auto(inset));
            let counted = from_top || from_bottom || course.rows[course.locate(around[0]).0].filled;
            let put = (!from_top && !from_bottom && n.static_corner == 0).then(|| {
                let own = self.course();
                own.put(if hangs { own.locate_end(rect[1]) } else { own.locate(rect[1]) }, rect[1])
            });
            let spans = from_top && from_bottom && is_auto(n.height);
            if let Some((filled, height)) = course.filled_from(around, end, rect, [from_bottom && !from_top, spans], put).filter(|_| counted) {
                let rect = [rect[0], rect[1], rect[2], height];
                let (inputs, children) = (self.inputs, self.children);
                let (index, foot) = (filled.index, (filled.first - course.rows[course.locate(around[0]).0].first) as f64 * filled.height);
                let mut feet = self.feet.clone();
                feet[index] = (0..filled.count).map(|k| self.feet[index][0] + foot + k as f64 * filled.height).collect();
                let used = UsedColumns { rows: vec![filled], lanes: Vec::new(), keys: Vec::new(), lines: Vec::new(), spanners: Vec::new(), raised: Vec::new(), ..*self.used };
                let mut placing = Placing { of: self.of, frame: self.frame, used: &used, lane: None, waited: None, feet, until: self.until, left: self.left, inputs, children, boxes: &mut *self.boxes, strips: std::mem::take(&mut self.strips), stitched: &mut *self.stitched };
                if rigid(n) { placing.whole_at(c, rect, rel, rect[1], placing.course().shift(rect[1])) } else { placing.block(c, n, rect, rel, false, false) }
                self.strips = placing.strips;
                return;
            }
        }
        let around = around.map(|around| around.across);
        // (…but whole at the end of the box it is placed in, right before a spanner)
        let beside = around.is_some_and(|[_, bottom]| rect[1] >= bottom - EPS && self.rows().iter().any(|r| r.spanner && r.stretches[0].from >= rect[1] - EPS && r.stretches[0].from < rect[1] + rect[3] - EPS));
        if !rigid(n) && !beside && self.course().pieces(rect).len() > 1 {
            return self.block(c, n, rect, rel, false, false);
        }
        // (…and one that reaches out of that box from the column of the edge it does over: balanced columns are as long as it
        // needs in Chrome and Firefox)
        let at = around.map_or(at, |[top, bottom]| at.min(bottom - 2.0 * EPS).max(top));
        self.whole_at(c, rect, rel, at, if hangs { place } else { self.course().shift(at) });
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
                self.out_of_flow(k, &n, self.on_strip([b.x, b.y, b.w, b.h], [0.0; 2]), [0.0; 2], false, None);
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

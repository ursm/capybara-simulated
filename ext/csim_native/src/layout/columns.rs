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
use std::borrow::Cow;
use std::rc::Rc;

// What the walk says of a box's breaks (`Input::breaks`): a forced break before or after it, one to avoid there, or inside;
// that it is a SPANNER — a `column-span: all` box in the formatting context of a multicol container; of a container, that its
// columns are filled one after the other (`column-fill: auto`); and that each piece of it has all its edges
// (`box-decoration-break: clone`).
pub(crate) const BREAK_BEFORE: u8 = 1;
pub(crate) const BREAK_AFTER: u8 = 2;
pub(crate) const AVOID_BEFORE: u8 = 4;
pub(crate) const AVOID_AFTER: u8 = 8;
pub(crate) const AVOID_INSIDE: u8 = 16;
pub(crate) const SPANNER: u8 = 32;
pub(crate) const FILL_AUTO: u8 = 64;
pub(crate) const CLONED: u8 = 128;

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
// The most containers one in the columns of another is in, to be cut with those: one further in is of one piece. And the most
// stretches a strip with any such in it is cut into, however many heights are tried — each of the columns around one asks for
// several of its own, and those of the ones in it: past that, the ones there are of one piece too.
const MOST_NESTED: usize = 8;
const NESTED_WORK: usize = 1 << 16;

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
        let fit = |width: f64| ((units(room) + units(gap)) / (units(width) + units(gap)).max(1.0)).floor().max(1.0);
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
    // What it was cut by: how far down the content goes, its last margin with it, and how tall the content box may be.
    flow: f64,
    most: f64,
    // The containers in its columns that one of them ends in, by record counted from its own, as they are cut there: what
    // stands for the columns each was cut into by itself. Of such a one, `broken`, the rows are where the columns around
    // put them, and so is everything in them, the content box going so much further than the last in the column that ends in.
    nested: Vec<(usize, UsedColumns)>,
    broken: Option<f64>,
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
    // …and the boxes whose edges each column they are in repeats.
    cloned: Vec<(usize, Cloned)>,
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
// up beside that starts. One that waits goes on `to` where what it has itself before that ends: INFINITY for one that doesn't.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stretch {
    from: f64,
    at: Place,
    extent: f64,
    joined: bool,
    ended: f64,
    to: f64,
}
impl Stretch {
    // Where `y` of the strip is, in its column. (…by how far on it is: added to a place first, one of no end would be at none)
    fn place(&self, y: f64) -> Place {
        self.at.down(y - self.from)
    }
    // …and where on it the column ends, whatever the break in that left empty.
    fn full(&self) -> f64 {
        self.from + (self.extent - self.at.y).max(0.0)
    }
}
// One row of columns, or one spanner, down the container.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    // Which of the container's it is, where it starts, down and across, how tall it is, and how many columns there are in it.
    index: usize,
    at: f64,
    across: f64,
    height: f64,
    count: usize,
    stretches: Vec<Stretch>,
    // …where what is in it ends, the last margin before a spanner no part of that — nothing is in a spanner's,
    foot: Place,
    spanner: bool,
    // Whether it is a spanner right after another with the edge of a box between the two.
    parted: bool,
    // Whether its columns are filled one after the other to a height they are given, and not balanced.
    filled: bool,
}
// A flow's `stretches`, each with which of `rows` it is in, as those rows of it: one that nothing of it is in has it start where
// it goes on, in a further one.
fn in_rows(rows: &[Row], stretches: Vec<(usize, Stretch)>) -> Vec<Row> {
    let mut stretches = stretches.into_iter().peekable();
    let mut rows: Vec<Row> = rows.iter().map(|row| Row { stretches: std::iter::from_fn(|| stretches.next_if(|s| s.0 == row.index)).map(|s| s.1).collect(), ..row.clone() }).collect();
    let mut next = f64::INFINITY;
    for row in rows.iter_mut().rev() {
        if row.stretches.is_empty() {
            row.stretches.push(Stretch { from: next, at: Place { column: 0, y: 0.0 }, extent: row.height, joined: false, ended: next, to: f64::INFINITY });
        }
        next = row.stretches[0].from;
    }
    rows
}
// A flow cut by itself: the rows it is in, of its own stretches, how far the ones side by side with it go, for a box that is
// as tall as the longest, and the last column anything in it is in — each with the row, by index.
#[derive(Clone, Debug, PartialEq)]
struct CutLane {
    rows: Vec<Row>,
    end: Option<(usize, Place)>,
    last: (usize, usize),
}
fn outside(record: usize) -> usize {
    2 * record
}
fn inside(record: usize) -> usize {
    2 * record + 1
}
struct Store {
    used: std::collections::BTreeMap<usize, UsedColumns>,
    // (…a line list for every block on a strip that is being laid out)
    lines: std::collections::BTreeMap<usize, Rc<[Line]>>,
    pieces: std::collections::BTreeMap<usize, Vec<[f64; 4]>>,
    gaps: std::collections::BTreeMap<usize, Vec<[f64; 4]>>,
}
impl Store {
    fn new() -> Store {
        Store { used: Default::default(), lines: Default::default(), pieces: Default::default(), gaps: Default::default() }
    }
}
thread_local! {
    static STORE: std::cell::RefCell<Option<Store>> = const { std::cell::RefCell::new(None) };
    // The width of the container the strip being laid out is in, which a spanner on it takes (NaN in a formatting context
    // of its own there) and the tallest its columns get, and None off any strip.
    static STRIP: Cell<Option<(f64, f64)>> = const { Cell::new(None) };
}
pub(super) struct ColumnStore(Option<Store>);
impl ColumnStore {
    pub(super) fn install() -> Self {
        ColumnStore(STORE.with(|s| s.borrow_mut().replace(Store::new())))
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
        1 + self.rows.len() + self.lanes.iter().map(|l| l.rows.len()).sum::<usize>() + self.lines.iter().map(|(_, l)| l.len()).sum::<usize>() + self.nested.iter().map(|(_, used)| used.rows()).sum::<usize>()
    }
}

// How many strips are being laid out, on any thread: the gate in front of the thread's own, as `LINE_CLAMP_PASSES` is.
static STRIPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn strip() -> Option<(f64, f64)> {
    if STRIPS.load(std::sync::atomic::Ordering::Relaxed) == 0 { None } else { STRIP.get() }
}
pub(super) fn on_strip() -> bool {
    strip().is_some()
}
// The width a spanner takes here, NaN where none does: one more condition a layout is asked under (`Asked`).
pub(super) fn spanner_room() -> f64 {
    strip().map_or(f64::NAN, |(room, _)| room)
}
// …and the tallest a column is here, INFINITY where nothing bounds it: another such condition.
pub(super) fn column_bound() -> f64 {
    strip().map_or(f64::INFINITY, |(_, most)| most)
}
// The strip while box `n` is measured: a container's own, no spanner's in a formatting context of its own on one, and what
// it was before when the measure ends.
pub(super) struct StripScope(Option<(Option<(f64, f64)>, bool)>);
impl StripScope {
    pub(super) fn enter(n: &Input, plan: Option<&ColumnPlan>) -> Self {
        use std::sync::atomic::Ordering;
        if let Some(plan) = plan {
            STRIPS.fetch_add(1, Ordering::Relaxed);
            return StripScope(Some((STRIP.replace(Some((plan.room, n.most_content_h()))), true)));
        }
        match strip() {
            Some((_, most)) if n.starts_bfc || !matches!(n.display, DISPLAY_BLOCK | DISPLAY_TEXT_BLOCK) => StripScope(Some((STRIP.replace(Some((f64::NAN, most))), false))),
            _ => StripScope(None),
        }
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

// A box with all its edges in each column it is in (CSS Fragmentation 3 §5.4 `box-decoration-break: clone`): from where to where
// it goes on the strip, and how much of that its edges at either end are — and whether that length has the ones at the breaks in it
// too, that of a `border-box` height does.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cloned {
    range: [f64; 2],
    edges: [f64; 2],
    counted: bool,
    // Where what comes before it ends, which a negative margin takes it up over: that is broken as it is, whatever is over it.
    clear: f64,
    // Whether it is the box being placed itself, whose edges are in its pieces and not around them.
    placed: bool,
    // Whether no break makes it longer: to what is in a box of a given height, and goes on beside that.
    given: bool,
}
// …the boxes in the way of a flow, the ones around another before it: at a break on the strip, the edges of all that are open there
// end the column before it and start the one after.
#[derive(Clone, Debug, Default, PartialEq)]
struct Clones(Vec<Cloned>);
impl Clones {
    // The ones open at a break at `y`, the innermost first: but one that the column has come to the end of, below the edges of
    // what overflows it.
    fn at(&self, y: f64) -> impl Iterator<Item = &Cloned> {
        let (mut end, mut reach) = (y, y);
        self.0.iter().rev().filter(move |c| {
            let [top, bottom] = c.range;
            let open = top < y - EPS && c.clear <= y + EPS && y < bottom - EPS && (end < bottom - EPS || reach <= bottom + EPS);
            if open {
                (end, reach) = (end + c.edges[1].min(bottom - y), reach.max(bottom));
            }
            open
        })
    }
    // The ones that go on after a column broken at `y` that is `full` further down: a box whose given length ends in that has
    // ended, whatever of its content comes after it.
    fn after(&self, y: f64, full: f64) -> Cow<'_, Clones> {
        let mut room = full;
        let ended = |c: &Cloned| {
            let open = c.range[0] < y - EPS && c.clear <= y + EPS;
            let ended = open && c.given && c.range[1] <= room + EPS;
            if open && !ended {
                room -= c.edges[1];
            }
            ended
        };
        let ended: Vec<bool> = self.0.iter().map(ended).collect();
        if !ended.contains(&true) {
            return Cow::Borrowed(self);
        }
        Cow::Owned(Clones(self.0.iter().zip(ended).filter(|c| !c.1).map(|c| *c.0).collect()))
    }
    // How far down a column what goes on at `y` of the strip is,
    fn head(&self, y: f64) -> f64 {
        self.at(y).filter(|c| !c.placed).map(|c| c.edges[0]).sum()
    }
    // …and how much room what ends one there needs after it: what is left of the edges, right in those of a box.
    fn foot(&self, y: f64) -> f64 {
        self.at(y).filter(|c| !c.placed && y > c.clear + EPS).map(|c| c.edges[1].min(c.range[1] - y)).sum()
    }
    // The least a column that starts at `from` holds, a pixel past the edges the boxes there start with — and those they end with
    // where that is all that is left of them.
    fn least(&self, from: f64) -> f64 {
        let inside = self.0.iter().fold(from, |at, c| if c.range[0] >= from - EPS && c.range[0] <= at + EPS { at.max(c.range[0] + c.edges[0]) } else { at });
        self.0.iter().rev().fold(inside + 1.0, |at, c| if at > c.range[0] && at < c.range[1] && at >= c.range[1] - c.edges[1] - EPS { c.range[1] } else { at })
    }
    // Where on the strip what is broken at `y` goes on: past the edges of the break where they are part of its length.
    fn resume(&self, y: f64) -> f64 {
        self.at(y).filter(|c| c.counted).map(|c| (y + c.edges[0] + c.edges[1]).min(c.range[1] - c.edges[1].max(2.0 * EPS))).fold(y, f64::max)
    }
    // How far down the strip a column that has room from `from` to `end` of it goes.
    fn limit(&self, from: f64, end: f64) -> f64 {
        self.0.iter().fold(end, |limit, c| {
            let (top, bottom) = (c.range[0].max(c.clear), c.range[1]);
            if limit > top + EPS && limit < bottom - EPS { (limit - c.edges[1]).max(top).max(from) } else { limit }
        })
    }
}

// …`Clones::after` of ones that may be some already.
fn then(clones: Cow<'_, Clones>, y: f64, full: f64) -> Cow<'_, Clones> {
    match clones {
        Cow::Borrowed(clones) => clones.after(y, full),
        Cow::Owned(clones) => Cow::Owned(clones.after(y, full).into_owned()),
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
    // …and the last one that is all read does.
    passed: f64,
    // How far down it has waited for what is beside it, which what comes after is after though a negative margin takes it up
    // beside that (`Strip::raised`) — but where nothing of it broke, that is no further down: the boxes of one piece and the tops
    // above it, each with how far that is.
    waited: f64,
    raised: Vec<([f64; 2], f64)>,
    raised_tops: Vec<[f64; 2]>,
    // The boxes in it, and around it, whose edges each column repeats.
    clones: Clones,
    // The boxes in it that are as tall as what is in them up to a `max-height`: by record, where each starts and ends, and the
    // most it may come to (`Strip::past_bounds`).
    bounded: Vec<(usize, [f64; 2], f64)>,
    // The out-of-flow boxes in it that are placed against a box on the strip, which balanced columns are long enough for.
    hung: Vec<Hung>,
    // The multi-column container it is the content of, if it is one's: which of the strip's, and whether that has more columns
    // than it asks for, the ones past those in a further row (`Strip::nest`).
    nest: Option<(usize, bool)>,
}
// An out-of-flow box: `from` where on the strip it is placed, where it ends, as far down from that as it is, and how many spanners
// are before it.
#[derive(Clone, Copy)]
struct Hung {
    from: f64,
    end: f64,
    row: usize,
}
// Where flows go on side by side, each broken by itself (CSS Fragmentation 3 §4.4 "parallel fragmentation flows"): the
// items of a flex line or a grid row, the cells of a table row; a float, and the content of a box of a height that is not its
// content's, beside what follows it.
struct Fork {
    // Where they part, and where the column starts that one of them has no room to start before the end of: with what is of one
    // piece with it above.
    top: f64,
    push: f64,
    // Where what follows waits for all of them to end, and how far down that is at the least and at the most; none where it goes
    // on beside.
    then: Option<f64>,
    given: Option<Given>,
    least: f64,
    most: f64,
    // Where a float ends, its margin with it,
    float: Option<f64>,
    // the end of a box that shows nothing past it,
    clip: Option<f64>,
    // how far down anything in it reaches, and whether a break is forced there.
    reach: f64,
    forces: bool,
    // How far down the flow had waited before it (`Flow::waited`), and how many spanners it comes after.
    waited: f64,
    row: usize,
    // Whether one that starts further down than they part goes to the next column by itself: an item in the middle or at the
    // end of a flex line, but not one in its grid area, which takes all of the row there (Chrome and Firefox).
    loose: bool,
    lanes: Vec<Lane>,
}
// What a box takes in columns with no end before the first break forced in it, where that is not the least it is tall (Chrome):
// one of a `height` of its own all of that, a row of a table or a grid all it comes to, and one its `max-height` ends what is in
// it there.
#[derive(Clone, Copy, PartialEq)]
enum Given {
    Height,
    Row,
    Most,
}
struct Lane {
    id: usize,
    // Where the first box in it starts, and the last ends, its margin with it: none that ends what follows.
    from: f64,
    bottom: Option<f64>,
    flow: Flow,
}
// A box no column end goes through: replaced, scrolling or clipping, of contained size, or laid out across the strip (CSS
// Fragmentation 3 §4.1 "monolithic"; Chrome and Firefox take a box of `overflow: hidden` for one).
fn rigid(n: &Input) -> bool {
    n.replaced || n.form_control || n.is_button || n.scroll_container() || !is_auto(n.contain_size[1]) || n.orthogonal || n.line_clamp > 0
}
// Whether nothing past the end of a box is shown.
fn clips(n: &Input) -> bool {
    n.clip & CLIP_Y != 0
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
        !self.forced.is_empty() || self.forks.iter().any(|f| f.forces) || self.nest.is_some_and(|(_, wraps)| wraps)
    }
    // Whether a box asks for no break at `at`.
    fn avoids(&self, at: f64) -> bool {
        self.avoided[0].reach(at, -2.0 * EPS) > at + EPS || self.avoided[1].reach(at, EPS) >= at - EPS
    }
}
type Capped = rustc_hash::FxHashSet<usize>;
// The strip of container `of` as it is read: the flow it is at, and what is known of all of them by record.
struct Strip<'a> {
    of: usize,
    n: Input,
    asked: Asked,
    // The containers on it that a column of this one may end in, by record, and how many this one is in itself: none may be
    // in another where that is too many, or cutting them takes too long (`NESTED_WORK`).
    nests: Vec<(usize, Strip<'a>)>,
    depth: usize,
    // The boxes the breaks took past their `max-height` when it was cut before,
    capped: &'a Capped,
    // and the ones on it that come before or after a forced break, by record: none known until one asks.
    forcing: std::cell::OnceCell<Vec<usize>>,
    inputs: &'a [Cell<Input>],
    children: &'a [Vec<usize>],
    boxes: &'a [Box],
    flow: Flow,
    lines: Vec<(usize, Rc<[Line]>)>,
    // The flows beside another so far, and which each box starts, or has its content in: with the margin after it, one that is
    // as tall as the longest beside it.
    lanes: usize,
    keys: Vec<(usize, usize, Option<f64>)>,
    // The spanners, and where each is across the content box.
    spanners: Vec<Spanner>,
    across: Vec<(usize, f64)>,
    // The boxes above where the flow they are in last waited to before them, by record, and where that is.
    raised: Vec<(usize, f64)>,
    // …and how far the flows around that one had waited.
    above: f64,
    // The out-of-flow boxes that are in the columns around this one's container, and not in its own: the box each is in, itself, and
    // where on the strip that box is.
    beyond: Vec<(usize, usize, f64)>,
    // The boxes whose edges each column they are in repeats, by record.
    cloned: Vec<(usize, Cloned)>,
    // The tallest a table's row is that asks for no break in it.
    whole_row: f64,
}
// A spanner with its margins, `range`, and the one after it; whether it follows something in a box of the container's, not in the
// container itself; whether the edge of a box is between it and what comes before it there; whether a break is forced before and after it; and the flow it is, where a column around its container may
// end in it.
struct Spanner {
    range: [f64; 2],
    margin: f64,
    follows: bool,
    parted: bool,
    forced: [bool; 2],
    lane: Option<Lane>,
}
// What a strip is to be cut by: the columns, how far down the content goes, its last margin with it, and how tall the content
// box may be.
#[derive(Clone, Copy)]
struct Asked {
    plan: ColumnPlan,
    flow: f64,
    most: f64,
}
// The last box or row of a flow so far: where it ended, and what it says of a break after it.
type Before = Option<(f64, u8)>;
impl<'a> Strip<'a> {
    fn of(i: usize, asked: Asked, depth: usize, capped: &'a Capped, inputs: &'a [Cell<Input>], children: &'a [Vec<usize>], boxes: &'a [Box]) -> Strip<'a> {
        // ("…user agents must attempt to preserve the table rows unfragmented if … their height is at least twice smaller than
        // both the fragmentainer height and width": CSS Tables 3 §6.1. Firefox keeps every row, and Chrome none)
        let whole_row = asked.plan.width.min(asked.most) / 2.0;
        let n = inputs[i].get();
        let mut strip = Strip { of: i, n, asked, nests: Vec::new(), depth, capped, forcing: Default::default(), inputs, children, boxes, flow: Flow::default(), lines: Vec::new(), lanes: 0, keys: Vec::new(), spanners: Vec::new(), across: Vec::new(), raised: Vec::new(), above: f64::NEG_INFINITY, beyond: Vec::new(), cloned: Vec::new(), whole_row };
        (strip.flow.start, strip.flow.waited) = (strip.top(), f64::NEG_INFINITY);
        strip.contents(i, 0.0, Some(strip.flow.start));
        strip.flow = std::mem::take(&mut strip.flow).done();
        strip.lines.sort_by_key(|l| l.0);
        strip.raised.sort_by_key(|r| r.0);
        strip.cloned.sort_by_key(|c| c.0);
        strip
    }
    // Where the content box starts.
    fn top(&self) -> f64 {
        self.n.bt + self.n.pt
    }
    // The least its content box is tall, whatever is in it.
    fn least(&self) -> f64 {
        if is_auto(self.n.min_h) { 0.0 } else { (self.n.border_height(self.n.min_h) - self.n.edges_y()).max(0.0) }
    }
    // The flow of what `read` reads, beside the one it is at.
    fn aside(&mut self, from: f64, read: impl FnOnce(&mut Self)) -> Lane {
        let above = self.above;
        self.above = above.max(self.flow.waited);
        let around = std::mem::take(&mut self.flow);
        (self.flow.start, self.flow.end, self.flow.passed, self.flow.waited) = (from, from, from, f64::NEG_INFINITY);
        // (…what is in a box goes on where it was broken, whatever that does to the length of the box)
        self.flow.clones.0.extend(around.clones.0.iter().filter(|c| c.range[1] > from).map(|c| Cloned { counted: false, ..*c }));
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
        let [least, most] = [fork.least, fork.most].map(|down| (down - (top - fork.top)).max(0.0));
        let waited = self.flow.waited;
        self.flow.waited = fork.then.map_or(waited, |then| then.max(waited));
        self.flow.forks.push(Fork { top, push, least, most, reach, forces, waited, row: self.spanners.len(), ..fork });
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
            // (…one of no height with nothing in it is none, wherever a margin leaves it, but one below a float or a formatting
            // context, whose margins do not collapse through it: Chrome and Firefox)
            let nothing = n.display == DISPLAY_BLOCK && kn.clear == 0 && !kn.starts_bfc && self.boxes[k].h == 0.0 && self.children[k].is_empty();
            kn.out_of_flow == 0 && kn.display != DISPLAY_TABLE_COLUMN && (n.starts_bfc || kn.float_kind == 0 && !nothing)
        });
        let ends = kids.map(|&k| {
            let end = self.boxes[k].y + self.boxes[k].h;
            [end + if n.display == DISPLAY_BLOCK { self.trailing(k) } else { Input::m(self.inputs[k].get().mb) }, end]
        });
        let lines = if n.display == DISPLAY_TEXT_BLOCK { lines_of(c).last().map(|l| [l[1]; 2]) } else { None };
        ends.chain(lines).reduce(|a, b| [a[0].max(b[0]), a[1].max(b[1])])
    }
    // The least and the most the border box of `c`, which is as tall as what is in it, may come to: its `min-height` and its
    // `max-height`, or that `min-height` over it.
    fn height_range(&self, c: usize, n: &Input) -> [f64; 2] {
        let [least, most] = n.height_bounds(self.boxes[c].h);
        let least = if is_auto(least) { 0.0 } else { least }.max(n.least_height());
        [least, if is_auto(most) || n.content_height_bound(1) { f64::INFINITY } else { most.max(least) }]
    }
    // Whether a break is forced anywhere in box `c`, between two of the boxes in it.
    fn forces_in(&self, c: usize) -> bool {
        let last = |c: usize| std::iter::successors(Some(c), |&c| self.children[c].iter().copied().max()).last().unwrap_or(c);
        let forcing = self.forcing.get_or_init(|| {
            let mut forcing: Vec<usize> = (self.of..=last(self.of)).flat_map(|k| self.forced_beside(k)).flatten().collect();
            forcing.sort_unstable();
            forcing
        });
        // (…the records of what is in it are the ones after its own, to the last)
        forcing.get(forcing.partition_point(|&k| k <= c)).is_some_and(|&k| k <= last(c))
    }
    // The box that the break box `k` forces before it is before, and the one that the break after it is after: that box, or the
    // furthest around it that it is the first, or the last, in (CSS Fragmentation 3 §3.1: "propagated") — none where the two on
    // each side of it are one beside the other, or one a negative margin takes up over the other.
    fn forced_beside(&self, k: usize) -> [Option<usize>; 2] {
        let breaks = self.inputs[k].get().breaks;
        let flows = |k: &&usize| in_flow(&self.inputs[**k].get());
        let around = |k: usize| usize::try_from(self.inputs[k].get().parent).ok().filter(|_| k > self.of);
        let outermost = |end: &dyn Fn(&[usize]) -> Option<usize>| std::iter::successors(Some(k), |&k| around(k).filter(|&i| end(&self.children[i]) == Some(k))).last();
        let before = (breaks & BREAK_BEFORE != 0).then(|| outermost(&|kids| kids.iter().find(flows).copied())).flatten();
        let after = (breaks & BREAK_AFTER != 0).then(|| outermost(&|kids| kids.iter().rfind(flows).copied())).flatten();
        // (…the ones before it and after it, found at once where they are in the order they are written in)
        let beside = |k: usize| {
            let kids = around(k).map_or(&[][..], |i| &self.children[i]);
            let at = kids.binary_search(&k).ok().or_else(|| kids.iter().position(|&b| b == k));
            at.map_or((&[][..], &[][..]), |at| (&kids[..at], &kids[at + 1..]))
        };
        let follows = |a: usize, b: usize| self.boxes[a].y + self.boxes[a].h <= self.boxes[b].y + EPS;
        [
            before.filter(|&k| beside(k).0.iter().rfind(flows).is_none_or(|&b| follows(b, k))),
            after.filter(|&k| beside(k).1.iter().find(flows).is_none_or(|&b| follows(k, b))),
        ]
    }
    // The boxes that the breaks took past their `max-height` in the columns it was cut into, `used`: what is in one goes on
    // beside it then, which ends there (`apart`).
    fn past_bounds(&self, used: &UsedColumns, past: &mut Vec<usize>) {
        fn within(course: Course, flow: &Flow, cuts: &rustc_hash::FxHashMap<usize, usize>, past: &mut Vec<usize>) {
            past.extend(flow.bounded.iter().filter(|&&(_, ends, most)| course.length(ends) > most + EPS).map(|b| b.0));
            for lane in flow.forks.iter().flat_map(|f| &f.lanes) {
                let course = cuts.get(&lane.id).map_or(course, |&k| Course { rows: &course.used.lanes[k].rows, ..course });
                on_deep_stack(|| within(course, &lane.flow, cuts, past));
            }
        }
        let cuts = self.keys.iter().filter_map(|&(key, id, _)| Some((id, used.lane(key)?.0))).collect();
        within(used.course(), &self.flow, &cuts, past);
        for lane in self.spanners.iter().filter_map(|s| s.lane.as_ref()) {
            if let Some(&k) = cuts.get(&lane.id) {
                within(Course { rows: &used.lanes[k].rows, ..used.course() }, &lane.flow, &cuts, past);
            }
        }
        for (record, used) in &used.nested {
            if let Some((_, strip)) = self.nests.iter().find(|(of, _)| of == record) {
                on_deep_stack(|| strip.past_bounds(used, past));
            }
        }
    }
    // Box `c`, its border edge `top` down the strip — `glue` where the box around it starts, if nothing in that comes before
    // it: no break goes between the two.
    fn block(&mut self, c: usize, top: f64, glue: Option<f64>) {
        let n = self.inputs[c].get();
        let bottom = top + self.boxes[c].h;
        self.raise(c, top);
        self.flow.end = self.flow.end.max(bottom);
        // (…but one a spanner is in, which goes on in the columns after that)
        let edges = [n.bt + n.pt, n.pb + n.bb];
        let clones = n.breaks & CLONED != 0 && edges != [0.0; 2] && !rigid(&n) && spanned(c, self.inputs, self.children, self.boxes).1 == f64::NEG_INFINITY;
        if clones {
            let cloned = Cloned { range: [top, bottom], edges, counted: false, clear: self.flow.passed, placed: false, given: false };
            self.flow.clones.0.push(cloned);
            self.cloned.push((c - self.of, cloned));
        }
        if n.multicol() && self.nest(c, &n, top, glue) {
            return;
        }
        if rigid(&n) || n.multicol() {
            return self.flow.solid(glue.unwrap_or(top), bottom);
        }
        let (inner_top, inner_bottom) = (top + n.bt + n.pt, bottom - n.bb - n.pb);
        // (A box a spanner is in is cut with what is around it, in the rows that makes, and a table's height is its rows' and
        // the spacing around them: the height of neither is one to go on beside.)
        let rows = matches!(n.display, DISPLAY_TABLE | DISPLAY_TABLE_ROW_GROUP);
        let natural = self.natural(c, &n).filter(|_| !rows && spanned(c, self.inputs, self.children, self.boxes).1 == f64::NEG_INFINITY);
        let height = !n.height_is_floor && n.display != DISPLAY_TABLE_ROW && (n.border_height(n.height) - self.boxes[c].h).abs() <= EPS;
        let capped = natural.is_some_and(|[_, end]| top + end > inner_bottom + EPS);
        let given = if height { Some(Given::Height) } else { capped.then_some(Given::Most) };
        // (…nor is that of one whose content the breaks take past its `max-height`, or that a negative margin takes above where
        // the flow starts, which knows of no break there)
        let range = natural.filter(|_| given.is_none() && n.display != DISPLAY_TABLE_ROW).map(|_| self.height_range(c, &n));
        let grown = range.filter(|_| self.capped.contains(&c) || top < self.flow.start - EPS && self.forces_in(c));
        if let Some([_, most]) = range.filter(|range| grown.is_none() && range[1].is_finite()) {
            self.flow.bounded.push((c, [top, bottom], most));
        }
        let ends = |&end: &f64| given.is_some() || grown.is_some() || end < inner_bottom - EPS;
        let beside = natural.map(|[end, _]| top + if grown.is_some() { end.min(inner_bottom - top) } else { end }).filter(ends);
        if clones && n.border_box && !rows && (beside.is_some() || natural.is_none()) {
            if let Some(cloned) = self.flow.clones.0.last_mut() {
                cloned.counted = [n.height, n.min_h, n.max_h].iter().any(|h| (h - self.boxes[c].h).abs() <= EPS);
            }
        }
        if let Some(natural) = beside {
            return self.apart(c, &n, [top, inner_top, inner_bottom, bottom], glue, natural, given, grown);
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
        self.end_edges(c, top, [inner_bottom, bottom], known);
        let flow = &mut self.flow;
        if n.breaks & AVOID_INSIDE != 0 && reach > top {
            flow.avoid_in.push([top, reach]);
            // (…the last margin in one is at no break after it)
            if inner_bottom == bottom && flow.margins[known[1]..].last().is_some_and(|m| (m[1] - bottom).abs() <= EPS) {
                flow.margins.pop();
            }
        }
        // (…what comes after a box with a wait in it after all of that)
        if flow.waited > waited {
            flow.waited = flow.waited.max(bottom);
        }
    }
    // The last border and padding of box `c`, `top` down the strip, from `inner_bottom` to `bottom`: they go with what comes last
    // in it, of what the flow has had to say since `known`.
    fn end_edges(&mut self, c: usize, top: f64, [mut inner_bottom, bottom]: [f64; 2], known: [usize; 8]) {
        if inner_bottom >= bottom {
            return;
        }
        let (flow, edge) = (&mut self.flow, inner_bottom);
        // (…with the margin before it: no break is between that and the edge either, but one before the two drops it)
        if let Some(&[ended, _]) = flow.margins[known[1]..].last().filter(|m| (m[1] - inner_bottom).abs() <= EPS) {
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
    // Box `c`, one whose height is not what its content comes to, which ends `natural`: the two go on side by side, and what
    // follows the box waits for the height it is `given` alone — or for the content too, where that is only the least it is,
    // or, `grown` by the breaks in it, between the two it may come to.
    #[allow(clippy::too_many_arguments)]
    fn apart(&mut self, c: usize, n: &Input, [top, inner_top, inner_bottom, bottom]: [f64; 4], glue: Option<f64>, natural: f64, given: Option<Given>, grown: Option<[f64; 2]>) {
        let push = glue.unwrap_or(top);
        let mut lane = self.aside(top, |s| {
            s.flow.clones.0.iter_mut().for_each(|c| c.given |= given.is_some());
            if let Some(edge) = on_deep_stack(|| s.contents(c, top, Some(top))) {
                s.flow.solid(edge, inner_top.min(bottom));
            }
            // (…one that is as tall as its content, but for where the breaks take that)
            if grown.is_some() && natural >= inner_bottom - EPS {
                s.end_edges(c, top, [inner_bottom, bottom], [0; 8]);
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
        lane.bottom = given.is_none().then_some(natural);
        self.keys.push((inside(c - self.of), lane.id, None));
        self.flow.solid(push, inner_top.min(bottom));
        self.flow.solid(inner_bottom, bottom);
        let [least, most] = grown.map_or([inner_bottom - top, f64::INFINITY], |range| range.map(|h| h - n.bb - n.pb));
        self.fork(Fork { top, push, then: given.is_none().then_some(inner_bottom), given: self.taken(c, n, given), least, most, float: None, clip: clips(n).then_some(bottom), reach: 0.0, forces: false, waited: 0.0, row: 0, loose: false, lanes: vec![lane] });
    }
    // What box `c` takes in columns with no end (`Fork::given`), `given` as its height is. A flex or grid container with a break
    // inside one of its items takes all of its height at once, a row its `max-height` too; but one of a height of its own that is
    // a grid, or a column with such an item, is cut as any box is (Chrome).
    fn taken(&self, c: usize, n: &Input, given: Option<Given>) -> Option<Given> {
        let inside = matches!(n.display, DISPLAY_FLEX | DISPLAY_GRID) && self.children[c].iter().any(|&k| self.forces_in(k));
        match given {
            None => inside.then_some(Given::Row),
            Some(_) if n.display == DISPLAY_GRID || inside && !n.flex_main_is_x => None,
            Some(_) if inside => Some(Given::Height),
            given => given,
        }
    }
    // Container `c` in the columns of this one, which may end in it: its own columns are a flow beside what follows it, a row of
    // them in each of the columns around that they go through (CSS Multi-column 1 §2 "nested"; Chrome and Firefox), and that
    // waits for them where the container is no taller than they are. (…but one whose content `align-content` puts elsewhere)
    fn nest(&mut self, c: usize, n: &Input, top: f64, glue: Option<f64>) -> bool {
        if rigid(n) || n.block_align != 0 || self.depth >= MOST_NESTED {
            return false;
        }
        let used = with_store(|s| s.used.get(&c).map(|used| {
            let height = used.rows.last().map_or(0.0, |r| r.at + r.height) - n.bt - n.pt;
            (Asked { plan: used.plan, flow: used.flow, most: used.most }, height, used.rows.iter().any(|r| r.count > used.plan.count))
        })).flatten();
        let Some((asked, height, wraps)) = used else { return false };
        let (capped, inputs, children, boxes, depth) = (self.capped, self.inputs, self.children, self.boxes, self.depth + 1);
        let strip = on_deep_stack(|| Strip::of(c, asked, depth, capped, inputs, children, boxes));
        let wraps = wraps || strip.spanners.iter().any(|s| s.forced != [false; 2] || s.lane.as_ref().is_some_and(|lane| lane.flow.forces()));
        // (…those placed against it, or further out, in these columns and not in its own)
        for &(i, k, at) in &strip.beyond {
            self.hang(i, k, top + at);
        }
        self.nests.push((c - self.of, strip));
        let (push, bottom, which) = (glue.unwrap_or(top), top + boxes[c].h, self.nests.len() - 1);
        let (inner_top, inner_bottom) = ((top + n.bt + n.pt).min(bottom), bottom - n.bb - n.pb);
        let mut lane = self.aside(inner_top, |s| (s.flow.end, s.flow.nest) = (inner_bottom, Some((which, wraps))));
        if n.breaks & AVOID_INSIDE != 0 {
            lane.flow.avoided[0] = Spans::of(vec![[top, bottom]]);
            self.flow.avoid_in.push([top, bottom]);
        }
        let given = !is_auto(n.height) && !n.height_is_floor;
        let least = if given || inner_bottom > inner_top + height + EPS { inner_bottom - top } else if is_auto(n.min_h) { 0.0 } else { n.border_height(n.min_h) - n.pb - n.bb };
        self.keys.push((inside(c - self.of), lane.id, None));
        // (…of one piece where nothing is between its edges, and a break between those and what is in it a bad one)
        if inner_bottom <= inner_top + EPS {
            self.flow.solid(push, bottom);
        } else {
            self.flow.solid(push, inner_top);
            if inner_bottom < bottom {
                self.flow.solid(inner_bottom, bottom);
                self.flow.avoid_at.push([inner_bottom; 2]);
            }
        }
        self.fork(Fork { top, push, then: (!given).then_some(inner_bottom), given: None, least, most: f64::INFINITY, float: None, clip: clips(n).then_some(bottom), reach: 0.0, forces: false, waited: 0.0, row: 0, loose: false, lanes: vec![lane] });
        true
    }
    // Box `c`, in box `i` whose border edge is `top` down the strip, where it is an out-of-flow one placed against a box on that.
    fn hang(&mut self, i: usize, c: usize, top: f64) {
        let n = self.inputs[c].get();
        if n.placed_after() && n.cb_index > self.of as i32 {
            self.flow.hung.extend(self.hangs(i, c, top));
        } else if self.depth > 0 && n.placed_after() && n.cb_index > 0 && !(is_auto(n.inset_top) && is_auto(n.inset_bottom)) {
            self.beyond.push((i, c, top));
        }
    }
    // From where to where it goes: one of a height it is given, as it is laid out once everything else is (`place_out_of_flow`)
    // and the columns with it.
    fn hangs(&self, i: usize, c: usize, top: f64) -> Option<Hung> {
        let (mut at, mut around, cb) = (top, i, self.inputs[c].get().cb_index as usize);
        while around != cb {
            at -= self.boxes[around].y;
            around = usize::try_from(self.inputs[around].get().parent).ok()?;
        }
        let (block, b) = (self.inputs[cb].get(), &self.boxes[cb]);
        let (at, h) = (at + block.bt, (b.h - block.bt - block.bb).max(0.0));
        let n = self.inputs[c].get().with_percent_sizes((b.w - block.bl - block.br).max(0.0), h);
        if n.orthogonal || is_auto(n.height) {
            return None;
        }
        let height = n.border_height(n.height);
        let [least, most] = n.height_bounds(height);
        let height = clamp_min_max(height, least, most).max(n.least_height());
        let inset = |k: usize, inset: f64| bounded(inset + n.inset_frac[k] * h, n.inset_math[k], h);
        // (…a spanner that ends where what it is placed against starts before that, and one that starts there in it)
        let after = |at: f64| self.spanners.iter().filter(|s| s.range[0] < at - EPS && s.range[1] <= at + EPS).count();
        let (from, end, row) = match [inset(0, n.inset_top), inset(2, n.inset_bottom)] {
            [above, below] if is_auto(above) && is_auto(below) => {
                let start = (n.static_corner == 0 && self.inputs[i].get().display == DISPLAY_BLOCK).then_some(top + self.boxes[c].y + Input::m(n.mt))?;
                (start, start + height, self.spanners.len())
            }
            [above, below] if is_auto(above) => {
                let start = at + h - below - Input::m(n.mb) - height;
                (start, start + height, after(start))
            }
            [above, _] => {
                let from = past_spanners(at, self.spanners.iter().map(|s| s.range));
                (from, from + above + Input::m(n.mt) + height, after(from))
            }
        };
        Some(Hung { from, end, row })
    }
    // The boxes and the lines in box `i`, the first of them to start at `glue`; what is left of that where nothing did.
    fn contents(&mut self, i: usize, top: f64, glue: Option<f64>) -> Option<f64> {
        let (inputs, children, boxes) = (self.inputs, self.children, self.boxes);
        let n = inputs[i].get();
        if n.display == DISPLAY_TEXT_BLOCK {
            let own = lines_of(i);
            let lines: Rc<[Line]> = own.iter().map(|l| l.map(|y| top + y)).collect();
            // (…the first of them with the box's edge above it, but where a float took it further down)
            let edge = top + n.bt + n.pt;
            let lowered = lines.first().is_some_and(|l| l[0] > edge + EPS);
            if let Some(glue) = glue.filter(|_| lowered) {
                self.flow.solid(glue, edge);
                self.flow.tops.push((lines[0][0], None));
            }
            let glue = glue.filter(|_| !lowered);
            for (k, &[from, to, _]) in lines.iter().enumerate() {
                self.flow.solid(glue.filter(|_| k == 0).map_or(from, |glue| glue.min(from)), to);
                if k > 0 {
                    self.flow.tops.push((from, Some(self.flow.paragraphs.len())));
                }
            }
            self.lines.push((i - self.of, own));
            let left = glue.filter(|_| lines.is_empty());
            self.flow.paragraphs.push((lines, n.lines_kept.map(|k| k as usize)));
            for &c in &children[i] {
                self.hang(i, c, top);
                if inputs[c].get().float_kind != 0 {
                    self.float(c, top + boxes[c].y);
                }
            }
            return left;
        }
        let known = self.flow.forks.len();
        // (…a single-line flex column's items are one after the other as blocks are, its gaps as margins)
        let stacked = n.display == DISPLAY_FLEX && !n.flex_main_is_x && !n.flex_wrap && !n.flex_main_reverse;
        if n.display != DISPLAY_BLOCK && !stacked {
            children[i].iter().for_each(|&c| self.hang(i, c, top));
            return self.side_by_side(i, &n, top, glue);
        }
        let mut before: Before = None;
        let mut spanned: Option<u8> = None;
        // (…where the first float since the last box in flow starts)
        let mut floated: Option<f64> = None;
        let mut glue = glue;
        for (k, &c) in children[i].iter().enumerate() {
            let cn = inputs[c].get();
            let at = top + boxes[c].y;
            // (…a fieldset's legend is of one piece with its top border, the container's own above the strip)
            if cn.out_of_flow == OOF_LEGEND && i != self.of {
                self.flow.solid(glue.take().map_or(at, |glue| glue.min(at)), at + boxes[c].h);
            }
            if cn.out_of_flow != 0 {
                self.hang(i, c, top);
                continue;
            }
            if cn.spans() {
                // (…from where its margin starts, or the one it collapses with of a spanner right before it)
                let start = at - Input::m(cn.mt).max(0.0);
                let start = self.spanners.last().map_or(start, |last| start.max(last.range[1].min(at)));
                // (…whatever takes it further down than the box around starts, a float)
                if let Some(edge) = glue.take() {
                    self.flow.solid(edge, start.min(top + n.bt + n.pt));
                }
                let rule = first_break(c, inputs, children) | before.map_or(0, |b| b.1) | spanned.unwrap_or(0);
                let follows = i != self.of && before.is_some();
                floated = None;
                if let Some((ended, _)) = before.take().filter(|b| b.0 < start) {
                    self.flow.margins.push([ended, start]);
                }
                let margin = Input::m(cn.mb).max(0.0);
                let end = at + boxes[c].h + margin;
                // (…of one piece in a container that is in the columns of no other)
                let lane = (self.depth > 0 && !rigid(&cn)).then(|| on_deep_stack(|| self.aside(start, |s| s.block(c, at, Some(start)))));
                self.keys.extend(lane.as_ref().map(|lane| (outside(c - self.of), lane.id, None)));
                self.spanners.push(Spanner { range: [start, end.max(start)], margin, follows, parted: spanned.is_none(), forced: [rule & (BREAK_BEFORE | BREAK_AFTER) != 0, false], lane });
                self.across.push((c - self.of, boxes[c].x));
                spanned = Some(last_break(c, inputs, children));
                self.flow.end = self.flow.end.max(end);
                continue;
            }
            if cn.float_kind != 0 {
                floated.get_or_insert(at - Input::m(cn.mt).max(0.0));
                self.float(c, at);
                continue;
            }
            if let (Some(after), Some(last)) = (spanned.take(), self.spanners.last_mut()) {
                last.forced[1] = (after | first_break(c, inputs, children)) & (BREAK_BEFORE | BREAK_AFTER) != 0;
            }
            let above = Input::m(cn.mt).max(0.0);
            // (…what waits for the floats above it: a box that clears them, or that starts a context with no room beside them)
            let clears = cn.clear != 0
                || cn.starts_bfc && !stacked && before.is_some_and(|(ended, _)| {
                    let below = children[i][..k].iter().rev().copied().find(|&c| in_flow(&inputs[c].get())).map_or(0.0, |c| self.trailing(c));
                    at > ended + below + above + EPS
                });
            if clears {
                self.stop(before.map_or(at, |b| b.0), at);
            }
            // (…its own margin alone goes with a break where it is below a float it clears — but for the one the box before it has
            // after itself, which comes before the floats after that box too: Chrome and Firefox)
            let parted = floated.take().filter(|_| clears && before.is_some_and(|(_, after)| after & (BREAK_BEFORE | BREAK_AFTER) != 0));
            if let (Some(float), Some((ended, _))) = (parted, before) {
                self.flow.forced.push([ended, float.max(ended)]);
            }
            // (…a break the box before it has after itself comes before it waits for a float, one of its own after: Chrome)
            let waits = clears && before.is_some_and(|(_, after)| after & (BREAK_BEFORE | BREAK_AFTER) == 0);
            before = before.map(|(ended, after)| (if waits { ended.max(at - above) } else { ended }, if parted.is_some() { 0 } else { after }));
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
            self.flow.passed = self.flow.passed.max(at + boxes[c].h);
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
        // (…but for a table's collapsed rows, which are taken out of it)
        let flows = |k: &Input| k.out_of_flow == 0 && k.display != DISPLAY_TABLE_COLUMN && !k.track_collapsed;
        let mut items: Vec<usize> = children[i].iter().copied().filter(|&c| flows(&inputs[c].get())).collect();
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
            self.fork(Fork { top: at, push: glue, then: Some(top + end), given: (n.display != DISPLAY_FLEX).then_some(Given::Row), least, most: f64::INFINITY, float: None, clip: None, reach: 0.0, forces: false, waited: 0.0, row: 0, loose: n.display == DISPLAY_FLEX, lanes });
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
        self.fork(Fork { top: from, push: from, then: None, given: None, least: 0.0, most: f64::INFINITY, float: Some(to), clip: None, reach: 0.0, forces: false, waited: 0.0, row: 0, loose: false, lanes: vec![lane] });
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
            // (…out of a container that starts or ends with a spanner, but of no column of its own)
            _ if n.multicol() => (n.display == DISPLAY_BLOCK).then(|| end(&children[c])).flatten().filter(|&k| inputs[k].get().spans()),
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
    budget: &'a Budget,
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
    hung: Vec<Hung>,
    flow: &'a Flow,
    // The strip of the container it is the content of, if it is one's (`Flow::nest`).
    nest: Option<std::boxed::Box<Sections<'a>>>,
    // What it was cut into, by where in which column it started, `held` or not, for the height being tried: the flow around
    // asks again wherever it breaks before this one, or one beside it does, and is itself asked again.
    cuts: std::cell::RefCell<Vec<((u64, bool, usize), Rc<Cut>)>>,
}
// How many more stretches a strip may be cut into: at each height tried — or, one with containers in it that are cut with
// it, at all of them.
struct Budget {
    left: Cell<usize>,
    renewed: bool,
}
impl Budget {
    // Whether there is nothing left to try another height with.
    fn spent(&self) -> bool {
        !self.renewed && self.left.get() == 0
    }
}
// How tall the columns of a flow are, from the one it starts in: all as tall as each other,
#[derive(Clone, Copy)]
enum Lengths<'a> {
    Even(f64),
    Rows(RowLengths<'a>),
    // those from one of some on, less what the edges of the boxes in between take of each,
    Within(&'a Lengths<'a>, usize, f64),
}
// or those of a container in the columns of another, in rows of `count`, one in each of the columns `around`.
#[derive(Clone, Copy)]
struct RowLengths<'a> {
    count: usize,
    // Which of them it starts in, how much room there is for the first row, and which column around that is in.
    from: usize,
    first: f64,
    around: &'a Lengths<'a>,
    at: usize,
    // The last row there may be, which all the columns left are in, and how tall it is; and whether that is a height being
    // tried, the rows before it settled.
    last: Option<(usize, f64)>,
    trying: bool,
    // Whether nothing of it is to go to the next row for want of room at the very start.
    held: bool,
}
impl Lengths<'_> {
    // How tall column `k` is.
    fn of(&self, k: usize) -> f64 {
        match self {
            Lengths::Even(height) => *height,
            Lengths::Rows(rows) => rows.row_height(rows.place(k).0),
            Lengths::Within(around, from, edges) => (around.of(from + k) - edges).max(1.0),
        }
    }
    // …those from column `k` on.
    fn after(self, k: usize) -> Self {
        match self {
            Lengths::Even(_) => self,
            Lengths::Rows(rows) => Lengths::Rows(RowLengths { from: rows.from + k, ..rows }),
            Lengths::Within(around, from, edges) => Lengths::Within(around, from + k, edges),
        }
    }
    fn from(&self) -> usize {
        match self {
            Lengths::Even(_) => 0,
            Lengths::Rows(rows) => rows.from,
            Lengths::Within(_, from, _) => *from,
        }
    }
    // The first column of the next row, where that is taller than the one column `k` is in: what this one has no room for, or no
    // good break in, goes to that (Chrome).
    fn taller(&self, k: usize) -> Option<usize> {
        let Lengths::Rows(rows) = self else { return None };
        let (row, column) = rows.place(k);
        let next = rows.last.is_none_or(|(last, _)| row < last) && rows.row_height(row + 1) > rows.row_height(row) + EPS;
        (next && !(rows.held && row == 0 && column == 0)).then(|| (row + 1) * rows.count - rows.from)
    }
    // Whether column `k` is one whose height is being tried.
    fn open(&self, k: usize) -> bool {
        match self {
            Lengths::Even(_) | Lengths::Within(..) => true,
            Lengths::Rows(rows) => !rows.trying || rows.last.is_none_or(|(last, _)| rows.place(k).0 >= last),
        }
    }
}
impl RowLengths<'_> {
    // The row column `k` is in, and which of its columns it is.
    fn place(&self, k: usize) -> (usize, usize) {
        let k = self.from + k;
        let row = self.last.map_or(usize::MAX, |(last, _)| last).min(k / self.count);
        (row, k - row * self.count)
    }
    fn row_height(&self, row: usize) -> f64 {
        match self.last {
            Some((last, height)) if row >= last => height,
            _ if row == 0 => self.first,
            _ => self.around.of(self.at + row),
        }
    }
    // …where the rows come to `most` in all.
    fn within(self, most: f64) -> Self {
        let (mut row, mut left) = (0, most);
        while left.is_finite() && self.row_height(row) < left - EPS && row < MOST_COLUMNS {
            left -= self.row_height(row);
            row += 1;
        }
        RowLengths { last: left.is_finite().then_some((row, left)), ..self }
    }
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
    // The rows of a container's own columns, one for each stretch, where it is those that were cut.
    rows: Option<Rc<CutRows>>,
    // How far down each column what is in it goes, once asked (`Cut::held_reach`).
    held: std::cell::OnceCell<std::collections::BTreeMap<usize, f64>>,
}
// …with the flows in them that were cut by themselves, and where in the columns around the last ends.
struct CutRows {
    rows: Vec<Row>,
    lanes: Vec<PlacedLane>,
    end: Place,
    // …and how much further the content box goes there.
    spare: f64,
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
    // …where the box of a given height that it is the content of does.
    held: Option<Place>,
}
// …and that one in all the columns of a cut, in their rows.
struct PlacedLane {
    id: usize,
    lane: CutLane,
    // Where each row of the container it is the content of is, as the row, the column, and where on the strip that starts.
    nest: Option<(Rc<CutRows>, Vec<(usize, Place, f64)>)>,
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
    // Where forced breaks alone take a box of a given height through columns with no end, how much of that is in the first
    // before what is in it: none, or all of it where it is the box's own `height` (Chrome).
    parted: Option<f64>,
}
// Where a flow waits for the ones beside it: from where to where on the strip, where what it has itself before that ends, and the
// place it goes on at.
struct Pause {
    at: f64,
    to: f64,
    ended: f64,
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
// How tall the columns are, where something of one piece in one is longer too.
struct Heights<'a> {
    lengths: Lengths<'a>,
    longer: rustc_hash::FxHashMap<usize, f64>,
}
impl<'a> Heights<'a> {
    fn all(lengths: Lengths<'a>) -> Heights<'a> {
        Heights { lengths, longer: Default::default() }
    }
    // (…a pixel at the least: columns of no height have their content one pixel to each, in Chrome and Firefox)
    fn each(&self, column: usize) -> f64 {
        self.lengths.of(column).max(1.0)
    }
    fn of(&self, column: usize) -> f64 {
        let each = self.each(column);
        self.longer.get(&column).map_or(each, |&longer| longer.max(each))
    }
    fn lengthen(&mut self, column: usize, height: f64) {
        if height > self.each(column) + EPS {
            let longer = self.longer.entry(column).or_insert(0.0);
            *longer = longer.max(height);
        }
    }
    // Where on the strip the column `at` is in ends, `from` there,
    fn full(&self, at: Place, from: f64) -> f64 {
        from + (self.of(at.column) - at.y).max(0.0)
    }
    // …and what is broken in it, the edges the `clones` in it have after that left room for.
    fn limit(&self, clones: &Clones, at: Place, from: f64) -> f64 {
        let limit = clones.limit(from, self.full(at, from));
        let least = clones.least(from);
        if limit < least - EPS && !clones.0.is_empty() && at.y <= clones.head(from) + EPS { least } else { limit }
    }
    // The place `to` of the strip has down the columns, one after the other, from `at` where `from` is.
    fn further(&self, clones: &Clones, at: Place, [from, to]: [f64; 2]) -> Place {
        self.on(clones, at, [from, to]).0
    }
    // …and the clones that go on there.
    fn on<'c>(&self, clones: &'c Clones, mut at: Place, [mut from, to]: [f64; 2]) -> (Place, Cow<'c, Clones>) {
        let mut clones = Cow::Borrowed(clones);
        while at.column < MOST_COLUMNS {
            let limit = self.limit(&clones, at, from);
            if to <= limit + EPS {
                break;
            }
            clones = then(clones, limit, self.full(at, from));
            let next = clones.resume(limit);
            (at, from) = (Place { column: at.column + 1, y: clones.head(next) }, next.min(to));
        }
        (at.down(to - from), clones)
    }
    // …of what starts there: at the top of the next column, not at the end of one.
    fn start(&self, clones: &Clones, at: Place, [from, to]: [f64; 2]) -> Place {
        let (start, clones) = self.on(clones, at, [from, to]);
        if to > from + EPS && start.y + clones.foot(to) >= self.of(start.column) - EPS {
            Place { column: start.column + 1, y: clones.after(to, self.full(start, to)).head(to) }
        } else {
            start
        }
    }
}
impl<'a> Section<'a> {
    // …`row` the spanners before it, where there are any on the flow: something beside it right where one is comes before that or
    // after.
    fn of(strip: &'a Strip<'a>, flow: &'a Flow, row: Option<usize>, from: f64, to: f64, budget: &'a Budget) -> Section<'a> {
        let inside = |list: &[[f64; 2]]| -> Vec<[f64; 2]> { list.iter().copied().filter(|s| s[0] >= from - EPS && s[0] < to - EPS && s[1] > from).map(|s| [s[0], s[1].min(to)]).collect() };
        let margins = inside(&flow.margins);
        let before = |top: f64, spanners: usize| match row {
            Some(row) if (top - from).abs() <= EPS || (top - to).abs() <= EPS => spanners == row,
            _ => top >= from - EPS && top < to - EPS,
        };
        Section {
            budget,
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
            hung: flow.hung.iter().copied().filter(|h| before(h.from, h.row)).collect(),
            forks: flow.forks.iter().filter(|f| before(f.top, f.row)).map(|f| (f, f.lanes.iter().map(|l| on_deep_stack(|| Section::of(strip, &l.flow, None, l.from, f64::INFINITY, budget))).collect())).collect(),
            flow,
            nest: flow.nest.map(|(k, _)| std::boxed::Box::new(Sections::of(&strip.nests[k].1, budget))),
            cuts: Default::default(),
        }
    }
    // The section and what is beside it cut into columns of these `lengths` from the top of the first on.
    fn cut_all(&self, lengths: Lengths) -> Cut {
        if self.budget.renewed {
            self.budget.left.set(MOST_PIECES);
        }
        self.forget();
        self.cut_from(0.0, false, lengths)
    }
    fn forget(&self) {
        self.cuts.borrow_mut().clear();
        self.forks.iter().flat_map(|f| &f.1).for_each(|lane| on_deep_stack(|| lane.forget()));
    }
    // …or from `y` down its first column on.
    fn cut(&self, y: f64, held: bool, lengths: Lengths) -> Rc<Cut> {
        let key = (y.to_bits(), held, lengths.from());
        if let Some((_, cut)) = self.cuts.borrow().iter().find(|c| c.0 == key) {
            return cut.clone();
        }
        let cut = Rc::new(on_deep_stack(|| self.cut_from(y, held, lengths)));
        self.cuts.borrow_mut().push((key, cut.clone()));
        cut
    }
    // The column the flow is at ends where the first thing it has no room for starts, or at a better break before that. Where
    // nothing better is left than for it to start there, it is `held`.
    fn cut_from(&self, y: f64, held: bool, lengths: Lengths) -> Cut {
        if let Some(nest) = &self.nest {
            // (…in what the edges around it, open all the way down it, leave of the columns)
            let [head, foot] = [self.flow.clones.head(self.from + 2.0 * EPS), self.flow.clones.foot(self.from + 2.0 * EPS)];
            if head + foot == 0.0 {
                return nest.cut(self.from, y, held, Some(lengths));
            }
            let inner = Lengths::Within(&lengths, 0, head + foot);
            return nest.cut(self.from, (y - head).max(0.0), held, Some(inner)).lowered(head, foot);
        }
        let mut heights = Heights::all(lengths);
        let mut cut = self.cut_into(&mut heights, y, held, lengths);
        cut.stretches.iter().for_each(|s| heights.lengthen(s.at.column, s.extent));
        cut.longer = heights.longer;
        cut
    }
    fn cut_into(&self, heights: &mut Heights, y: f64, held: bool, lengths: Lengths) -> Cut {
        let start = Place { column: 0, y };
        let mut cut = Cut::of(Vec::new());
        let (mut from, mut at, mut joined, mut ended) = (self.from, start, false, self.from);
        let (mut solid, mut forced, mut fork) = (0, 0, 0);
        let mut floats: Vec<(f64, Place)> = Vec::new();
        let mut clones = Cow::Borrowed(&self.flow.clones);
        loop {
            cut.last = cut.last.max(at.column);
            if at.column >= MOST_COLUMNS || self.budget.left.get() == 0 {
                cut.stretches.push(Stretch { from, at, extent: heights.each(at.column), joined, ended, to: f64::INFINITY });
                return cut;
            }
            self.budget.left.set(self.budget.left.get() - 1);
            let limit = heights.limit(&clones, at, from);
            let heads = at.y <= clones.head(from) + EPS;
            let top = heads || held && cut.stretches.is_empty();
            while self.solids.get(solid).is_some_and(|s| s[0] < ended - EPS) {
                solid += 1;
            }
            let taller = lengths.taller(at.column).filter(|_| heads).map(|column| Place { column, ..at });
            if let Some(next) = taller.filter(|_| self.solids[solid..].iter().take_while(|s| s[0] <= from + EPS).any(|s| s[1] > limit + EPS)) {
                (at, joined) = (next, false);
                continue;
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
                let mut aside = Aside { fork: f, lanes, top: head, at: place, cuts: Vec::new(), end: place, lacks: f64::INFINITY, parted: None };
                // (…past the end of the column, where something of one piece in that is longer)
                let past = place.y > heights.of(at.column) + EPS;
                if past || f.reach > limit + EPS || f.forces {
                    if past || aside.cut(&clones, false, lengths) {
                        if push > from + EPS || !top {
                            (crossing, pushed) = (crossing.min(push), true);
                            cut.lacks = cut.lacks.min(aside.lacks);
                            break;
                        }
                        aside.cut(&clones, true, lengths);
                    }
                    let (end, parted) = (aside.end, aside.parted);
                    let longer = aside.cuts.iter().flat_map(|(column, c)| c.stretches.iter().filter(move |s| column + s.at.column == at.column)).map(|s| from + (s.extent - at.y) - clones.foot(limit));
                    reach = longer.fold(reach, f64::max);
                    beside.push(aside);
                    // (…further down than what follows is on the strip, or not as far where a break took a margin of it)
                    if let Some(then) = f.then.or(parted.map(|_| f.top + f.least)).filter(|&then| end.past(at.down(then - from)) || then > limit + EPS) {
                        let ended = if f.given == Some(Given::Row) { then } else { f.top + parted.unwrap_or(f.least) };
                        pause = Some(Pause { at: head, to: then, ended: ended.max(head), end });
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
                    (own <= before + EPS && (end.past(place) || place.past(end))).then_some(Pause { at: y, to: y, ended: own, end })
                };
                let stop = self.flow.stops[self.flow.stops.partition_point(|s| s[1] < ended - EPS)..].iter().take_while(|s| s[1] < self.to && s[1] <= lowest + EPS).find_map(waits);
                if let Some(stop) = stop {
                    beside.retain(|a| a.top < stop.at - EPS);
                    pause = Some(stop);
                }
            }
            let extent = at.down(reach - from).y + clones.foot(reach);
            let stretch = Stretch { from, at, extent: if reach > limit { extent } else { extent.max(heights.of(at.column)) }, joined, ended, to: pause.as_ref().map_or(f64::INFINITY, |p| p.ended) };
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
                clones = then(clones, stop, stretch.full());
                (from, at, joined, ended) = (next, Place { column: at.column + 1, y: clones.head(next) }, false, next);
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
                beside.into_iter().for_each(|a| cut.take(a, f64::INFINITY, self.to, &mut floats, heights));
                return cut;
            }
            let (appeal, better) = self.best_break([from, ended], joined && !top, last, reach, pause.is_none() && !done, &beside);
            let breaks = better.is_some() || !done && pause.as_ref().is_none_or(|p| p.end.column > at.column) || beside.iter().any(|a| self.breaks_in(a).is_some());
            // (…but where one no better was made before it, or none was)
            if let Some(next) = taller.filter(|_| breaks && appeal > cut.worst && !cut.stretches.is_empty()) {
                (at, joined) = (next, false);
                continue;
            }
            if breaks && lengths.open(at.column) {
                cut.worst = cut.worst.max(appeal);
                cut.first.get_or_insert(appeal);
                cut.lacks = cut.lacks.min(self.lacks(&clones, solid, [limit, from + heights.of(at.column) - at.y], appeal));
            }
            cut.stretches.push(stretch);
            match better {
                None if done => {
                    beside.into_iter().for_each(|a| cut.take(a, f64::INFINITY, self.to, &mut floats, heights));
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
                    clones = then(clones, next, stretch.full());
                    let next = clones.resume(next);
                    ended = self.flow.raised_tops.iter().filter(|t| (t[0] - next).abs() <= EPS).map(|t| t[1]).fold(next.max(if next < from { ended } else { next }), f64::max);
                    (from, at, joined) = (next, Place { column: at.column + 1, y: clones.head(next) }, false);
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
        let own = aside.cuts.iter().filter_map(|(column, cut)| cut.first.or((*column > aside.at.column).then_some(0))).max()?;
        Some(if self.flow.avoided[0].reach(fork.top, EPS) >= end - EPS { 2 } else { own })
    }
    // How much longer a column that is full at `limit`, and ends at `end` with the edges it repeats after that, has to be for the
    // break in it to move, `solid` the first it may hold: to something more of one piece in it, the rest of a box to be kept in
    // one, or another place to break it where this one is bad — each with the edges that end the column there.
    fn lacks(&self, clones: &Clones, solid: usize, [limit, end]: [f64; 2], appeal: u8) -> f64 {
        let to = |at: f64| if at > limit + EPS { Some(at + clones.foot(at) - end).filter(|&lacks| lacks > EPS).unwrap_or(at - limit) } else { f64::INFINITY };
        let mut lacks = to(self.end);
        for s in &self.solids[solid..] {
            if s[0] >= end + lacks {
                break;
            }
            lacks = lacks.min(to(s[1]));
        }
        let lacks = self.avoid_ends.get(self.avoid_ends.partition_point(|&end| end <= limit + EPS)).map_or(lacks, |&end| lacks.min(to(end)));
        self.tops.get(self.tops.partition_point(|t| t.0 <= limit + EPS)).filter(|_| appeal > 0).map_or(lacks, |t| lacks.min(to(t.0)))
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
    fn runs(&self, flow: f64, balanced: bool) -> impl Iterator<Item = (f64, usize)> + '_ {
        let flow = self.forks.iter().map(|f| f.0.reach).fold(flow, f64::max);
        let starts = std::iter::once(self.from).chain(self.forced.iter().map(|f| f[1]));
        // (…of columns to be `balanced`, a container in it that has no height for "auto" to fill as if its content went on
        // through all its columns: Chrome)
        let spare = move |from: f64, to: f64| -> f64 {
            if !balanced {
                return 0.0;
            }
            let nests = self.forks.iter().filter(|(f, _)| f.then.is_some() && f.top >= from - EPS && f.top < to).flat_map(|(f, lanes)| f.lanes.iter().zip(lanes));
            nests.filter_map(|(lane, section)| Some((lane.flow.end - lane.from - section.nest.as_ref()?.shared()?).max(0.0))).sum()
        };
        starts.zip(self.forced.iter().map(|f| f[0]).chain(std::iter::once(flow))).map(move |(from, to)| (to - from - spare(from, to), 1))
    }
    // …where some are in what is beside it: how long each column is with no other.
    fn lengths(&self, flow: f64) -> Vec<(f64, usize)> {
        fn under(cut: &Cut, by: usize, foot: f64, runs: &mut [(f64, usize)]) {
            for (k, s) in cut.stretches.iter().enumerate() {
                let end = cut.end_of(k, foot);
                // (…past the last where a box shows nothing of it)
                if let Some(run) = runs.get_mut(by + s.at.column) {
                    run.0 = run.0.max(if cut.rows.is_some() { s.extent } else { s.at.y + (end - s.from).max(0.0) });
                }
            }
            cut.lanes.iter().for_each(|l| on_deep_stack(|| under(&l.cut, by + l.column, l.foot, runs)));
        }
        let cut = self.cut_all(Lengths::Even(f64::INFINITY));
        let mut runs = vec![(0.0_f64, 1); cut.last + 1];
        under(&cut, 0, flow, &mut runs);
        runs
    }
    // How long the longest stretch is that nothing breaks, or that asks for no break, of what is past `least`.
    fn whole(&self, least: f64) -> f64 {
        let avoided = self.flow.avoid_in.iter().filter(|a| a[0] >= self.from - EPS && a[1] <= self.to + EPS);
        let own = self.solids.iter().chain(avoided).map(|s| s[1] - s[0].max(least));
        own.chain(self.nest.iter().map(|nest| nest.whole())).chain(self.forks.iter().flat_map(|(f, lanes)| lanes.iter().map(|lane| on_deep_stack(|| lane.whole(f.top))))).fold(0.0, f64::max)
    }
    // How far down the out-of-flow boxes in it go,
    fn hung_reach(&self) -> f64 {
        let own = self.hung.iter().map(|h| h.end).fold(f64::NEG_INFINITY, f64::max);
        self.forks.iter().flat_map(|f| &f.1).map(|lane| on_deep_stack(|| lane.hung_reach())).fold(own, f64::max)
    }
    // …and how much longer `count` columns of `height` have to be for the ones in the `cut` from column `by` on, each from where
    // it is there through all the columns after that.
    fn hung_lacks(&self, cut: &Cut, by: usize, count: usize, height: f64) -> f64 {
        let own = self.hung.iter().map(|h| {
            let k = cut.stretches.partition_point(|s| s.ended <= h.from + EPS).max(1) - 1;
            let at = cut.stretches[k].place(h.from);
            ((by + at.column) as f64 * height + at.y + h.end - h.from) / count as f64 - height
        }).fold(0.0, f64::max);
        // (…a flow beside this one that is not cut by itself as this one is)
        let lanes = self.forks.iter().flat_map(|(f, lanes)| f.lanes.iter().zip(lanes)).map(|(lane, section)| {
            let (cut, by) = cut.lanes.iter().find(|l| l.id == lane.id).map_or((cut, by), |l| (&*l.cut, by + l.column));
            on_deep_stack(|| section.hung_lacks(cut, by, count, height))
        });
        lanes.fold(own, f64::max)
    }
    // How much longer `count` columns at the least have to be for what goes on past them, from column `by` on, that being shared
    // out among them: the edges the columns repeat are more than the content was first shared out as. (…the ones a box ends with
    // are in the last of them already; and what the columns of `height` have left at a break may hold some of it.)
    fn spills(&self, cut: &Cut, by: usize, [past, count]: [usize; 2], height: f64) -> f64 {
        let clones = &self.flow.clones;
        let first = if clones.0.is_empty() { None } else { cut.stretches.iter().position(|s| by + s.at.column >= past) };
        let own = first.map(|k| {
            let spilt = self.end - cut.stretches[k].from - clones.foot(cut.stretches[k].from);
            let left = |pair: &[Stretch]| if pair[1].at.column > pair[0].at.column { (height - pair[0].at.y - (pair[1].ended - pair[0].from) - clones.foot(pair[1].ended)).max(0.0) } else { 0.0 };
            let least = spilt - cut.stretches[..=k].windows(2).map(left).sum::<f64>();
            (if least > EPS { least } else { spilt }) / count as f64
        });
        let lanes = self.forks.iter().flat_map(|(f, lanes)| f.lanes.iter().zip(lanes)).filter_map(|(lane, section)| {
            let l = cut.lanes.iter().find(|l| l.id == lane.id)?;
            Some(on_deep_stack(|| section.spills(&l.cut, by + l.column, [past, count], height)))
        });
        lanes.chain(own.filter(|&own| own > EPS)).fold(f64::INFINITY, f64::min)
    }
    // …into `count` columns as short as they can be, and no longer than `most` (CSS Multi-column 1 §7.1): from what the
    // content comes to shared out among them — by the runs its forced breaks make of it, `flow` its height with its last margin
    // — lengthened by the least that lets something more into one of them, while they are too many or broken badly.
    fn balanced(&self, count: usize, flow: f64, most: f64) -> (f64, Cut) {
        let mut runs: Vec<(f64, usize)> = if self.forks.iter().any(|f| f.0.forces) { self.lengths(flow) } else { self.runs(flow, true).collect() };
        let share = |&(length, columns): &(f64, usize)| length / columns as f64;
        for _ in runs.len()..count {
            if let Some(longest) = runs.iter_mut().max_by(|a, b| share(a).total_cmp(&share(b))) {
                longest.1 += 1;
            }
        }
        let whole = self.whole(self.from);
        let mut height = runs.iter().map(share).fold(whole, f64::max).min(most);
        let longest = self.forks.iter().map(|f| f.0.reach).fold(flow.max(self.hung_reach()), f64::max).max(self.from + whole) - self.from;
        let mut steps = 0;
        let mut spilt: Option<[f64; 2]> = None;
        loop {
            let cut = self.cut_all(Lengths::Even(height));
            // (…to the end of the longest thing in them, too)
            let over = Some(cut.longer.values().copied().fold(height, f64::max) - height).filter(|&over| over > EPS);
            let settled = cut.last < count.max(runs.len()) && cut.worst == 0 && over.is_none();
            let hung = if settled { self.hung_lacks(&cut, 0, count, height) } else { 0.0 };
            let spills = self.spills(&cut, 0, [count.max(runs.len()), count], height);
            // (…by as much as takes the rest of it in, where the last step took in less than its share: some of the columns
            // are broken where they were)
            let further = spilt.filter(|last| height > last[0] && last[1] > spills + EPS).map_or(spills, |last| (spills * (height - last[0]) / (last[1] - spills)).max(spills));
            spilt = Some([height, spills]).filter(|_| spills.is_finite());
            let lacks = cut.lacks.min(further);
            let (settled, lacks) = if hung > EPS { (false, hung) } else { (settled, over.map_or(lacks, |over| over.min(lacks))) };
            if settled || height >= most.min(longest) || !lacks.is_finite() || self.budget.spent() {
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
    fn cut(&mut self, clones: &Clones, held: bool, lengths: Lengths) -> bool {
        let (at, top) = (self.at, self.top);
        let mut heights = Heights::all(lengths);
        let lower = |l: &Lane| self.fork.loose && l.from > top + EPS;
        self.cuts = self.lanes.iter().zip(&self.fork.lanes).map(|(s, l)| {
            let start = heights.start(clones, at, [top, l.from]);
            (start.column, s.cut(start.y, held && !lower(l), lengths.after(start.column)))
        }).collect();
        self.lacks = self.cuts.iter().map(|c| c.1.lacks).fold(f64::INFINITY, f64::min);
        let pushed = |(c, l): (&(usize, Rc<Cut>), &Lane)| c.1.pushed && !lower(l);
        if !held && (self.cuts.iter().zip(&self.fork.lanes).any(pushed) || self.cuts.iter().all(|c| c.1.pushed)) {
            return true;
        }
        // (…or where that breaks it at a better place)
        for (((column, cut), s), l) in self.cuts.iter_mut().zip(self.lanes).zip(&self.fork.lanes).filter(|((c, _), l)| lower(l) && (c.1.pushed || c.1.first > Some(0))) {
            let full = heights.full(heights.start(clones, at, [top, l.from]), l.from);
            let next = s.cut(s.flow.clones.after(s.from, full).head(s.from), false, lengths.after(*column + 1));
            if cut.pushed || next.first < cut.first {
                (*column, *cut) = (*column + 1, next);
            }
        }
        for (column, c) in &self.cuts {
            c.stretches.iter().for_each(|s| heights.lengthen(column + s.at.column, s.extent));
        }
        let ends = self.cuts.iter().zip(&self.fork.lanes).filter_map(|((column, c), l)| {
            let end = c.rows.as_ref().map(|r| r.end).or_else(|| l.bottom.map(|bottom| end_in(&c.stretches, bottom)));
            end.map(|end| end.across(*column))
        });
        let ends: Vec<Place> = ends.collect();
        let [least, most] = [self.fork.least, self.fork.most].map(|down| (self.fork.top + down).max(top) - top);
        let endless = self.fork.forces && !heights.each(at.column).is_finite();
        let through = match self.fork.given.filter(|_| endless) {
            Some(Given::Height) => self.cuts.iter().map(|(column, cut)| Place { column: column + cut.last, y: 0.0 }).reduce(|a, b| if b > a { b } else { a }),
            Some(Given::Most) => self.within(least),
            Some(Given::Row) | None => None,
        };
        let through = through.filter(|end| end.column > at.column);
        self.parted = through.map(|_| if self.fork.given == Some(Given::Height) { self.fork.least } else { 0.0 });
        let least = through.unwrap_or_else(|| heights.further(clones, at, [top, top + least]));
        self.end = ends.into_iter().fold(least, |a, b| if b > a { b } else { a });
        // (…what goes on past the most the box may be tall no part of it, wherever the breaks take that)
        if most.is_finite() {
            let within = if endless { self.within(most) } else { Some(heights.further(clones, at, [top, top + most])) };
            self.end = within.filter(|&most| self.end > most).unwrap_or(self.end);
        }
        false
    }
    // Where in columns with no end a box ends that is `tall` and goes on in the next one at a forced break alone, taking no more
    // of each than what is in it does: none where it is taller than that.
    fn within(&self, tall: f64) -> Option<Place> {
        let mut reach = std::collections::BTreeMap::new();
        for ((column, cut), l) in self.cuts.iter().zip(&self.fork.lanes) {
            for (&k, &y) in cut.held_reach(l.flow.end) {
                let longest = reach.entry(column + k).or_insert(0.0_f64);
                *longest = longest.max(y);
            }
        }
        let (mut place, mut left) = (self.at, tall);
        for (column, y) in reach {
            place = if column > place.column { Place { column, y: 0.0 } } else { place };
            if y >= place.y + left {
                return Some(place.down(left));
            }
            if y > place.y {
                (left, place) = (left - (y - place.y), Place { column, y });
            }
        }
        None
    }
}
impl Cut {
    // Where on the strip stretch `k` of the flow, which is `foot` long, ends: what it waited for has its own.
    fn end_of(&self, k: usize, foot: f64) -> f64 {
        self.stretches.get(k + 1).map_or(foot, |next| self.stretches[k].to.min(next.ended).min(foot))
    }
    // How far down each column what is in it goes, the flow `foot` long.
    fn column_reach(&self, foot: f64) -> std::collections::BTreeMap<usize, f64> {
        fn under(cut: &Cut, by: usize, foot: f64, columns: &mut std::collections::BTreeMap<usize, f64>) {
            cut.own_reach(by, foot, columns);
            cut.lanes.iter().for_each(|l| on_deep_stack(|| under(&l.cut, by + l.column, l.foot, columns)));
        }
        let mut columns = Default::default();
        under(self, 0, foot, &mut columns);
        columns
    }
    // …but what is in a box of a given height no further than that.
    fn held_reach(&self, foot: f64) -> &std::collections::BTreeMap<usize, f64> {
        self.held.get_or_init(|| {
            let mut columns = Default::default();
            self.own_reach(0, foot, &mut columns);
            for l in &self.lanes {
                let end = l.held.unwrap_or(Place { column: usize::MAX, y: 0.0 });
                for (&column, &y) in on_deep_stack(|| l.cut.held_reach(l.foot)).iter().filter(|c| c.0 + l.column <= end.column) {
                    let length = columns.entry(l.column + column).or_insert(0.0_f64);
                    *length = length.max(if l.column + column == end.column { y.min(end.y) } else { y });
                }
            }
            columns
        })
    }
    // …and the flow itself, from column `by` on.
    fn own_reach(&self, by: usize, foot: f64, columns: &mut std::collections::BTreeMap<usize, f64>) {
        for (k, s) in self.stretches.iter().enumerate() {
            let end = self.end_of(k, foot);
            let length = columns.entry(by + s.at.column).or_insert(0.0);
            *length = length.max(if self.rows.is_some() { s.extent } else { (s.at.y + (end - s.from).max(0.0)).min(s.extent) });
        }
    }
    // …`head` further down each column, with `foot` after what is in it: the rows of a container in boxes that repeat those.
    fn lowered(mut self, head: f64, foot: f64) -> Cut {
        for s in &mut self.stretches {
            (s.at.y, s.extent) = (s.at.y + head, s.extent + head + foot);
        }
        self.longer.values_mut().for_each(|longer| *longer += head + foot);
        self.rows = self.rows.and_then(Rc::into_inner).map(|rows| Rc::new(CutRows { end: rows.end.down(head), ..rows }));
        self
    }
    fn of(stretches: Vec<Stretch>) -> Cut {
        Cut { stretches, lanes: Vec::new(), last: 0, longer: Default::default(), worst: 0, lacks: f64::INFINITY, first: None, pushed: false, rows: None, held: Default::default() }
    }
    // What is beside it from a place on, where the flow is broken at `next` and shows what is `within` before that.
    fn take(&mut self, aside: Aside, next: f64, within: f64, floats: &mut Vec<(f64, Place)>, heights: &mut Heights) {
        let Aside { fork, top, at, cuts, end, lacks, .. } = aside;
        // (…in columns longer by what lets more of that in, it may not be)
        self.lacks = self.lacks.min(lacks);
        if top >= next - EPS {
            return;
        }
        let held = Some(if cuts.is_empty() { at.down(fork.least) } else { end }).filter(|_| fork.given.is_some() && fork.then.is_none());
        if cuts.is_empty() {
            // (…all of it in the column, which it says where the flow has something of it elsewhere: past the break, beside what is
            // after the wait, above that, or in the margin the last break took)
            let Some(&Stretch { from, extent, .. }) = self.stretches.last() else { return };
            if fork.reach > within + EPS || fork.lanes.iter().any(|l| l.from < from - EPS) {
                self.lanes.extend(fork.lanes.iter().map(|l| {
                    let stretch = Stretch { from: l.from, at: Place { column: 0, ..at.down(l.from - top) }, extent, joined: false, ended: l.from, to: f64::INFINITY };
                    LaneCut { id: l.id, column: at.column, cut: Rc::new(Cut::of(vec![stretch])), end: None, last: at.column, foot: l.flow.end, held }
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
            self.lanes.push(LaneCut { id: l.id, column, cut, end: fork.then.map(|_| end), last, foot: l.flow.end, held });
        }
        floats.extend(fork.float.map(|to| (to, end)));
    }
    // All the flows cut by themselves in it, those in others too, in the rows `rows`, by index: where `put` has a place in the
    // columns of the cut.
    fn placed(&self, rows: &[Row], put: &dyn Fn(Place) -> (usize, Place)) -> Vec<PlacedLane> {
        fn under(cut: &Cut, by: usize, rows: &[Row], put: &dyn Fn(Place) -> (usize, Place), placed: &mut Vec<PlacedLane>) {
            let first = rows[0].index;
            let row_of = |column: usize| put(Place { column, y: 0.0 }).0 - first;
            for l in &cut.lanes {
                let column = by + l.column;
                on_deep_stack(|| under(&l.cut, column, rows, put, placed));
                let end = l.end.map(|end| put(end.across(by)));
                let stretches = put_stretches(&l.cut.stretches, column, put);
                let (last, at) = put(Place { column: by + l.last, y: 0.0 });
                // (…from the first it is in to the last, or the last of those beside it)
                let reach = [row_of(column + l.cut.stretches.last().map_or(0, |s| s.at.column)), last - first, end.map_or(0, |end| end.0 - first)].into_iter().fold(0, usize::max);
                let mut own = in_rows(&rows[row_of(column)..=reach], stretches);
                // (…what goes on in the next row to the end of all the columns of this one)
                if own.len() > 1 {
                    own.iter_mut().for_each(|r| r.foot = Place { column: r.count - 1, y: r.height });
                }
                let lane = CutLane { rows: own, end, last: (last, at.column) };
                let nest = l.cut.rows.as_ref().map(|cut| (cut.clone(), l.cut.stretches.iter().map(|s| {
                    let (row, at) = put(s.at.across(column));
                    (row, at, s.from)
                }).collect()));
                placed.push(PlacedLane { id: l.id, lane, nest });
            }
        }
        let mut placed = Vec::new();
        under(self, 0, rows, put, &mut placed);
        placed
    }
}
// `stretches` of a flow that starts in column `by` where `put` has them, each with its row.
fn put_stretches(stretches: &[Stretch], by: usize, put: &dyn Fn(Place) -> (usize, Place)) -> Vec<(usize, Stretch)> {
    stretches.iter().map(|s| {
        let (row, at) = put(s.at.across(by));
        (row, Stretch { at, extent: s.extent - s.at.y + at.y, ..*s })
    }).collect()
}

// A strip from spanner to spanner.
struct Sections<'a> {
    strip: &'a Strip<'a>,
    parts: Vec<Part<'a>>,
}
enum Part<'a> {
    // Content, how far down it goes, and whether it is the last.
    Content(Section<'a>, f64, bool),
    // …and the content of a spanner, where that may be broken.
    Spanner(&'a Spanner, Option<Section<'a>>),
}
impl<'a> Part<'a> {
    // The flow in it, but the container's own, by which it is, and the sections of that.
    fn section(&self) -> (Option<usize>, Option<&Section<'a>>) {
        match self {
            Part::Content(section, ..) => (None, Some(section)),
            Part::Spanner(spanner, section) => (spanner.lane.as_ref().map(|lane| lane.id), section.as_ref()),
        }
    }
}
impl<'a> Sections<'a> {
    fn of(strip: &'a Strip<'a>, budget: &'a Budget) -> Sections<'a> {
        let top = strip.top();
        let flow = strip.asked.flow.max(top);
        let mut parts = Vec::new();
        let mut from = top;
        for k in 0..=strip.spanners.len() {
            let spanner = strip.spanners.get(k);
            let to = spanner.map_or(flow.max(strip.flow.end), |s| s.range[0].max(from));
            let last = spanner.is_none();
            let section = on_deep_stack(|| Section::of(strip, &strip.flow, Some(k), from, if last { f64::INFINITY } else { to }, budget));
            if to > from + EPS || !section.forks.is_empty() || !section.hung.is_empty() || (last && k == 0) || (last && strip.flow.tops.iter().any(|t| (t.0 - from).abs() <= EPS)) {
                // (…the last margin before a spanner part of what is shared out only right in the container, or before a
                // box that starts with it: Chrome and Firefox)
                let to = if spanner.is_some_and(|s| s.follows) { section.end } else { to };
                parts.push(Part::Content(section, to, last));
            }
            if let Some(spanner) = spanner {
                let section = spanner.lane.as_ref().map(|lane| on_deep_stack(|| Section::of(strip, &lane.flow, None, lane.from, f64::INFINITY, budget)));
                parts.push(Part::Spanner(spanner, section));
                from = spanner.range[1];
            }
        }
        Sections { strip, parts }
    }
    // How long it is with the content shared out among all the columns, where that is not how it is by itself.
    fn shared(&self) -> Option<f64> {
        let Strip { n, asked, .. } = self.strip;
        (n.breaks & FILL_AUTO != 0 && asked.most.is_infinite()).then(|| self.parts.iter().map(|part| match part {
            Part::Content(section, to, _) => section.runs(*to, false).map(|(length, _)| length).sum::<f64>() / asked.plan.count as f64,
            Part::Spanner(spanner, _) => spanner.range[1] - spanner.range[0],
        }).sum::<f64>().max(self.whole()).max(self.strip.least()))
    }
    fn whole(&self) -> f64 {
        self.parts.iter().map(|part| match part {
            Part::Content(section, ..) => section.whole(section.from),
            Part::Spanner(_, Some(section)) => section.whole(section.from),
            Part::Spanner(spanner, None) => spanner.range[1] - spanner.range[0],
        }).fold(0.0, f64::max)
    }
    // The strip cut into rows of columns, a spanner between two. In the columns of another container, those `around`, from `y`
    // down the first of them on — where the strip there is at `from` — a row ends with the column it is in and what is left
    // goes on in one in the next, and only the last is balanced.
    fn cut(&self, from: f64, y: f64, held: bool, around: Option<Lengths>) -> Cut {
        let Strip { n, asked: Asked { plan, most, .. }, .. } = self.strip;
        let (top, strip_rtl) = (self.strip.top(), n.from_right());
        let (mut at, mut place) = (top, Place { column: 0, y });
        let mut cut = Cut::of(Vec::new());
        let (mut rows, mut lanes): (Vec<Row>, Vec<PlacedLane>) = (Vec::new(), Vec::new());
        let row = |index: usize, at: f64, height: f64| Row { index, at, across: 0.0, height, count: 1, stretches: Vec::new(), foot: Place { column: 0, y: 0.0 }, spanner: false, parted: false, filled: false };
        let stretch = |at: f64, place: Place, height: f64, joined: bool| Stretch { from: from + at - top, at: place, extent: place.y + height, joined, ended: from + at - top, to: f64::INFINITY };
        let mut forced = false;
        let mut parts = self.parts.iter();
        let mut next = parts.next();
        while let Some(part) = next {
            // (…a break forced between a spanner and what is beside it ends the column around, as any other the next one of its own:
            // css/css-multicol/spanner-fragmentation-012's. Chrome has none after a spanner, and Firefox none on either side)
            forced |= matches!(part, Part::Spanner(spanner, _) if spanner.forced[0]);
            if std::mem::take(&mut forced) && around.is_some() && !rows.is_empty() {
                place = Place { column: place.column + 1, y: 0.0 };
            }
            let room = |place: Place| around.map_or(f64::INFINITY, |around| around.of(place.column) - place.y);
            let first = rows.is_empty() && !held && y > EPS;
            let index = cut.stretches.len();
            match part {
                Part::Spanner(spanner, section) => {
                    let [start, end] = spanner.range;
                    forced = spanner.forced[1];
                    let whole = Stretch { from: start, at: Place { column: 0, y: 0.0 }, extent: end - start, joined: false, ended: start, to: f64::INFINITY };
                    let Some((around, section)) = around.zip(section.as_ref()) else {
                        let extent = end - start;
                        if room(place) < extent - EPS && place.y > EPS {
                            cut.lacks = cut.lacks.min(extent - room(place));
                            if first {
                                cut.pushed = true;
                                return cut;
                            }
                            place = Place { column: place.column + 1, y: 0.0 };
                            cut.first.get_or_insert(0);
                        }
                        cut.stretches.push(stretch(at, place, extent, !rows.is_empty()));
                        rows.push(Row { stretches: vec![whole], spanner: true, parted: spanner.parted, ..row(index, at, extent) });
                        at += extent;
                        place = place.down(extent);
                        next = parts.next();
                        continue;
                    };
                    // …one a row for each of the columns around it goes on in
                    let mut own = section.cut(place.y, !first && (place.y <= EPS || rows.is_empty()), around.after(place.column));
                    cut.lacks = cut.lacks.min(own.lacks);
                    // (…or that has no good place to break where it is, where something comes before it)
                    if own.pushed || own.first > Some(0) && place.y > EPS && !rows.is_empty() {
                        if first {
                            cut.pushed = true;
                            return cut;
                        }
                        place = Place { column: place.column + 1, y: 0.0 };
                        cut.first.get_or_insert(0);
                        own = section.cut(0.0, true, around.after(place.column));
                    }
                    cut.worst = cut.worst.max(own.worst);
                    let foot = end_in(&own.stretches, end - spanner.margin);
                    if foot.column > 0 {
                        cut.first.get_or_insert(own.first.unwrap_or(0));
                    }
                    let top = |k: usize| if k == 0 { place.y } else { 0.0 };
                    let mut flows = Vec::new();
                    let mut from = start;
                    // (…as long as what is in it, one whose length is still to be found)
                    let reach = std::cell::OnceCell::new();
                    for k in 0..=own.last.max(foot.column) {
                        let length = Some(around.of(place.column + k)).filter(|length| length.is_finite());
                        let whole_column = length.unwrap_or_else(|| reach.get_or_init(|| own.column_reach(end - spanner.margin)).get(&k).copied().unwrap_or(0.0)) - top(k);
                        let height = if k < foot.column { whole_column } else { foot.y - top(k) }.max(0.0);
                        // (…across from where the first column is, the box moved to where the content box starts: `Placing::contents`)
                        flows.push(Row { across: -plan.column_x(0, strip_rtl), foot: Place { column: 0, y: whole_column }, ..row(index + k, at, whole_column) });
                        let longest = own.longer.get(&k).map_or(whole_column, |longer| longer - top(k));
                        cut.stretches.push(stretch(at, Place { column: place.column + k, y: top(k) }, if k <= foot.column { height } else { longest }, k == 0));
                        if k <= foot.column {
                            rows.push(Row { stretches: vec![Stretch { from, ended: from, extent: height, ..whole }], spanner: true, parted: k == 0 && spanner.parted, ..row(index + k, at, height) });
                            at += height;
                            from = (from + height).min(end);
                        }
                    }
                    // (…the last of them what a box that shows nothing past its end goes on in further ones with)
                    let put = |at: Place| (index + at.column.min(flows.len() - 1), Place { column: 0, y: at.y - top(at.column) });
                    let id = spanner.lane.as_ref().map_or(0, |lane| lane.id);
                    let lane = LaneCut { id, column: 0, last: own.last, end: None, foot: end, held: None, cut: own };
                    lanes.extend(Cut { lanes: vec![lane], ..Cut::of(Vec::new()) }.placed(&flows, &put));
                    place = Place { column: place.column + foot.column, y: foot.y + spanner.margin };
                }
                Part::Content(section, to, last) => {
                    let left = (top + most - at).max(0.0);
                    if room(place) <= EPS && place.y > EPS && left > EPS && section.end > section.from + EPS {
                        if first {
                            cut.pushed = true;
                            return cut;
                        }
                        place = Place { column: place.column + 1, y: 0.0 };
                        cut.first.get_or_insert(0);
                    }
                    let fills = *last && n.breaks & FILL_AUTO != 0;
                    let one = left.min(room(place).max(0.0));
                    // (…"auto" fills the columns one after the other, in a height it has: the content before a spanner is balanced
                    // whatever it says, and of no height there is nothing to fill — Chrome's and Firefox's one long column)
                    let filled = fills && one.is_finite();
                    let around = around.as_ref();
                    let lengths = around.map(|around| RowLengths { count: plan.count, from: 0, first: one, around, at: place.column, last: None, trying: false, held: rows.is_empty() && !first }.within(left));
                    let whole = lengths.map(|lengths| section.cut_all(Lengths::Rows(lengths)));
                    let wrapped = lengths.zip(whole).map(|(lengths, whole)| (lengths, lengths.place(whole.last).0, whole));
                    if let Some((lengths, _, whole)) = &wrapped {
                        // (…something of one piece at the start of it that the column has no room for, or no good place to break)
                        if whole.stretches.first().is_some_and(|s| lengths.place(s.at.column).0 > 0) {
                            cut.lacks = cut.lacks.min(whole.lacks).min(section.whole(section.from) - one).max(1.0);
                            if first {
                                cut.pushed = true;
                                return cut;
                            }
                            if place.y > EPS {
                                place = Place { column: place.column + 1, y: 0.0 };
                                cut.first.get_or_insert(0);
                                continue;
                            }
                        }
                    }
                    let (heights, lengths, own): (Vec<f64>, Option<RowLengths>, Cut) = match wrapped {
                        Some((lengths, wraps, whole)) if wraps > 0 => {
                            (cut.worst, cut.lacks) = (cut.worst.max(whole.worst), cut.lacks.min(whole.lacks));
                            cut.first.get_or_insert(whole.worst);
                            let reach = section.row_reach(&whole, &lengths, wraps, *to);
                            let mut heights: Vec<f64> = (0..wraps).map(|k| lengths.row_height(k)).enumerate().map(|(k, height)| if height.is_finite() { height } else { reach[k].1 }).collect();
                            let room = lengths.row_height(wraps);
                            let (height, own) = if fills {
                                (if is_auto(n.height) || room.is_infinite() { room.min(reach[wraps].1) } else { room }, whole)
                            } else {
                                section.balance_last(&lengths, wraps, reach[wraps].0 / plan.count as f64, room)
                            };
                            heights.push(height);
                            // (…the rows as many as they were, the last as tall as it came to)
                            (heights, Some(RowLengths { last: Some((wraps, height)), ..lengths }), own)
                        }
                        whole => {
                            let whole = whole.map(|whole| whole.2);
                            let (height, own) = if fills {
                                // (…a height nothing but a bound gives them no more than the content is long)
                                let longest = section.runs(*to, false).map(|(length, _)| length).fold(0.0, f64::max);
                                let height = if is_auto(n.height) { one.min(longest) } else { one };
                                (height, whole.unwrap_or_else(|| section.cut_all(Lengths::Even(height))))
                            } else {
                                section.balanced(plan.count, *to, one)
                            };
                            // (…a bad break between two of its own columns as one between two of those around: Chrome)
                            if around.is_some() && own.worst > 0 {
                                (cut.worst, cut.lacks) = (cut.worst.max(own.worst), cut.lacks.min(own.lacks));
                                cut.first.get_or_insert(own.worst);
                            }
                            (vec![height], None, own)
                        }
                    };
                    let before = rows.len();
                    let put = |at: Place| lengths.map_or((index, at), |lengths| {
                        let (row, column) = lengths.place(at.column);
                        (index + row, Place { column, ..at })
                    });
                    // (…past the last margin before a spanner, where a box that starts with that starts)
                    let foot = put(own.stretches.last().map_or(Place { column: 0, y: 0.0 }, |s| {
                        let end = s.at.down((section.end - s.from).max(0.0));
                        let (margin, room) = (if *last { 0.0 } else { to - section.end }, s.extent - end.y);
                        if margin > EPS && room <= EPS && end.column + 1 < plan.count { Place { column: end.column + 1, y: 0.0 } } else { end.down(margin.min(room).max(0.0)) }
                    }));
                    let end = put(Place { column: own.last, y: 0.0 });
                    let mut longest = heights.clone();
                    own.longer.iter().for_each(|(&k, &longer)| {
                        let longest = &mut longest[put(Place { column: k, y: 0.0 }).0 - index];
                        *longest = longest.max(longer);
                    });
                    for (k, &height) in heights.iter().enumerate() {
                        // (…one that goes on in the next to the end of all its columns)
                        let whole = Place { column: plan.count - 1, y: height };
                        let own = index + k;
                        let foot = if own < foot.0 { whole } else if own == foot.0 { foot.1 } else { Place { column: 0, y: 0.0 } };
                        rows.push(Row { count: if own == end.0 { end.1.column + 1 } else { plan.count }, foot, filled, ..row(own, at, height) });
                        let place = if k == 0 { place } else { Place { column: place.column + k, y: 0.0 } };
                        cut.stretches.push(stretch(at, place, longest[k], k == 0));
                        at += height;
                    }
                    place = if heights.len() == 1 { place.down(heights[0]) } else { Place { column: place.column + heights.len() - 1, y: heights[heights.len() - 1] } };
                    lanes.extend(own.placed(&rows[before..], &put));
                    let own = in_rows(&rows[before..], put_stretches(&own.stretches, 0, &put));
                    rows.truncate(before);
                    rows.extend(own);
                }
            }
            next = parts.next();
        }
        cut.last = cut.stretches.iter().map(|s| s.at.column).fold(place.column, usize::max);
        cut.stretches.iter().filter(|s| around.is_some_and(|around| s.extent > around.of(s.at.column) + EPS)).for_each(|s| {
            let longer = cut.longer.entry(s.at.column).or_insert(0.0);
            *longer = longer.max(s.extent);
        });
        let height = if is_auto(n.height) { self.strip.least() } else { *most };
        let spare = around.map_or(0.0, |around| (around.of(place.column) - place.y).min(top + height - at).max(0.0));
        cut.rows = Some(Rc::new(CutRows { rows, lanes, end: place, spare }));
        cut
    }
    // Where each row is and everything in it — those of a container in the columns of another at `outs`.
    fn used(&self, cut: &CutRows, outs: Option<&[[f64; 2]]>) -> UsedColumns {
        let strip = self.strip;
        let out = |row: &Row| {
            let [across, down] = outs.map_or([0.0; 2], |outs| outs[row.index]);
            Row { at: exact(row.at + down), across: row.across + across, ..row.clone() }
        };
        let lanes: Vec<CutLane> = cut.lanes.iter().map(|l| CutLane { rows: l.lane.rows.iter().map(out).collect(), ..l.lane.clone() }).collect();
        // (…which of those each flow is)
        let ids: rustc_hash::FxHashMap<usize, usize> = cut.lanes.iter().enumerate().map(|(k, l)| (l.id, k)).collect();
        let mut keys: Vec<(usize, usize, Option<f64>)> = strip.keys.iter().filter_map(|&(key, id, fills)| Some((key, *ids.get(&id)?, fills))).collect();
        keys.sort_by_key(|k| k.0);
        let Asked { plan, flow, most } = strip.asked;
        let mut used = UsedColumns {
            plan, flow, most, rtl: strip.n.from_right(), nested: Vec::new(), broken: outs.map(|_| cut.spare), left: strip.n.bl + strip.n.pl, rows: cut.rows.iter().map(out).collect(),
            lanes, keys, lines: strip.lines.clone(), spanners: strip.across.clone(), raised: strip.raised.clone(), cloned: strip.cloned.clone(),
        };
        let nests: rustc_hash::FxHashMap<usize, &Sections> = self.parts.iter().map(|part| part.section()).flat_map(|(lane, section)| {
            // (…a spanner's own columns with those in it)
            let own = lane.zip(section.and_then(|section| section.nest.as_deref()));
            own.into_iter().chain(section.into_iter().flat_map(|section| section.nests()))
        }).collect();
        let nested = cut.lanes.iter().zip(&used.lanes).filter_map(|(l, lane)| {
            let (rows, places) = l.nest.as_ref()?;
            let nest = nests.get(&l.id)?;
            let course = Course { rows: &lane.rows, ..used.course() };
            let outs: Vec<[f64; 2]> = places.iter().map(|&(row, place, from)| course.moved((row - lane.rows[0].index, place), from)).collect();
            Some((nest.strip.of - strip.of, on_deep_stack(|| nest.used(rows, Some(&outs)))))
        }).collect();
        used.nested = nested;
        used
    }
}
impl<'a> Section<'a> {
    // The containers in it that are cut with it, by the flow each is the content of.
    fn nests(&self) -> Vec<(usize, &Sections<'a>)> {
        let mut nests = Vec::new();
        for (fork, lanes) in &self.forks {
            for (lane, section) in fork.lanes.iter().zip(lanes) {
                match &section.nest {
                    Some(nest) => nests.push((lane.id, &**nest)),
                    None => nests.extend(on_deep_stack(|| section.nests())),
                }
            }
        }
        nests
    }
    // How long what is in the columns of each row up to `last` is, all of them together and the longest, the flow `foot` long.
    fn row_reach(&self, cut: &Cut, lengths: &RowLengths, last: usize, foot: f64) -> Vec<(f64, f64)> {
        let mut rows = vec![(0.0, 0.0_f64); last + 1];
        for (column, length) in cut.column_reach(foot) {
            let row = &mut rows[lengths.place(column).0.min(last)];
            *row = (row.0 + length, row.1.max(length));
        }
        rows
    }
    // The least height, from `height` up and no more than `most`, that row `last` of these `lengths` holds all of what is left in,
    // as `balanced` finds the one of a single row.
    fn balance_last(&self, lengths: &RowLengths, last: usize, height: f64, most: f64) -> (f64, Cut) {
        let mut height = height.min(most);
        let longest = most.min(self.whole(self.from).max(self.reach() - self.from));
        let mut steps = 0;
        loop {
            let tried = RowLengths { last: Some((last, height)), trying: true, ..*lengths };
            let cut = self.cut_all(Lengths::Rows(tried));
            let over = cut.longer.iter().filter(|(k, _)| tried.place(**k).0 >= last).map(|(_, longer)| longer - height).fold(0.0, f64::max);
            let over = Some(over).filter(|&over| over > EPS);
            let settled = tried.place(cut.last).1 < lengths.count && cut.worst == 0 && over.is_none();
            let lacks = cut.lacks.min(self.spills(&cut, 0, [(last + 1) * lengths.count - lengths.from, lengths.count], height));
            let lacks = over.map_or(lacks, |over| over.min(lacks));
            if settled || height >= longest || !lacks.is_finite() || self.budget.spent() {
                return (height, cut);
            }
            steps += 1;
            height = (height + if steps > FINE_STEPS { lacks.max(longest / FINE_STEPS as f64) } else { lacks }).min(most);
        }
    }
    // How far down it and what is beside it go.
    fn reach(&self) -> f64 {
        self.forks.iter().map(|f| f.0.reach).fold(self.end, f64::max)
    }
}

// How many times a strip is cut again for the boxes the breaks took past their `max-height`: once for them all, but where
// columns balanced anew take another past its own.
const CAPPED_TRIES: usize = 8;
// Cuts container `i`'s strip, just laid out — `flow` down it, its last margin with it — into `plan`'s columns, in a content
// box that may be `most` tall (infinitely so where nothing bounds it): what the content comes to in them.
#[cold]
#[inline(never)]
pub(super) fn break_columns(i: usize, n: &Input, plan: ColumnPlan, flow: f64, most: f64, inputs: &[Cell<Input>], children: &[Vec<usize>], boxes: &mut [Box]) -> f64 {
    let top = n.bt + n.pt;
    let mut depth = 0;
    let mut capped = Capped::default();
    let mut tries = 0;
    let (used, [highest, lowest]) = loop {
        let strip = Strip::of(i, Asked { plan, flow, most }, depth, &capped, inputs, children, boxes);
        let renewed = strip.nests.is_empty();
        let budget = Budget { left: Cell::new(if renewed { MOST_PIECES } else { NESTED_WORK }), renewed };
        let sections = Sections::of(&strip, &budget);
        let cut = sections.cut(0.0, 0.0, false, None);
        if budget.spent() {
            depth = MOST_NESTED;
            continue;
        }
        let Some(cut) = cut.rows else { return 0.0 };
        let used = sections.used(&cut, None);
        let mut past = Vec::new();
        if tries < CAPPED_TRIES {
            strip.past_bounds(&used, &mut past);
        }
        if !past.is_empty() {
            capped.extend(past);
            tries += 1;
            continue;
        }
        let cuts = cut.lanes.iter().enumerate().map(|(k, l)| (l.id, k)).collect();
        let baselines = [(used.rows.first(), false), (used.rows.last(), true)].map(|(row, last)| used.course().baseline(&strip.flow, &cuts, row, last));
        break (used, baselines);
    };
    let height = used.rows.last().map_or(0.0, |r| r.at + r.height - top);
    let course = used.course();
    let b = &mut boxes[i];
    b.first_baseline = b.first_baseline.map(|y| highest.map_or(course.down(y), |highest| highest.min(course.down(y))));
    for y in [&mut b.last_baseline, &mut b.inline_block_baseline] {
        *y = y.map(|y| lowest.map_or(course.down(y), |lowest| lowest.max(course.down(y))));
    }
    store_columns(i, Some(used));
    exact(height)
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
    fn cloned(&self, record: usize) -> Option<Cloned> {
        let at = self.cloned.binary_search_by_key(&record, |c| c.0).ok()?;
        Some(self.cloned[at].1)
    }
    fn waited(&self, record: usize) -> Option<f64> {
        let at = self.raised.binary_search_by_key(&record, |r| r.0).ok()?;
        Some(self.raised[at].1)
    }
    // How far each column is down all of them one after the other in one, `from` where the first is, the spanners between them
    // no part of that.
    fn feet(&self, from: f64) -> Vec<Vec<f64>> {
        let count = self.rows.iter().chain(self.lanes.iter().flat_map(|l| &l.rows)).map(|r| r.index + 1).fold(0, usize::max);
        let mut feet = vec![vec![from]; count];
        let mut before = from;
        let course = self.course();
        for r in &self.rows {
            feet[r.index] = (0..r.count).map(|column| {
                let foot = before;
                if !r.spanner {
                    before += course.extent(r, column);
                }
                foot
            }).collect();
        }
        feet
    }
    // The gaps between the columns, where the rules are (CSS Multi-column 1 §4), as tall as the row — the last row's to `bottom`,
    // where the container's content box ends.
    fn gaps(&self, bottom: f64) -> Vec<[f64; 4]> {
        let gap = self.plan.gap;
        let last = self.rows.len().saturating_sub(1);
        let end = |r: &Row| self.broken.map_or(bottom - r.at, |spare| r.height + spare);
        let rows = self.rows.iter().enumerate().filter(|(_, r)| !r.spanner).map(|(k, r)| (r, if k == last { r.height.max(end(r)) } else { r.height }));
        rows.flat_map(|(r, height)| (1..r.count).map(move |k| {
            let x = self.left + r.across + self.plan.column_x(k, self.rtl);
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
    // …a box there that is no spanner, which is in the first column where one is.
    fn beside(&self, at: (usize, usize), y: f64) -> [f64; 2] {
        let (row, place) = self.put(at, y);
        [exact(self.column(&self.rows[row], place.column)), self.moved((row, place), y)[1]]
    }
    fn across(&self, row: &Row, column: usize) -> f64 {
        if row.spanner { row.across } else { self.column(row, column) }
    }
    fn column(&self, row: &Row, column: usize) -> f64 {
        row.across + self.used.plan.column_x(column, self.used.rtl)
    }
    fn down(&self, y: f64) -> f64 {
        y + self.shift(y)[1]
    }
    // How far down a column of `row` its content goes: the height of one only flows beside this one are in.
    fn extent(&self, row: &Row, column: usize) -> f64 {
        let first = row.stretches.partition_point(|s| s.at.column < column);
        row.stretches[first..].iter().take_while(|s| s.at.column == column).map(|s| s.extent).reduce(f64::max).unwrap_or(row.height)
    }
    // How tall a box is that goes from `top` to `bottom` of the strip: to the end of every column it goes on from.
    fn length(&self, [top, bottom]: [f64; 2]) -> f64 {
        let ((first, start), (last, end)) = (self.put(self.locate(top), top), self.end(bottom));
        if (first, start.column) >= (last, end.column) {
            return bottom - top;
        }
        let full: f64 = (first..=last).filter(|&k| !self.rows[k].spanner).flat_map(|k| {
            let r = &self.rows[k];
            let from = if k == first { start.column } else { 0 };
            (from..if k == last { end.column } else { r.count }).map(move |column| self.extent(r, column))
        }).sum();
        full - start.y + end.y
    }
    // The row what ends at `y` does in: one the flow went on in after a wait, too, right where that starts.
    fn row_ended(&self, y: f64) -> usize {
        let starts = self.rows.partition_point(|r| r.stretches[0].from <= y + EPS).max(1) - 1;
        (0..=starts).rev().find(|&k| self.rows[k].stretches[0].joined || self.rows[k].stretches[0].from < y - EPS).unwrap_or(0)
    }
    // Where a box that ends at `y` does,
    fn end(&self, y: f64) -> (usize, Place) {
        if self.waited.is_some_and(|waited| y < waited - EPS) {
            return self.put(self.locate(y - 2.0 * EPS), y);
        }
        let row = self.row_ended(y);
        // (…a spanner's end is no end of anything before it)
        let row = if self.rows[row].spanner { (0..row).rev().find(|&k| !self.rows[k].spanner).unwrap_or(row) } else { row };
        let r = &self.rows[row];
        let at = end_in(&r.stretches, y);
        // (…in the margin a spanner after the row, or a break with it, took)
        let cut = self.rows.get(row + 1).is_some_and(|next| next.stretches[0].from <= y + EPS);
        (row, if cut { Place { y: at.y.min(self.extent(r, at.column)), ..at } } else { at })
    }
    fn column_at(&self, (row, stretch): (usize, usize)) -> (usize, usize) {
        let r = &self.rows[row];
        (r.index, r.stretches[stretch].at.column)
    }
    // The last column box `rect` is in: the row, by index, and which one there — the first after a spanner it ends with, and one
    // of no height right before a spanner the one before that.
    fn ends(&self, rect: [f64; 4]) -> (usize, usize) {
        let at = self.locate(rect[1]);
        let bottom = rect[1] + rect[3];
        let start = match self.rows[at.0].spanner {
            true if at.0 > 0 && rect[3] == 0.0 => (self.rows[at.0 - 1].index, self.rows[at.0 - 1].foot.column),
            _ => self.column_at(at),
        };
        let end = self.end(bottom);
        let own = [start, (self.rows[end.0].index, end.1.column)];
        let after = self.rows.iter().rev().find(|r| r.stretches[0].from < bottom - EPS).filter(|r| r.spanner).map(|r| (r.index + 1, 0));
        own.into_iter().chain(after).max().unwrap_or_default()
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
    // — but for the edges there of the boxes around it, `clones`.
    fn pieces(&self, [x, y, w, h]: [f64; 4], clones: &Clones) -> Vec<[f64; 4]> {
        let at = self.locate(y);
        let r = &self.rows[at.0];
        // (…one of no height right after a spanner that nothing follows, below that)
        if r.spanner && h == 0.0 && r.height > EPS && y >= r.stretches[0].from + r.height - EPS {
            return vec![[x + self.column(r, 0), r.at + r.height, w, 0.0]];
        }
        let last = self.row_ended(y + h).max(at.0);
        let content = |rows: std::ops::Range<usize>| rows.rev().find(|&k| !self.rows[k].spanner);
        // (…of one that starts with a spanner or ends with one, one of no height on that side of it, where the content around
        // it breaks: Chrome and Firefox)
        let start = match self.rows[at.0].spanner {
            true if at.0 > 0 && !self.rows[at.0 - 1].spanner => (at.0 - 1, self.rows[at.0 - 1].foot),
            true => (at.0, Place { column: 0, y: 0.0 }),
            false => self.put(at, y),
        };
        if !self.rows[last].spanner {
            return self.between(x, w, start, self.end(y + h), clones);
        }
        // (…and none after it of one of no height right before a spanner)
        if h == 0.0 && r.height > EPS && y <= r.stretches[0].from + EPS {
            return if start.0 < at.0 { self.between(x, w, start, start, clones) } else { vec![[x + self.column(r, 0), r.at, w, 0.0]] };
        }
        let row = content(start.0..last).unwrap_or(start.0);
        let mut pieces = self.between(x, w, start, if self.rows[row].spanner { start } else { (row, self.rows[row].foot) }, clones);
        pieces.extend(self.parted(x, w, row..last));
        pieces.push([x + self.column(&self.rows[last], 0), self.rows[last].at + self.rows[last].height, w, 0.0]);
        pieces
    }
    // …the ones of no height between the spanners of `rows`, where the edge of a box is.
    fn parted(&self, x: f64, w: f64, rows: std::ops::Range<usize>) -> impl Iterator<Item = [f64; 4]> + '_ {
        self.rows[rows.start..=rows.end].windows(2).filter(|r| r[0].spanner && r[1].spanner && r[1].parted).map(move |r| [x + self.column(&r[0], 0), r[0].at + r[0].height, w, 0.0])
    }
    // …of one between two places in the columns, where it goes past the spanners between two rows.
    fn between(&self, x: f64, w: f64, start: (usize, Place), end: (usize, Place), clones: &Clones) -> Vec<[f64; 4]> {
        let ((mut row, mut at), end) = (start, if end < start { start } else { end });
        let mut clones = Cow::Borrowed(clones);
        let mut pieces = Vec::new();
        loop {
            let r = &self.rows[row];
            let last = (row, at.column) == (end.0, end.1.column);
            // (…the edges the next column starts with, or none where the flow has nothing in it)
            let broken = |column: usize| if clones.0.is_empty() { None } else { r.stretches.iter().find(|s| s.at.column == column).map(|s| s.from) };
            let next = broken(at.column + 1);
            let foot = if last { end.1.y } else if row < end.0 && at.column >= r.foot.column { if at.column == r.foot.column { r.foot.y } else { 0.0 } } else { self.extent(r, at.column) };
            pieces.push([x + self.column(r, at.column), r.at + at.y, w, (foot - if last { 0.0 } else { next.map_or(0.0, |y| clones.foot(y)) } - at.y).max(0.0)]);
            if last {
                return pieces;
            }
            if let (Some(next), Some(s)) = (next, r.stretches.iter().rfind(|s| s.at.column == at.column)) {
                clones = then(clones, next, s.full());
            }
            at = Place { column: at.column + 1, y: next.map_or(0.0, |y| clones.head(y)) };
            if row < end.0 && at.column >= r.count {
                let Some(next) = (row + 1..=end.0).find(|&k| !self.rows[k].spanner) else { return pieces };
                pieces.extend(self.parted(x, w, row..next));
                (row, at.column) = (next, 0);
            }
        }
    }
    // The baseline of the highest first line of the columns of `row`, or of the `last` one of all, in the container: the first
    // row's is the container's first and the last row's its last (CSS Box Alignment 3 §9.1).
    fn baseline(&self, flow: &Flow, cuts: &rustc_hash::FxHashMap<usize, usize>, row: Option<&Row>, last: bool) -> Option<f64> {
        let row = row.filter(|r| !r.spanner)?;
        let least = if last { f64::max } else { f64::min };
        fn within(course: Course, flow: &Flow, cuts: &rustc_hash::FxHashMap<usize, usize>, at: usize, least: fn(f64, f64) -> f64) -> Option<f64> {
            let own = flow.paragraphs.iter().flat_map(|(lines, _)| lines.iter()).filter_map(|l| {
                let (row, line) = course.put(course.locate(l[0]), l[0]);
                let r = &course.rows[row];
                (r.index == at && !r.spanner).then_some(r.at + line.y + l[2] - l[0])
            });
            let beside = flow.forks.iter().flat_map(|f| &f.lanes).filter_map(|l| {
                let course = cuts.get(&l.id).map_or(course, |&k| Course { rows: &course.used.lanes[k].rows, ..course });
                on_deep_stack(|| within(course, &l.flow, cuts, at, least))
            });
            own.chain(beside).reduce(least)
        }
        within(*self, flow, cuts, row.index, least)
    }
    // The columns an out-of-flow box at `rect` of the strip is in, where the ones its containing block starts in are filled one
    // after the other: that box from `top` to `bottom` of the strip, which is at `end`, it is as far down them from its top —
    // or, `hung`, up from its bottom — as it is from there on the strip, whatever the breaks between left empty, or starts where
    // it is `put`, its static position, in as many more as it needs.
    fn filled_from(&self, [top, bottom]: [f64; 2], end: (usize, Place), rect: [f64; 4], [hung, spans]: [bool; 2], put: Option<(usize, Place)>) -> Option<(Vec<Row>, f64)> {
        // (…one that starts with a spanner in the row before that)
        let started = self.locate(top);
        let (at, start) = if self.rows[started.0].spanner { self.locate_end(top) } else { started };
        // (…the rows to the next spanner: the container's own, which one of its flows may be in fewer of)
        let own = self.used.rows.iter().position(|r| r.index == self.rows[at].index).map_or(&self.rows[at..], |k| &self.used.rows[k..]);
        let rows = &own[..own.iter().take_while(|r| !r.spanner && r.height > EPS).count()];
        let (first, last) = (rows.first()?, rows.last()?);
        // How far down the columns, one under the other, those of each row start, and a place in them is.
        let mut feet = Vec::with_capacity(rows.len());
        rows.iter().fold(0.0, |foot, r| {
            feet.push(foot);
            foot + r.count as f64 * r.height
        });
        let down = |row: usize, at: Place| feet.get(row).map(|foot| foot + at.column as f64 * rows[row].height + at.y);
        let inside = |(row, place): (usize, Place)| {
            let row = self.rows[row].index.checked_sub(first.index)?;
            down(row, Place { y: place.y.min(rows.get(row)?.height), ..place })
        };
        let from = inside(self.put((at, start), top))?;
        // (…right at its top, where that is past all of it: `past_spanners`)
        let ends = if top >= bottom - EPS { Some(from) } else { inside(end) };
        let put = put.and_then(|(row, place)| down(self.rows.get(row)?.index.checked_sub(first.index)?, place));
        let to = match put {
            Some(put) => put,
            // (…and one past the end of the box, down from that; one wholly above it, up from its top)
            None if hung && rect[1] + rect[3] > top + EPS || rect[1] >= bottom - EPS => ends.unwrap_or_else(|| down(0, first.foot).unwrap_or(0.0)) + rect[1] - bottom,
            None => from + rect[1] - top,
        };
        // (…as far as its other inset leaves it, where it is as tall as both do)
        let height = ends.filter(|_| spans).map_or(rect[3], |ends| (ends - (bottom - rect[1] - rect[3]) - to).max(0.0));
        if !last.filled && (ends.is_none() || to < (from / first.height).floor() * first.height - EPS) {
            return None;
        }
        // (…from the column `to` is in, or the one the box around starts in, and as many more in the last row as it needs)
        let column = |at: f64| {
            let row = feet.partition_point(|&foot| foot <= at).max(1) - 1;
            (row, ((at - feet[row]) / rows[row].height).floor().max(0.0) as usize)
        };
        let (mut row, mut k) = column((to + if height > EPS { EPS } else { -EPS }).max(from));
        let mut at = rect[1] + feet[row] + k as f64 * rows[row].height - to;
        let mut stretches: Vec<(usize, Stretch)> = Vec::new();
        loop {
            let r = &rows[row];
            stretches.push((r.index, Stretch { from: at, at: Place { column: k, y: 0.0 }, extent: r.height, joined: false, ended: at, to: f64::INFINITY }));
            (at, k) = (at + r.height, k + 1);
            if at >= rect[1] + height - EPS || stretches.len() >= MOST_COLUMNS {
                break;
            }
            if k >= r.count && row + 1 < rows.len() {
                (row, k) = (row + 1, 0);
            }
        }
        let [from, to] = [stretches.first()?, stretches.last()?].map(|s| s.0 - first.index);
        let mut filled = in_rows(&rows[from..=to], stretches);
        filled.iter_mut().for_each(|r| r.count = r.count.max(r.stretches.last().map_or(0, |s| s.at.column + 1)));
        Some((filled, height))
    }
    // The place of a box of no height at `y`, which one at a break is before,
    fn locate_end(&self, y: f64) -> (usize, usize) {
        let (row, stretch) = self.locate(y);
        // (…one right before a spanner too)
        if let Some(before) = self.rows[..row].iter().rposition(|r| !r.spanner && r.stretches[0].from.is_finite()).filter(|&k| self.rows[row].spanner && self.rows[k + 1..=row].iter().all(|r| y <= r.stretches[0].from + EPS)) {
            return (before, self.rows[before].stretches.len() - 1);
        }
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
// Where a box that starts at `top` of the strip goes on after the `spanners` it starts with: what an inset puts down from its top
// comes after the ones before it (Chrome and Firefox).
fn past_spanners(top: f64, spanners: impl Iterator<Item = [f64; 2]>) -> f64 {
    spanners.fold(top, |from, [start, end]| if start <= from + EPS && end > from { end } else { from })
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
    let mut used = with_store(|s| std::mem::take(&mut s.used)).unwrap_or_default();
    // (…one that ends in the columns around it as it is cut there, whatever the ones around those made of it before)
    let mut broken: rustc_hash::FxHashMap<usize, usize> = Default::default();
    for i in used.keys().copied().collect::<Vec<_>>() {
        for (at, nested) in used.get_mut(&i).map(|used| std::mem::take(&mut used.nested)).unwrap_or_default() {
            used.insert(i + at, nested);
            broken.insert(i + at, broken.get(&i).copied().unwrap_or(i));
        }
    }
    let (mut stitched, left) = (Vec::new(), Cell::new(MOST_PIECES));
    for (&i, used) in used.iter().rev() {
        let n = inputs[i].get();
        let frame = frame_of(&n, &boxes[i]);
        let mut placing = Placing { of: i, root: i + 1, frame, used, lane: None, waited: None, reached: None, feet: used.feet(0.0), until: f64::INFINITY, clones: Clones::default(), left: &left, broken: &broken, inputs, children, boxes, strips: Default::default(), stitched: &mut stitched };
        placing.lines(i, &n, 0.0, [0.0; 2]);
        let b = placing.boxes[i];
        placing.boxes[i].line_rect = b.line_rect.map(|r| placing.line_rect(r, &b, &b, [0.0; 2]));
        placing.contents(i, 0.0, [0.0; 2], false);
        let gaps = used.gaps(frame.size[1] - n.pb - n.bb).into_iter().map(|gap| frame.to_page(gap)).collect();
        with_store(|s| s.gaps.insert(i, gaps));
    }
    let (pieces, gaps) = with_store(|s| (std::mem::take(&mut s.pieces), std::mem::take(&mut s.gaps))).unwrap_or_default();
    LaidColumns { pieces: pieces.into_iter().collect(), gaps: gaps.into_iter().collect(), stitched }
}
// Where on the strip a box in pieces was, from where to where, in which flow and after what wait, and the place its end is at.
#[derive(Clone, Copy)]
struct Strips {
    across: [f64; 2],
    end: (usize, Place),
    lane: Option<usize>,
    waited: Option<f64>,
}
// What an out-of-flow box comes after in the flow of the box it is in: nothing, where that starts, itself at the
// end of a column or not, or what ends there, a box after
// what it waited for.
#[derive(Clone, Copy)]
enum Behind {
    Nothing(f64, bool),
    Spanner(f64),
    Box(f64, Option<f64>),
}
struct Placing<'a> {
    of: usize,
    // The first box of what is placed: all in the container, or an out-of-flow box in columns of its own.
    root: usize,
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
    // The last column anything in the box being placed is in: the row, by index, and which one there.
    reached: Option<(usize, usize)>,
    // Where a box around ends that shows nothing past that: what is there stays with its end.
    until: f64,
    // The boxes around the one being placed whose edges each column repeats.
    clones: Clones,
    // How many more pieces the boxes may be in.
    left: &'a Cell<usize>,
    // The containers that end in the columns of another, which are placed with all that is in them (`UsedColumns::nested`), each
    // with the outermost of those around it.
    broken: &'a rustc_hash::FxHashMap<usize, usize>,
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
        let mut behind = Some(Behind::Nothing(top, ended));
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
                let reached = self.reached;
                self.out_of_flow(c, &n, rect, rel, after || ended, behind);
                self.reached = reached;
            } else if n.out_of_flow == OOF_LEGEND {
                // (…the container's own is in its border, off the strip)
                if i != self.of {
                    self.whole_at(c, rect, own, rect[1], self.course().shift(rect[1]));
                }
            } else if n.spans() {
                let k = self.used.spanners.iter().position(|s| s.0 == c - self.of);
                // (…moved by its own offsets, and by none of a relative box it is in, inline or not: Chrome and Firefox — all
                // in one move, which cuts a box in it that hangs from the columns into them)
                let around = k.map_or([0.0; 2], |_| [rel[0] + n.chain_shift[0], rel[1] + n.chain_shift[1]]);
                let own = [own[0] - around[0], own[1] - around[1]];
                let across = k.map_or(0.0, |k| self.used.left + self.used.spanners[k].1 - rect[0]);
                if self.used.lane(outside(c - self.of)).is_some() {
                    self.whole(c, [across - around[0], -around[1]]);
                    self.block(c, &n, [rect[0] + across, rect[1], rect[2], rect[3]], own, false, false);
                } else {
                    // (…in its own row, where one of no height is where the next starts too)
                    let row = k.and_then(|k| self.used.rows.iter().filter(|r| r.spanner).nth(k));
                    let [row, down] = row.map_or_else(|| self.course().shift(rect[1]), |r| [r.across, r.at - r.stretches[0].from].map(exact));
                    self.whole(c, [across + row - around[0], down - around[1]]);
                }
            } else if lines && n.float_kind == 0 {
                // (…an atomic inline, with its line)
                let line = self.line_at(i, top, middle);
                self.whole_at(c, rect, own, line, self.course().shift(line));
            } else if rect[1] >= self.until - EPS {
                let y = self.until - 2.0 * EPS;
                self.whole_at(c, rect, own, y, self.course().shift(y));
            } else if self.is_whole(c, &n) {
                let shift = if ends { self.course().end_shift(rect[1]) } else { self.course().shift(rect[1]) };
                self.whole_at(c, rect, own, rect[1], shift);
            } else {
                self.block(c, &n, rect, own, ends, after_break && !ends && self.course().room_at(rect[1]) > EPS && self.led(c, rect[1]));
            }
            if in_flow(&n) && !lines {
                let end = rect[1] + rect[3];
                behind = Some(if n.spans() { Behind::Spanner(end) } else { Behind::Box(end, self.waited) });
            }
        }
        (self.lane, self.waited) = (around, waited);
    }
    // Whether box `c` is of one piece: a multi-column container is where no column ends in it.
    fn is_whole(&self, c: usize, n: &Input) -> bool {
        rigid(n) || n.multicol() && !self.broken.contains_key(&c)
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
        n.display == DISPLAY_BLOCK && !rigid(&n) && !n.multicol() && n.breaks & AVOID_INSIDE == 0 && n.pt + n.bt == 0.0 && self.children[c].iter().find(|&&k| in_flow(&self.inputs[k].get())).is_some_and(|&k| self.empty(k, y) || self.led(k, y))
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
        let beside = self.used.lane(outside(c - self.of)).and_then(|(lane, fills)| Some((self.used.lanes[lane].end?, fills?))).filter(|_| !self.course().holds(rect)).map(|((row, end), fills)| {
            let row = self.rows().iter().position(|r| r.index == row).unwrap_or(0);
            (row, self.course().before(row, end, fills))
        });
        let (around_it, own_edges) = (self.clones.0.len(), self.used.cloned(c - self.of));
        self.clones.0.extend(own_edges.map(|own| Cloned { placed: true, ..own }));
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
            self.course().between(rect[0], rect[2], self.course().put(self.course().locate(rect[1]), rect[1]), end, &self.clones)
        } else {
            self.pieces(rect)
        };
        self.clones.0.truncate(around_it);
        // (…the height it is given in the columns alone, what is in it past that after a spanner or not)
        if !is_auto(n.height) && self.rows().iter().any(|r| r.spanner && r.stretches[0].from >= rect[1] - EPS && r.stretches[0].from < rect[1] + rect[3] - EPS) {
            let mut left = n.border_height(n.height).max(n.least_height());
            pieces.iter_mut().for_each(|p| {
                p[3] = p[3].min(left);
                left -= p[3];
            });
        }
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
        // (…what is in it by itself, where it is)
        let around = self.lane;
        let reached = self.reached.take();
        let own = if ends { self.course().column_at(self.course().locate_end(rect[1])) } else { self.course().ends(rect) };
        if let Some((lane, _)) = self.used.lane(inside(c - self.of)).filter(|_| !ends) {
            (self.lane, self.waited, self.reached) = (Some(lane), None, Some(self.used.lanes[lane].last));
        }
        let settled = self.broken.contains_key(&c);
        if !settled {
            self.lines(c, n, rect[1], rel);
        }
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
        b.line_rect = was.line_rect.map(|[left, top, right, bottom]| {
            let [dx, dy] = [was.x - b.x, was.y - b.y];
            if settled { [left + dx, top + dy, right + dx, bottom + dy] } else { self.line_rect([left, top, right, bottom], &was, &b, rel) }
        });
        let top = if ends || led { self.stitch_end(rect[1]) } else { self.stitch(rect[1]) };
        // (…its lines from the top of the first to the foot of the last)
        let content = was.line_rect.filter(|_| !settled).map(|[l, t, r, b]| {
            let [x, y, w, h] = self.on_strip([was.x + l, was.y + t, r - l, b - t], rel);
            let (first, last) = (self.line_at(c, rect[1], y), self.line_at(c, rect[1], y + h - 2.0 * EPS));
            let from = self.stitch(first) + y - first;
            let [x, y, w, h] = self.on_page([x, from, w, self.stitch(last) + y + h - last - from], rel);
            [x, y, x + w, y + h]
        });
        let flat = self.on_page([rect[0], top, rect[2], pieces.iter().map(|p| p[3]).sum()], rel);
        self.stitched.push((c, Stitched { rect: flat, content, open: true }));
        self.boxes[c] = b;
        let pieces = self.kept(pieces);
        if pieces.len() > 1 {
            let pieces = pieces.iter().map(|&p| self.on_page(p, rel)).collect();
            with_store(|s| s.pieces.insert(c, pieces));
        }
        if settled {
            (self.lane, self.waited) = (around, None);
        }
        let clones = self.clones.clone();
        self.clones.0.extend(own_edges);
        // (…in a flow beside what follows the box, whose own height is given)
        if self.lane != around && self.lane.is_some_and(|lane| self.used.lanes[lane].end.is_none()) {
            self.clones.0.iter_mut().for_each(|c| c.given = true);
        }
        on_deep_stack(|| if settled { self.settled(c + 1, c) } else { self.contents(c, rect[1], rel, ends || led) });
        self.clones = clones;
        (self.until, self.lane) = (until, around);
        // The box is in every column what is in it reaches, of no height past its own end: Chrome and Firefox.
        let reach = self.reached.filter(|_| !clips(n) && !settled).map_or(own, |reach| reach.max(own));
        if reach > own {
            self.further(c, rect, rel, pieces, own, reach);
        }
        self.reached = reached.max(Some(reach));
    }
    // Box `c`, in `pieces` to column `own` of a row, in the columns after that to `last` too.
    fn further(&mut self, c: usize, rect: [f64; 4], rel: [f64; 2], mut pieces: Vec<[f64; 4]>, own: (usize, usize), last: (usize, usize)) {
        let course = self.course();
        let past: Vec<[f64; 4]> = course.rows.iter().filter(|r| (own.0..=last.0).contains(&r.index) && !r.spanner).flat_map(|r| {
            let from = if r.index == own.0 { own.1 + 1 } else { 0 };
            (from..if r.index == last.0 { last.1 + 1 } else { r.count }).map(move |column| [rect[0] + course.across(r, column), r.at, rect[2], 0.0])
        }).collect();
        if past.is_empty() {
            return;
        }
        pieces.extend(self.kept(past));
        let [x, y, w, h] = self.on_page(union(&pieces), rel);
        let b = &mut self.boxes[c];
        b.line_rect = b.line_rect.map(|[l, t, r, u]| [l + b.x - x, t + b.y - y, r + b.x - x, u + b.y - y]);
        [b.x, b.y, b.w, b.h] = [x, y, w, h];
        let pieces = pieces.into_iter().map(|p| self.on_page(p, rel)).collect();
        with_store(|s| s.pieces.insert(c, pieces));
    }
    // What is in box `c`, placed in columns of its own: the out-of-flow boxes an inset puts against a box before record `root`
    // are left.
    fn settled(&mut self, root: usize, c: usize) {
        for &k in &self.children[c] {
            let n = self.inputs[k].get();
            if !n.placed_after() || self.placed_in(root, &n) {
                on_deep_stack(|| self.settled(root, k));
            } else if !(is_auto(n.inset_top) && is_auto(n.inset_bottom)) {
                let b = &self.boxes[k];
                self.out_of_flow(k, &n, self.on_strip([b.x, b.y, b.w, b.h], [0.0; 2]), [0.0; 2], false, None);
            }
        }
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
            return self.course().pieces(rect, &self.clones);
        }
        let shown = (self.until - y).max(0.0);
        let mut pieces = if shown > EPS { self.course().pieces([x, y, w, shown], &self.clones) } else {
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
                *rows = rows.iter().flat_map(|&[at, x, y, w, h, hang, first]| {
                    let own = table.get(at as usize).map_or(0.0, |b| b.rel_y);
                    let rel = [rel[0], rel[1] + own];
                    let rect = self.on_strip([x, y, w, h], rel);
                    if n.display == DISPLAY_TEXT_BLOCK {
                        let [dx, dy] = crate::writing_modes::physical_vec(self.frame.wm, self.course().shift(self.line_at(i, top, rect[1] + rect[3] / 2.0)));
                        return vec![[at, x + dx, y + dy, w, h, hang, first]];
                    }
                    self.kept(self.course().pieces(rect, &self.clones)).into_iter().map(|r| {
                        let [x, y, w, h] = self.on_page(r, rel);
                        [at, x, y, w, h, hang, first]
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
    fn out_of_flow(&mut self, c: usize, n: &Input, mut rect: [f64; 4], rel: [f64; 2], after: bool, behind: Option<Behind>) {
        // (…at its static position at the end of what it comes `after`, where a break is there)
        let hangs = after && n.static_corner == 0 && is_auto(n.inset_top) && is_auto(n.inset_bottom);
        let column = |course: Course, y: f64| if behind.is_some() { course.beside(course.locate(y), y) } else { course.shift(y) };
        let place = if hangs { self.course().beside(self.course().locate_end(rect[1]), rect[1]) } else { column(self.course(), rect[1]) };
        let inset = !(is_auto(n.inset_top) && is_auto(n.inset_bottom));
        let outermost = self.broken.get(&self.of).copied().unwrap_or(self.of);
        let near = self.placed_in(self.root, n);
        if !near && inset && (self.root != self.of + 1 || outermost != self.of) {
            return;
        }
        // (…one at its static position goes on in the columns that is in, wherever in them its containing block is)
        if !near && (inset || !self.placed_in(outermost + 1, n)) {
            // (…across with what it comes after, or the box it starts, wherever an inset puts it down)
            let across = match behind {
                Some(Behind::Nothing(at, true)) if inset => self.course().beside(self.course().locate_end(at), at)[0],
                Some(Behind::Nothing(at, false)) if inset => column(self.course(), at)[0],
                Some(Behind::Spanner(end)) if inset => column(self.course(), end - EPS)[0],
                Some(Behind::Box(end, waited)) if inset => {
                    let course = self.course_of(self.lane, waited);
                    course.moved(course.end(end), end)[0]
                }
                _ => place[0],
            };
            return self.hang(c, n, [across, place[1]]);
        }
        let around = self.strips.get(&(n.cb_index.max(0) as usize)).filter(|_| near).copied();
        if let Some(Strips { across: mut around, end, lane, waited }) = around {
            if !hangs {
                self.waited = waited;
            }
            let course = self.course_of(lane, waited);
            let [from_top, from_bottom] = [n.inset_top, n.inset_bottom].map(|inset| !is_auto(inset));
            if from_top {
                let spanners = self.used.rows.iter().filter(|r| r.spanner).zip(&self.used.spanners).filter(|(_, s)| (n.cb_index.max(0) as usize + 1..c).contains(&(s.0 + self.of)));
                let past = past_spanners(around[0], spanners.map(|(r, _)| [r.stretches[0].from, r.stretches[0].from + r.height]));
                let [dx, dy] = crate::writing_modes::physical_vec(self.frame.wm, [0.0, past - around[0]]);
                (self.boxes[c].x, self.boxes[c].y) = (self.boxes[c].x + dx, self.boxes[c].y + dy);
                rect[1] += past - around[0];
                around[0] = past;
            }
            let put = (!from_top && !from_bottom && n.static_corner == 0).then(|| {
                let own = self.course();
                let at = own.locate(rect[1]);
                own.put(if hangs || own.rows[at.0].spanner { own.locate_end(rect[1]) } else { at }, rect[1])
            });
            let spans = from_top && from_bottom && is_auto(n.height);
            if let Some((filled, height)) = course.filled_from(around, end, rect, [from_bottom && !from_top, spans], put) {
                let rect = [rect[0], rect[1], rect[2], height];
                let (inputs, children) = (self.inputs, self.children);
                let mut feet = self.feet.clone();
                for r in &filled {
                    feet[r.index] = (0..r.count).map(|k| self.feet[r.index][0] + k as f64 * r.height).collect();
                }
                let used = UsedColumns { rows: filled, lanes: Vec::new(), keys: Vec::new(), lines: Vec::new(), spanners: Vec::new(), raised: Vec::new(), cloned: Vec::new(), nested: Vec::new(), ..*self.used };
                let mut placing = Placing { of: self.of, root: c, frame: self.frame, used: &used, lane: None, waited: None, reached: None, feet, until: self.until, clones: Clones::default(), left: self.left, broken: self.broken, inputs, children, boxes: &mut *self.boxes, strips: std::mem::take(&mut self.strips), stitched: &mut *self.stitched };
                if placing.is_whole(c, n) { placing.whole_at(c, rect, rel, rect[1], placing.course().shift(rect[1])) } else { placing.block(c, n, rect, rel, false, false) }
                self.strips = placing.strips;
                return self.settled(c, c);
            }
        }
        let at = if n.static_corner == STATIC_CORNER_MARKER { rect[1] + rect[3] / 2.0 } else { rect[1] };
        let around = around.map(|around| around.across);
        // (…but whole at the end of the box it is placed in, right before a spanner)
        let beside = around.is_some_and(|[_, bottom]| rect[1] >= bottom - EPS && self.rows().iter().any(|r| r.spanner && r.stretches[0].from >= rect[1] - EPS && r.stretches[0].from < rect[1] + rect[3] - EPS));
        if !self.is_whole(c, n) && !beside && self.course().pieces(rect, &self.clones).len() > 1 {
            return self.block(c, n, rect, rel, false, false);
        }
        // (…and one that reaches out of that box from the column of the edge it does over: balanced columns are as long as it
        // needs in Chrome and Firefox)
        let at = around.map_or(at, |[top, bottom]| at.min(bottom - 2.0 * EPS).max(top));
        self.whole_at(c, rect, rel, at, if hangs { place } else { column(self.course(), at) });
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
        with_store(|s| s.pieces.get_mut(&c).into_iter().chain(s.gaps.get_mut(&c)).flatten().for_each(|r| {
            r[0] += dx;
            r[1] += dy;
        }));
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

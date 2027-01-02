// CSS Grid 2: the grid a container declares (`GridSpec`, which the walk writes into the pass's `grids` stream and the
// layout reads back from there), where its items go in it (§8, `Placement`), the sizing of its tracks (§11 and §12,
// `size_tracks`: one algorithm, columns and rows alike), the tracks a SUBGRID has of it (§9, `Handed`), and the
// container's layout (`measure_grid`).
//
// Not modelled: a subgrid of another writing mode than its grid's, which is laid out as `none` (`walk/grid.rs` `subgridded`).
use super::*;
use std::rc::Rc;

// ── the stream ───────────────────────────────────────────────────────────────────────────────────────────────────

// A track's MIN or MAX sizing function (§7.2) as the stream carries it, `[kind, value, px]`: a fraction of the
// container's size in that axis is `value` beside the constant `px` of a linear `calc()`, a comparison function its
// program's offset in the pass's math table, an `fr` its flex factor. `fit-content(<cap>)` is a max of one of the three
// capped kinds.
pub(crate) type Side = [f64; 3];
pub(crate) const SIDE_LENGTH: f64 = 0.0;
pub(crate) const SIDE_PERCENT: f64 = 1.0;
pub(crate) const SIDE_MATH: f64 = 2.0;
pub(crate) const SIDE_AUTO: f64 = 3.0;
pub(crate) const SIDE_MIN_CONTENT: f64 = 4.0;
pub(crate) const SIDE_MAX_CONTENT: f64 = 5.0;
pub(crate) const SIDE_FLEX: f64 = 6.0;
pub(crate) const SIDE_FIT_LENGTH: f64 = 7.0;
pub(crate) const SIDE_FIT_PERCENT: f64 = 8.0;
pub(crate) const SIDE_FIT_MATH: f64 = 9.0;

// Where a named line stands: before the template's track of that index, its auto repeat counted as ONE copy; at that
// offset into every copy of the repeat; or at that line of the explicit grid however many copies there are (a
// `grid-template-areas` one).
pub(crate) const NAME_IN_TEMPLATE: f64 = 0.0;
pub(crate) const NAME_IN_REPEAT: f64 = 1.0;
pub(crate) const NAME_OF_AREA: f64 = 2.0;

// An `auto-fill` / `auto-fit` repeat's kind, 0 where the template has none. (A subgrid's is of its LINES' names, §7.2.8.)
pub(crate) const REPEAT_FILL: f64 = 1.0;
pub(crate) const REPEAT_FIT: f64 = 2.0;

// One axis of a grid container, as the walk reads it off the style.
#[derive(Default)]
pub(crate) struct AxisSpec {
    // The template's tracks, its auto repeat as one copy — starting at `repeat[0]`, `repeat[1]` long, of kind `repeat[2]`.
    pub(crate) tracks: Vec<[Side; 2]>,
    pub(crate) repeat: [f64; 3],
    // The tracks `grid-template-areas` makes at least — a subgrid's, how many lines its `subgrid` names, its auto repeat
    // as one copy.
    pub(crate) areas: usize,
    // `grid-auto-columns` / `grid-auto-rows`; none for `auto`.
    pub(crate) auto: Vec<[Side; 2]>,
    // The gap, `[px, fraction, program]` — a NaN px a subgrid's `normal` one, which is its grid's.
    pub(crate) gap: [f64; 3],
    // The named lines an item names, or a subgrid may: `[name, where, index]`, an area's two one after the other.
    pub(crate) names: Vec<[f64; 3]>,
}
// One of an item's two lines in an axis (§8.3): `[span, number, name]` — all 0 for `auto`, the number 0 for a name
// alone, the name 0 for none.
pub(crate) type Line = [f64; 3];
#[derive(Default)]
pub(crate) struct GridSpec {
    // `grid-auto-flow`: whether it fills column by column, and whether it goes back for the holes it left.
    pub(crate) by_column: bool,
    pub(crate) dense: bool,
    // Whether each axis is a SUBGRID's of the grid the container is an item of (§9), which hands it its tracks there.
    pub(crate) subgrid: [bool; 2],
    // Columns, then rows.
    pub(crate) axes: [AxisSpec; 2],
    // …and each item's lines, `[column start, column end, row start, row end]`.
    pub(crate) items: Vec<[Line; 4]>,
}
const GRID_HEAD: usize = 4;
// …the head's value that says whether an out-of-flow box names lines of the grid (`AreaSpec`), 0 until one does.
pub(crate) const GRID_HOLDS_AREAS: usize = 2;
const GRID_SUBGRID: usize = 3;
const AXIS_HEAD: usize = 10;
const TRACK_STRIDE: usize = 6;
const NAME_STRIDE: usize = 3;
const ITEM_STRIDE: usize = 12;
impl GridSpec {
    pub(crate) fn write(&self, out: &mut Vec<f64>) {
        out.extend([self.by_column as u8 as f64, self.dense as u8 as f64, 0.0, (self.subgrid[0] as u8 | (self.subgrid[1] as u8) << 1) as f64]);
        for axis in &self.axes {
            out.extend([axis.tracks.len() as f64, axis.auto.len() as f64, axis.names.len() as f64, axis.areas as f64]);
            out.extend(axis.repeat);
            out.extend(axis.gap);
            out.extend(axis.tracks.iter().chain(&axis.auto).flatten().flatten());
            out.extend(axis.names.iter().flatten());
        }
        out.extend(self.items.iter().flatten().flatten());
    }
}

// The lines an out-of-flow box names in the grid that is its containing block (`Input::area_start`): its columns' start and
// end, then its rows', each axis's beside the grid's named lines of those names.
pub(crate) type AreaSpec = [([Line; 2], Vec<[f64; 3]>); 2];
pub(crate) fn write_area(area: &AreaSpec, out: &mut Vec<f64>) {
    for (lines, names) in area {
        out.extend(lines.iter().flatten());
        out.push(names.len() as f64);
        out.extend(names.iter().flatten());
    }
}
// …one axis of it, read back from the head of `stream`, and what comes after it.
fn read_area(stream: &[f64]) -> ([Line; 2], &[f64], &[f64]) {
    let line = |at: usize| [stream[at], stream[at + 1], stream[at + 2]];
    let (names, rest) = stream[7..].split_at(stream[6] as usize * NAME_STRIDE);
    ([line(0), line(3)], names, rest)
}

// One axis read back from the stream — and what the grid hands it, a subgrid's.
#[derive(Clone)]
struct Axis<'a> {
    head: &'a [f64],
    tracks: &'a [f64],
    auto: &'a [f64],
    names: &'a [f64],
    handed: Option<Rc<Handed>>,
}
struct Grid<'a> {
    by_column: bool,
    dense: bool,
    holds_areas: bool,
    axes: [Axis<'a>; 2],
    items: &'a [f64],
}
impl<'a> Grid<'a> {
    // The grid written at `at`, its `items` items, a subgrid's axes with what it is `handed`; None where the stream does not
    // hold it.
    fn read(stream: &'a [f64], at: usize, items: usize, handed: HandedAxes) -> Option<Grid<'a>> {
        let mut rest = stream.get(at..)?;
        let mut take = |n: usize| {
            let (taken, left) = rest.split_at_checked(n)?;
            rest = left;
            Some(taken)
        };
        let flow = take(GRID_HEAD)?;
        let mut axis = || {
            let head = take(AXIS_HEAD)?;
            Some(Axis { head, tracks: take(head[0] as usize * TRACK_STRIDE)?, auto: take(head[1] as usize * TRACK_STRIDE)?, names: take(head[2] as usize * NAME_STRIDE)?, handed: None })
        };
        let mut axes = [axis()?, axis()?];
        for (axis, handed) in axes.iter_mut().zip(handed) {
            axis.handed = handed;
        }
        Some(Grid { by_column: flow[0] != 0.0, dense: flow[1] != 0.0, holds_areas: flow[GRID_HOLDS_AREAS] != 0.0, axes, items: take(items * ITEM_STRIDE)? })
    }
    fn line(&self, item: usize, axis: usize, end: usize) -> Line {
        let at = item * ITEM_STRIDE + (axis * 2 + end) * 3;
        [self.items[at], self.items[at + 1], self.items[at + 2]]
    }
}
impl Axis<'_> {
    fn has_percentage(&self) -> bool {
        let sides = self.tracks.chunks_exact(3).chain(self.auto.chunks_exact(3));
        self.handed.is_none() && (self.head[8] != 0.0 || !self.head[9].is_nan() || sides.map(|side| side[0]).any(|kind| matches!(kind, SIDE_PERCENT | SIDE_MATH | SIDE_FIT_PERCENT | SIDE_FIT_MATH)))
    }
    // (…a subgrid's `normal` one 0 where it is no subgrid)
    fn gap(&self, basis: f64) -> f64 {
        let [px, frac, prog] = [self.head[7], self.head[8], self.head[9]];
        if px.is_nan() {
            return 0.0;
        }
        bounded(px + if frac != 0.0 { frac * basis } else { 0.0 }, math_ref(prog), basis).max(0.0)
    }
    // The auto repeat — where its copy starts and how long that is — where the template has one.
    fn repeat(&self) -> Option<(usize, usize)> {
        (self.head[6] != 0.0 && self.head[5] > 0.0).then(|| (self.head[4] as usize, self.head[5] as usize))
    }
    // How many copies of its auto repeat the template holds in an axis of `size` (§7.2.3.2): as many as fit a definite
    // size, or a definite maximum (`max`); else as few as reach a definite minimum (`min`); else one.
    fn copies(&self, Room { size, min, max }: Room, gap: f64) -> usize {
        let Some((start, len)) = self.repeat() else { return 0 };
        // (…a subgrid's as many as its lines leave room for beside the names it writes out)
        if let Some(handed) = &self.handed {
            return (handed.tracks.len() + 1).saturating_sub(self.head[3] as usize - len) / len;
        }
        let (basis, gap) = (size, units(gap));
        let fixed = |at: usize| {
            let t = Track::read(&self.tracks[at * TRACK_STRIDE..], basis);
            match (t.min, t.max) {
                (Min::Fixed(min), Max::Fixed(max)) => min.max(max),
                (_, Max::Fixed(max)) => max,
                (Min::Fixed(min), _) => min,
                _ => 0.0,
            }
        };
        let count = self.tracks.len() / TRACK_STRIDE;
        // How many `in_units` of the tracks come to `room`, a gap after the last counted on both sides.
        let reach = |room: f64, in_units: fn(f64) -> f64| {
            let copy: f64 = (start..start + len).map(|at| in_units(fixed(at)).max(1.0) + gap).sum();
            let rest: f64 = (0..start).chain(start + len..count).map(|at| in_units(fixed(at)) + gap).sum();
            (units(room) + gap - rest) / copy
        };
        let room = if is_auto(size) { max } else { size };
        // (…a track no more than a unit from its length: 33.33px ones fill 300px with 9, at most and at least, Chrome and Firefox)
        if !is_auto(room) {
            reach(room, units).floor().clamp(1.0, MAX_LINE as f64) as usize
        } else if !is_auto(min) && min > 0.0 {
            reach(min, units_up).ceil().clamp(1.0, MAX_LINE as f64) as usize
        } else {
            1
        }
    }
    // The explicit grid's tracks in this axis with `copies` copies of the auto repeat: how many the template makes, and
    // how many there are with the ones `grid-template-areas` adds.
    fn explicit(&self, copies: usize) -> [usize; 2] {
        if let Some(handed) = &self.handed {
            return [handed.tracks.len(); 2];
        }
        let literal = self.tracks.len() / TRACK_STRIDE;
        let template = self.repeat().map_or(literal, |(_, len)| literal - len + copies * len);
        [template, template.max(self.head[3] as usize)]
    }
    // The spec of track `at` of the implicit grid, counted from the explicit grid's first (a negative one before it):
    // the template's, else the auto tracks' list run through in both directions (§7.6).
    fn track(&self, at: i32, copies: usize, basis: f64) -> Track {
        let [template, _] = self.explicit(copies);
        if at >= 0 && (at as usize) < template {
            let at = at as usize;
            let literal = match self.repeat() {
                Some((start, len)) if at >= start + copies * len => at - (copies - 1) * len,
                Some((start, len)) if at >= start => start + (at - start) % len,
                _ => at,
            };
            return Track::read(&self.tracks[literal * TRACK_STRIDE..], basis);
        }
        let autos = self.auto.len() / TRACK_STRIDE;
        if autos == 0 {
            return Track { min: Min::Auto, max: Max::Auto };
        }
        // (…a track `grid-template-areas` alone makes is one of these too, the list counted from the first of them)
        let from = if at < 0 { at } else { at - template as i32 };
        Track::read(&self.auto[from.rem_euclid(autos as i32) as usize * TRACK_STRIDE..], basis)
    }
    // The lines the template and its areas name, `(name, line, whether an area's)`: an area's two one after the other.
    fn own_lines(&self, copies: usize) -> impl Iterator<Item = NamedLine> + '_ {
        let repeat = self.repeat();
        // (…a subgrid's names past its last line dropped, §7.2.8)
        let last = self.handed.as_ref().map_or(i32::MAX, |handed| handed.tracks.len() as i32);
        let lines = self.names.chunks_exact(NAME_STRIDE).flat_map(move |n| {
            let at = n[2] as i32;
            let (from, times, step) = match (n[1], repeat) {
                (NAME_IN_REPEAT, Some((start, len))) => (start as i32 + at, copies, len as i32),
                // (…after the repeat, which the index counts one copy of)
                (NAME_IN_TEMPLATE, Some((start, len))) if at as usize >= start + len => (at + (copies as i32 - 1) * len as i32, 1, 0),
                _ => (at, 1, 0),
            };
            (0..times as i32).map(move |k| (n[0], from + k * step, n[1] == NAME_OF_AREA))
        });
        lines.filter(move |&(_, line, area)| area || line <= last)
    }
    // …and those of the grid it is a subgrid of.
    fn named_lines(&self, copies: usize) -> impl Iterator<Item = NamedLine> + '_ {
        self.own_lines(copies).chain(self.handed.iter().flat_map(|handed| handed.names.iter().copied()))
    }
    // The lines of the explicit grid called `name`, in order.
    fn lines_named(&self, name: f64, copies: usize) -> Vec<i32> {
        let mut lines: Vec<i32> = self.named_lines(copies).filter(|n| n.0 == name).map(|n| n.1).collect();
        lines.sort_unstable();
        lines.dedup();
        lines
    }
}

// ── subgrids (§9) ────────────────────────────────────────────────────────────────────────────────────────────────

// A named line: its name, which one it is, and whether it is an area's.
type NamedLine = (f64, i32, bool);
// What a grid hands an item that is a SUBGRID of it in one axis: the tracks it spans there, in the subgrid's own order.
#[derive(Debug)]
pub(super) struct Handed {
    // …as they are specified, and whether they are of a definite size's (`by_baseline`)
    tracks: Vec<Track>,
    definite: bool,
    // …the gutter between them, which is the grid's gap before they are sized, and their sizes once they are
    gutter: f64,
    sizes: Option<Vec<f64>>,
    // …the lines the grid names there: "the subgridded lines automatically receive the explicitly-assigned line names
    // specified on the corresponding lines of the parent grid"
    names: Vec<NamedLine>,
    // …and, once the items are laid out, the most a member of each baseline-sharing group holds (`Laid::shims`).
    deepest: Option<Vec<f64>>,
}
// …in each axis.
pub(super) type HandedAxes = [Option<Rc<Handed>>; 2];
impl Handed {
    fn write(&self, key: &mut rustc_hash::FxHasher) {
        use std::hash::Hash;
        let bits = |v: &[f64]| v.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        self.tracks.iter().map(Track::bits).collect::<Vec<_>>().hash(key);
        (self.definite, self.gutter.to_bits()).hash(key);
        self.sizes.as_deref().map(bits).hash(key);
        self.deepest.as_deref().map(bits).hash(key);
        self.names.len().hash(key);
        self.names.iter().for_each(|(name, line, area)| (name.to_bits(), line, area).hash(key));
    }
}
// What the pass has handed its subgrids, by a key made of all of it: a kept measure whose record carries the same key was
// made with the same tracks, whichever pass that was in (and it holds what the subgrids in it were handed, for the pass it
// is put back in: `handed_to`).
thread_local! {
    static HANDED: std::cell::RefCell<rustc_hash::FxHashMap<u64, HandedAxes>> = Default::default();
}
fn hand(axes: HandedAxes) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut key = rustc_hash::FxHasher::default();
    for axis in &axes {
        axis.is_some().hash(&mut key);
        axis.iter().for_each(|axis| axis.write(&mut key));
    }
    let key = key.finish().max(1);
    HANDED.with(|handed| handed.borrow_mut().insert(key, axes));
    key
}
fn handed(key: u64) -> HandedAxes {
    if key == 0 { [None, None] } else { HANDED.with(|handed| handed.borrow().get(&key).cloned()).unwrap_or_default() }
}
// …what the subgrids among `records` have been, each by its key — and those handed to them again, in another pass.
pub(super) fn handed_to(records: &[Input]) -> Vec<(u64, HandedAxes)> {
    records.iter().map(|record| record.subgrid_tracks).filter(|&key| key != 0).map(|key| (key, handed(key))).collect()
}
pub(super) fn hand_again(kept: &[(u64, HandedAxes)]) {
    if !kept.is_empty() {
        HANDED.with(|handed| handed.borrow_mut().extend(kept.iter().cloned()));
    }
}

// ── placement (§8) ───────────────────────────────────────────────────────────────────────────────────────────────

// How far from the explicit grid's start a line may be (§6.5 lets an implementation clamp the implicit grid): Firefox's.
pub(crate) const MAX_LINE: i32 = 10_000;
// How many times a `repeat(<n>, …)` writes its `body` tracks out after `before` others: `n`, but no more than keep the
// explicit grid within the lines placement reaches (`MAX_LINE`, Firefox's: §6.5 lets an implementation clamp the grid) —
// `repeat(1000000000, 1px)` is otherwise a billion tracks. None at all once `before` has reached it. The tracks written
// after a repeat are not counted: there are no more of them than the declaration spells out, so they cannot multiply, and
// the explicit grid can pass the clamp by that many (Firefox clamps it whole).
pub(crate) fn repeat_copies(n: i32, before: usize, body: usize) -> usize {
    (n.max(1) as usize).min((MAX_LINE as usize).saturating_sub(before) / body.max(1))
}

// Where an item goes in one axis (§8.3): its start line and its span, or, placed automatically, its span alone.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    start: Option<i32>,
    len: i32,
}
impl Span {
    // …in a subgrid of `count` tracks, which has no implicit ones: "each grid item's grid area is clamped to the subgrid's
    // explicit grid" (§9), one outside it to its nearest track. (…one placed automatically along the major axis not before it
    // is, "hypothetical implicit grid lines [being] used to resolve placement as usual": `Placement::within`. Chrome and
    // Firefox.)
    fn within(self, count: i32) -> Span {
        let start = self.start.map(|start| start.clamp(0, count - 1));
        let end = self.start.map_or(count, |start| (start + self.len).min(count));
        Span { start, len: start.map_or(self.len.min(count), |start| (end - start).max(1)) }
    }
}
// Line `n`'s position among `lines`, the named ones, or among the `count + 1` there are; one past them an implicit line,
// which has every name (§8.3: "if not enough lines with that name exist, all implicit lines are assumed to have it").
fn line_at(n: i32, named: Option<&[i32]>, count: i32) -> i32 {
    let Some(named) = named else {
        return if n > 0 { n - 1 } else { count + 1 + n };
    };
    let have = named.len() as i32;
    if n > 0 {
        if n <= have { named[n as usize - 1] } else { count + n - have }
    } else if -n <= have {
        named[(have + n) as usize]
    } else {
        n + have
    }
}
// The line `n` named ones away from `from`, forwards or back.
fn span_to(from: i32, n: i32, named: Option<&[i32]>, count: i32, forwards: bool) -> i32 {
    let Some(named) = named else {
        return if forwards { from + n } else { from - n };
    };
    let mut at = from;
    for _ in 0..n {
        at = if forwards {
            named.iter().copied().find(|&l| l > at).unwrap_or((at + 1).max(count + 1))
        } else {
            named.iter().rev().copied().find(|&l| l < at).unwrap_or((at - 1).min(-1))
        };
    }
    at
}
fn item_span(axis: &Axis, start: Line, end: Line, copies: usize, count: i32) -> Span {
    let of = |[span, n, name]: Line| {
        let named = (name != 0.0).then(|| axis.lines_named(name, copies));
        (span != 0.0, n as i32, named, n == 0.0 && name == 0.0)
    };
    let (start, end) = (of(start), of(end));
    let line = |(_, n, named, _): &(bool, i32, Option<Vec<i32>>, bool)| line_at(if *n == 0 { 1 } else { *n }, named.as_deref(), count);
    let clamped = |start: i32, end: i32| {
        // (…lines the wrong way round swapped, and an end at its start dropped: §8.3.1)
        let (start, end) = if end < start { (end, start) } else { (start, end) };
        let start = start.clamp(-MAX_LINE, MAX_LINE - 1);
        Span { start: Some(start), len: (end.min(MAX_LINE) - start).max(1) }
    };
    let definite = |l: &(bool, i32, Option<Vec<i32>>, bool)| !l.0 && !l.3;
    match (definite(&start), definite(&end)) {
        (true, true) => clamped(line(&start), line(&end)),
        (true, false) => {
            let at = line(&start);
            clamped(at, if end.0 { span_to(at, end.1.max(1), end.2.as_deref(), count, true) } else { at + 1 })
        }
        (false, true) => {
            let at = line(&end);
            clamped(if start.0 { span_to(at, start.1.max(1), start.2.as_deref(), count, false) } else { at - 1 }, at)
        }
        // (…two spans leave the start's, and a span to a name with no line to count from is one track: §8.3.1)
        (false, false) => {
            let span = if start.0 { &start } else { &end };
            Span { start: None, len: if span.0 && span.2.is_none() { span.1.clamp(1, MAX_LINE) } else { 1 } }
        }
    }
}

// Which cells of the grid are taken, a row of bits at a time (in the auto-placement's own axes: its MAJOR one, which it
// moves on along, by its minor).
#[derive(Default)]
struct Taken {
    origin: [i32; 2],
    majors: Vec<Vec<u64>>,
}
impl Taken {
    fn free(&self, at: [i32; 2], len: [i32; 2]) -> bool {
        let minor = (at[1] - self.origin[1]) as usize;
        (at[0]..at[0] + len[0]).all(|major| {
            self.majors.get((major - self.origin[0]) as usize).is_none_or(|bits| {
                (minor..minor + len[1] as usize).all(|b| bits.get(b / 64).is_none_or(|word| word >> (b % 64) & 1 == 0))
            })
        })
    }
    // Whether the first `minors` cells of track `major` are all taken.
    fn full(&self, major: i32, minors: i32) -> bool {
        let bits = self.majors.get((major - self.origin[0]) as usize);
        bits.is_some_and(|bits| (0..minors as usize).all(|b| bits.get(b / 64).is_some_and(|word| word >> (b % 64) & 1 == 1)))
    }
    fn take(&mut self, at: [i32; 2], len: [i32; 2]) {
        let (major, minor) = ((at[0] - self.origin[0]) as usize, (at[1] - self.origin[1]) as usize);
        let end = minor + len[1] as usize;
        if self.majors.len() < major + len[0] as usize {
            self.majors.resize(major + len[0] as usize, Vec::new());
        }
        for bits in &mut self.majors[major..major + len[0] as usize] {
            if bits.len() < end.div_ceil(64) {
                bits.resize(end.div_ceil(64), 0);
            }
            for b in minor..end {
                bits[b / 64] |= 1 << (b % 64);
            }
        }
    }
}

// An item's tracks in one axis: the first, and how many.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Tracks {
    start: usize,
    len: usize,
}
impl Tracks {
    fn range(self) -> std::ops::Range<usize> {
        self.start..self.start + self.len
    }
}
// The implicit grid: its first track in each axis, counted from the explicit grid's, how many there are, and each
// item's cells in it (`[columns, rows]`).
struct Placement {
    origin: [i32; 2],
    count: [usize; 2],
    cells: Vec<[Tracks; 2]>,
}
impl Placement {
    // §8.5, with `copies` copies of each axis's auto repeat.
    fn of(grid: &Grid, copies: [usize; 2], items: usize) -> Placement {
        let explicit = [0, 1].map(|a| grid.axes[a].explicit(copies[a])[1] as i32);
        // The auto-placement's axes: it fills the MINOR one and moves on along the MAJOR.
        let axes = if grid.by_column { [0, 1] } else { [1, 0] };
        let spans: Vec<[Span; 2]> = (0..items)
            .map(|k| {
                [0, 1].map(|m| {
                    let a = axes[m];
                    let span = item_span(&grid.axes[a], grid.line(k, a, 0), grid.line(k, a, 1), copies[a], explicit[a]);
                    if grid.axes[a].handed.is_some() && (m == 1 || span.start.is_some()) { span.within(explicit[a]) } else { span }
                })
            })
            .collect();
        let bounds = |m: usize| {
            let lo = spans.iter().filter_map(|s| s[m].start).min().unwrap_or(0).min(0);
            let hi = spans.iter().filter_map(|s| s[m].start.map(|at| at + s[m].len)).max().unwrap_or(0).max(explicit[axes[m]]);
            (lo, hi)
        };
        let [(major_lo, mut major_hi), (minor_lo, mut minor_hi)] = [bounds(0), bounds(1)];
        // (…what nearly every grid is, its items all placed automatically a cell each: one after another)
        let filled = spans.iter().all(|s| *s == [Span { start: None, len: 1 }; 2]).then(|| minor_hi.max(1) as usize);
        if let Some(minors) = filled {
            let cells = (0..items)
                .map(|k| {
                    let mut cell = [Tracks { start: 0, len: 1 }; 2];
                    [cell[axes[0]].start, cell[axes[1]].start] = [k / minors, k % minors];
                    cell
                })
                .collect();
            let mut count = [0; 2];
            [count[axes[0]], count[axes[1]]] = [(major_hi as usize).max(items.div_ceil(minors)), if items == 0 { minor_hi as usize } else { minors }];
            return Placement { origin: [0; 2], count, cells }.within(grid);
        }
        let mut taken = Taken { origin: [major_lo, minor_lo], majors: Vec::new() };
        let mut at: Vec<Option<[i32; 2]>> = spans.iter().map(|s| s[0].start.zip(s[1].start).map(|(a, b)| [a, b])).collect();
        for (s, at) in spans.iter().zip(&at) {
            if let Some(at) = at {
                taken.take(*at, [s[0].len, s[1].len]);
            }
        }
        // …the items locked to a major track: each at the first place it fits there, past the ones before it (from the
        // start again where the flow is `dense`)
        let mut cursors: std::collections::HashMap<i32, i32> = std::collections::HashMap::new();
        for (s, at) in spans.iter().zip(at.iter_mut()).filter(|(s, at)| at.is_none() && s[0].start.is_some()) {
            let major = s[0].start.unwrap_or(0);
            let len = [s[0].len, s[1].len];
            let cursor = cursors.entry(major).or_insert(minor_lo);
            let mut minor = if grid.dense { minor_lo } else { *cursor };
            while !taken.free([major, minor], len) {
                minor += 1;
            }
            *cursor = minor + len[1];
            // (…a subgrid's no more than they were)
            if grid.axes[axes[1]].handed.is_none() {
                minor_hi = minor_hi.max(minor + len[1]);
            }
            taken.take([major, minor], len);
            *at = Some([major, minor]);
        }
        // …and the rest, in the minor tracks there are by now, as many as the longest of them at least
        for s in spans.iter().filter(|s| s[1].start.is_none()) {
            minor_hi = minor_hi.max(minor_lo + s[1].len);
        }
        let mut cursor = [major_lo, minor_lo];
        // (…a `dense` flow looking from the first major track with a cell left)
        let mut open = major_lo;
        for (s, at) in spans.iter().zip(at.iter_mut()).filter(|(_, at)| at.is_none()) {
            let len = [s[0].len, s[1].len];
            if grid.dense {
                while taken.full(open, minor_hi - minor_lo) {
                    open += 1;
                }
                cursor = [open, minor_lo];
            }
            if let Some(minor) = s[1].start {
                if minor < cursor[1] {
                    cursor[0] += 1;
                }
                cursor[1] = minor;
                while !taken.free(cursor, len) {
                    cursor[0] += 1;
                }
            } else {
                while cursor[1] + len[1] > minor_hi || !taken.free(cursor, len) {
                    cursor[1] += 1;
                    if cursor[1] + len[1] > minor_hi {
                        cursor = [cursor[0] + 1, minor_lo];
                    }
                }
            }
            taken.take(cursor, len);
            *at = Some(cursor);
            major_hi = major_hi.max(cursor[0] + len[0]);
        }
        let mut placed = Placement { origin: [0; 2], count: [0; 2], cells: vec![[Tracks { start: 0, len: 1 }; 2]; items] };
        for (m, (lo, hi)) in [(major_lo, major_hi), (minor_lo, minor_hi)].into_iter().enumerate() {
            placed.origin[axes[m]] = lo;
            placed.count[axes[m]] = (hi - lo) as usize;
            for (k, at) in at.iter().enumerate() {
                placed.cells[k][axes[m]] = Tracks { start: (at.map_or(lo, |at| at[m]) - lo) as usize, len: spans[k][m].len as usize };
            }
        }
        placed.within(grid)
    }
    // …in the tracks there are, where the grid is a subgrid: an item placed automatically past the last of them is in it.
    fn within(mut self, grid: &Grid) -> Placement {
        for (a, axis) in grid.axes.iter().enumerate() {
            let Some(handed) = &axis.handed else { continue };
            let count = handed.tracks.len();
            self.count[a] = count;
            for cell in &mut self.cells {
                let start = cell[a].start.min(count - 1);
                cell[a] = Tracks { start, len: cell[a].len.min(count - start) };
            }
        }
        self
    }
    // Which tracks of one axis there are, counted from the explicit grid's first: not the ones an `auto-fit` repeat made
    // and no item is in, which collapse with the gap beside them (§7.2.3.2) — the items' cells are counted without them
    // from here on.
    fn collapse(&mut self, axis: usize, spec: &Axis, copies: usize) -> Vec<i32> {
        let fit = spec.repeat().filter(|_| spec.head[6] == REPEAT_FIT).map(|(start, len)| start as i32..(start + copies * len) as i32);
        let mut kept: Vec<bool> = (0..self.count[axis]).map(|at| fit.as_ref().is_none_or(|fit| !fit.contains(&(at as i32 + self.origin[axis])))).collect();
        for cell in &self.cells {
            kept[cell[axis].range()].fill(true);
        }
        if kept.contains(&false) {
            let before: Vec<usize> = kept.iter().scan(0, |n, &kept| Some(std::mem::replace(n, *n + kept as usize))).collect();
            for cell in &mut self.cells {
                cell[axis].start = before[cell[axis].start];
            }
        }
        (0..self.count[axis]).filter(|&at| kept[at]).map(|at| at as i32 + self.origin[axis]).collect()
    }
}
// ── track sizing (§12) ───────────────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq)]
enum Min {
    Fixed(f64),
    Auto,
    MinContent,
    MaxContent,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Max {
    Fixed(f64),
    Auto,
    MinContent,
    MaxContent,
    // `fit-content(<cap>)`: `max-content` up to the cap.
    FitContent(f64),
    Flex(f64),
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Track {
    min: Min,
    max: Max,
}
impl Track {
    const fn fixed(size: f64) -> Track {
        Track { min: Min::Fixed(size), max: Max::Fixed(size) }
    }
    // What tells it from any other.
    fn bits(&self) -> [u64; 4] {
        let (min, least) = match self.min {
            Min::Fixed(v) => (0, v),
            Min::Auto => (1, 0.0),
            Min::MinContent => (2, 0.0),
            Min::MaxContent => (3, 0.0),
        };
        let (max, most) = match self.max {
            Max::Fixed(v) => (0, v),
            Max::Auto => (1, 0.0),
            Max::MinContent => (2, 0.0),
            Max::MaxContent => (3, 0.0),
            Max::FitContent(v) => (4, v),
            Max::Flex(v) => (5, v),
        };
        [min, least.to_bits(), max, most.to_bits()]
    }
    // A track of the stream in an axis `basis` long: a percentage of an indefinite one is `auto` (§7.2.1).
    fn read(spec: &[f64], basis: f64) -> Track {
        let resolved = |kind: f64, val: f64, px: f64| {
            let v = if kind == SIDE_PERCENT { val * basis + px } else { bounded(f64::NAN, val as u32, basis) };
            Some(v.max(0.0)).filter(|_| !is_auto(basis) && !v.is_nan())
        };
        let min = match spec[0] {
            SIDE_LENGTH => Min::Fixed(spec[1]),
            SIDE_PERCENT | SIDE_MATH => resolved(spec[0], spec[1], spec[2]).map_or(Min::Auto, Min::Fixed),
            SIDE_MIN_CONTENT => Min::MinContent,
            SIDE_MAX_CONTENT => Min::MaxContent,
            _ => Min::Auto,
        };
        let max = match spec[3] {
            SIDE_LENGTH => Max::Fixed(spec[4]),
            SIDE_PERCENT | SIDE_MATH => resolved(spec[3], spec[4], spec[5]).map_or(Max::Auto, Max::Fixed),
            SIDE_MIN_CONTENT => Max::MinContent,
            SIDE_MAX_CONTENT => Max::MaxContent,
            SIDE_FLEX => Max::Flex(spec[4]),
            SIDE_FIT_LENGTH => Max::FitContent(spec[4]),
            SIDE_FIT_PERCENT => Max::FitContent(resolved(SIDE_PERCENT, spec[4], spec[5]).unwrap_or(f64::INFINITY)),
            SIDE_FIT_MATH => Max::FitContent(resolved(SIDE_MATH, spec[4], spec[5]).unwrap_or(f64::INFINITY)),
            _ => Max::Auto,
        };
        Track { min, max }
    }
    fn flex(&self) -> Option<f64> {
        if let Max::Flex(factor) = self.max { Some(factor) } else { None }
    }
    fn intrinsic_min(&self) -> bool {
        !matches!(self.min, Min::Fixed(_))
    }
    fn intrinsic_max(&self) -> bool {
        !matches!(self.max, Max::Fixed(_) | Max::Flex(_))
    }
    // Whether its size asks anything of the items in it — a flexible one's also where there is no definite size to share.
    fn asks(&self, definite: bool) -> bool {
        self.intrinsic_min() || self.intrinsic_max() || (!definite && self.flex().is_some())
    }
    // Its size where its maximum alone says it (§11.1: what an item's layout is told of a row before the rows are sized).
    fn definite_max(&self) -> Option<f64> {
        match (self.min, self.max) {
            (Min::Fixed(min), Max::Fixed(max)) => Some(max.max(min)),
            (_, Max::Fixed(max)) => Some(max),
            _ => None,
        }
    }
    // The most an `fit-content()` one grows to.
    fn cap(&self) -> f64 {
        if let Max::FitContent(cap) = self.max { cap } else { f64::INFINITY }
    }
}

// What an item asks of the tracks it spans in an axis: its outer size at its minimum contribution (§12.5), its
// min-content and its max-content one.
#[derive(Clone, Copy, Debug)]
struct Contribution {
    tracks: Tracks,
    minimum: f64,
    min_content: f64,
    max_content: f64,
    // …of an edge of a subgrid (`Member::is_edge`): what its track holds at least, and no limit of it — items across that one
    // and others grow it as one with no item in it alone (Chrome and Firefox).
    is_edge: bool,
}
// What an axis is sized under: a layout, or the container's own min-content or max-content size.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Constraint {
    Layout,
    MinContent,
    MaxContent,
}
// The room an axis has: its size where that is definite (NaN = it is not), and the least and the most the container may
// be where it is not (NaN = no bound).
#[derive(Clone, Copy, Debug)]
struct Room {
    size: f64,
    min: f64,
    max: f64,
}

// `space` handed out over `shares` — each a room left to grow in and a weight — in proportion to the weights, one that is
// full out of it from there; `grown` takes what each got, and what no share had room for comes back.
fn share_out(mut space: f64, shares: &[(f64, f64)], grown: &mut [f64]) -> f64 {
    let mut open: Vec<usize> = (0..shares.len()).filter(|&k| shares[k].0 > 0.0 && shares[k].1 > 0.0).collect();
    while space > SPACE_EPS && !open.is_empty() {
        let weight: f64 = open.iter().map(|&k| shares[k].1).sum();
        let unit = open.iter().map(|&k| (shares[k].0 - grown[k]) / shares[k].1).fold(space / weight, f64::min);
        for &k in &open {
            grown[k] += unit * shares[k].1;
        }
        space -= unit * weight;
        open.retain(|&k| shares[k].0 - grown[k] > SPACE_EPS);
    }
    space.max(0.0)
}
// Below this, space left is the arithmetic's.
const SPACE_EPS: f64 = 1e-7;

// The steps §12.5 takes a group of spanning items through, in order.
#[derive(Clone, Copy, PartialEq)]
enum Step {
    IntrinsicMinimums,
    ContentMinimums,
    MaxContentMinimums,
    IntrinsicMaximums,
    MaxContentMaximums,
}
struct Sizing<'a> {
    tracks: &'a [Track],
    gap: f64,
    constraint: Constraint,
    base: Vec<f64>,
    limit: Vec<f64>,
    // (…a limit the step before took from infinity, which the next may grow on: §12.5's "infinitely growable")
    growable: Vec<bool>,
}
impl Sizing<'_> {
    fn gaps(&self, tracks: Tracks) -> f64 {
        self.gap * (tracks.len as f64 - 1.0)
    }
    // The largest the item's contribution may be where every track it spans has a fixed maximum.
    fn fixed_max(&self, tracks: Tracks) -> Option<f64> {
        self.tracks[tracks.range()].iter().map(|t| match t.max {
            Max::Fixed(max) => Some(max),
            Max::FitContent(cap) if cap.is_finite() => Some(cap),
            _ => None,
        }).sum::<Option<f64>>().map(|sum| sum + self.gaps(tracks))
    }
    // …its min-content or max-content one, "limited" by that and floored at its minimum (§12.5).
    fn limited(&self, item: &Contribution, size: f64) -> f64 {
        self.fixed_max(item.tracks).map_or(size, |max| size.min(max)).max(item.minimum)
    }
    // What an `auto` minimum asks for an item: its minimum contribution, or its limited min-content one where the grid is
    // sized under a constraint (§12.5) — but for an item of one track under a min-content one. Chrome, Firefox and WPT's
    // grid-aspect-ratio-027 have the track as narrow as that item may be: a `1fr` one round a scroll container is empty.
    fn at_least(&self, item: &Contribution) -> f64 {
        match self.constraint {
            Constraint::Layout => item.minimum,
            Constraint::MinContent if item.tracks.len == 1 => item.minimum,
            _ => self.limited(item, item.min_content),
        }
    }
    // §12.5: the base size and the growth limit of every track an item's content sizes — by the items in one track
    // each, then by the ones across more, the shorter spans first, then by those across a flexible one.
    fn resolve_intrinsic(&mut self, items: &[Contribution]) {
        for item in items.iter().filter(|item| item.tracks.len == 1) {
            let at = item.tracks.start;
            let track = self.tracks[at];
            if track.flex().is_some() {
                continue;
            }
            let base = match track.min {
                Min::Fixed(_) => 0.0,
                Min::MinContent => item.min_content,
                Min::MaxContent => item.max_content,
                Min::Auto => self.at_least(item),
            };
            self.base[at] = self.base[at].max(base);
            let limit = match track.max {
                _ if item.is_edge => continue,
                Max::MinContent => item.min_content,
                Max::Auto | Max::MaxContent | Max::FitContent(_) => item.max_content.min(track.cap()),
                Max::Fixed(_) | Max::Flex(_) => continue,
            };
            self.limit[at] = if self.limit[at].is_finite() { self.limit[at].max(limit) } else { limit };
        }
        self.lift_limits();
        let flexible = |item: &&Contribution| self.tracks[item.tracks.range()].iter().any(|t| t.flex().is_some());
        let (mut across_flex, mut across): (Vec<&Contribution>, Vec<&Contribution>) = items.iter().partition(|item| flexible(item));
        across.retain(|item| item.tracks.len > 1);
        across.sort_by_key(|item| item.tracks.len);
        for group in across.chunk_by(|a, b| a.tracks.len == b.tracks.len) {
            for step in [Step::IntrinsicMinimums, Step::ContentMinimums, Step::MaxContentMinimums, Step::IntrinsicMaximums, Step::MaxContentMaximums] {
                self.accommodate(group, step, false);
            }
        }
        across_flex.retain(|item| self.tracks[item.tracks.range()].iter().any(|t| t.flex().is_some() && t.intrinsic_min()));
        if !across_flex.is_empty() {
            for step in [Step::IntrinsicMinimums, Step::ContentMinimums, Step::MaxContentMinimums] {
                self.accommodate(&across_flex, step, true);
            }
        }
        for (limit, base) in self.limit.iter_mut().zip(&self.base) {
            if limit.is_infinite() {
                *limit = *base;
            }
        }
    }
    fn lift_limits(&mut self) {
        for (limit, base) in self.limit.iter_mut().zip(&self.base) {
            *limit = limit.max(*base);
        }
    }
    // One step of it: what each item of the group still asks for handed out over the tracks of its span the step is
    // about (§12.5.1), each track then grown by the most one item gave it. `flexible`: the flexible tracks alone, by
    // their flex factors.
    fn accommodate(&mut self, group: &[&Contribution], step: Step, flexible: bool) {
        let limits = matches!(step, Step::IntrinsicMaximums | Step::MaxContentMaximums);
        let under_max = self.constraint == Constraint::MaxContent;
        let affected = |t: &Track| {
            (!flexible || t.flex().is_some())
                && match step {
                    Step::IntrinsicMinimums => t.intrinsic_min(),
                    Step::ContentMinimums => matches!(t.min, Min::MinContent | Min::MaxContent),
                    Step::MaxContentMinimums => t.min == Min::MaxContent || (under_max && t.min == Min::Auto),
                    Step::IntrinsicMaximums => t.intrinsic_max(),
                    Step::MaxContentMaximums => matches!(t.max, Max::Auto | Max::MaxContent | Max::FitContent(_)),
                }
        };
        let mut planned: Vec<Option<f64>> = vec![None; self.tracks.len()];
        for item in group {
            let range = item.tracks.range();
            let tracks: Vec<usize> = range.clone().filter(|&at| affected(&self.tracks[at])).collect();
            if tracks.is_empty() {
                continue;
            }
            let size = match step {
                Step::IntrinsicMinimums => self.at_least(item),
                Step::ContentMinimums | Step::IntrinsicMaximums => item.min_content,
                Step::MaxContentMinimums if tracks.iter().any(|&at| self.tracks[at].min == Min::Auto) => self.limited(item, item.max_content),
                Step::MaxContentMinimums | Step::MaxContentMaximums => item.max_content,
            };
            let sized = |at: usize| if limits && self.limit[at].is_finite() { self.limit[at] } else { self.base[at] };
            let space = (size - range.map(sized).sum::<f64>() - self.gaps(item.tracks)).max(0.0);
            // …equally, or by the flex factors — all of it, or as much of it as they come to where that is under 1
            let factors: f64 = if flexible { tracks.iter().filter_map(|&at| self.tracks[at].flex()).sum() } else { 0.0 };
            let part = space * factors.min(1.0);
            let hand_out = |space: f64, room: &dyn Fn(usize) -> f64, grown: &mut [f64]| {
                let share = |part: f64, weight: &dyn Fn(usize) -> f64, grown: &mut [f64]| {
                    let shares: Vec<(f64, f64)> = tracks.iter().zip(&*grown).map(|(&at, grown)| (room(at) - grown, weight(at))).collect();
                    let mut more = vec![0.0; tracks.len()];
                    let left = share_out(part, &shares, &mut more);
                    grown.iter_mut().zip(more).for_each(|(grown, more)| *grown += more);
                    left
                };
                let part = part.min(space);
                let left = if part > 0.0 { share(part, &|at| self.tracks[at].flex().unwrap_or(0.0), grown) } else { 0.0 };
                share(space - part, &|_| 1.0, grown) + left
            };
            let cap = |at: usize| self.tracks[at].cap() - sized(at);
            // …up to each one's limit first, then past it: the base sizes of those whose maximum is the content's too, as
            // long as there is room in them, then all. (§12.5.1 has the tracks of the span that are NOT the step's grow to
            // their limits between the two, which neither Chrome nor Firefox does: their 110px item across
            // `minmax(10px, 30px) auto` leaves the second track 100px, and WPT's grid-gutters-and-flex-content-001 wants
            // that.)
            let limit = |at: usize| if !limits { (self.limit[at] - self.base[at]).min(cap(at)) } else if self.limit[at].is_infinite() || self.growable[at] { cap(at) } else { 0.0 };
            let mut grown = vec![0.0; tracks.len()];
            let mut left = hand_out(space, &limit, &mut grown);
            let content = |at: usize| match step {
                Step::MaxContentMinimums => matches!(self.tracks[at].max, Max::Auto | Max::MaxContent | Max::FitContent(_)),
                _ => self.tracks[at].intrinsic_max(),
            };
            if left > SPACE_EPS {
                left = hand_out(left, &|at| if content(at) { cap(at) } else { 0.0 }, &mut grown);
            }
            if left > SPACE_EPS && !limits {
                hand_out(left, &|_| f64::INFINITY, &mut grown);
            }
            for (&at, grown) in tracks.iter().zip(grown) {
                planned[at] = Some(planned[at].unwrap_or(0.0).max(grown));
            }
        }
        for (at, grown) in planned.into_iter().enumerate() {
            let Some(grown) = grown else { continue };
            if !limits {
                self.base[at] += grown;
            } else {
                let infinite = self.limit[at].is_infinite();
                self.limit[at] = if infinite { self.base[at] } else { self.limit[at] } + grown;
                self.growable[at] = infinite && step == Step::IntrinsicMaximums;
            }
        }
        self.lift_limits();
    }
    // §12.7.1, "find the size of an fr": what `space` is to one `fr` of the tracks in `range`, a flexible one whose base
    // size is more than its share treated as inflexible.
    fn fr_size(&self, tracks: Tracks, space: f64) -> f64 {
        let space = space - self.gaps(tracks);
        let mut inflexible = vec![false; tracks.len];
        loop {
            let (mut left, mut factors) = (space, 0.0);
            for (k, at) in tracks.range().enumerate() {
                match self.tracks[at].flex().filter(|_| !inflexible[k]) {
                    Some(factor) => factors += factor,
                    None => left -= self.base[at],
                }
            }
            let fr = left.max(0.0) / f64::max(factors, 1.0);
            let mut again = false;
            for (k, at) in tracks.range().enumerate() {
                if !inflexible[k] && self.tracks[at].flex().is_some_and(|factor| fr * factor < self.base[at] - SPACE_EPS) {
                    inflexible[k] = true;
                    again = true;
                }
            }
            if !again {
                return fr;
            }
        }
    }
}
// The sizes of `tracks` in `room`, `gap` apart, round `items` (§12.3 to §12.8). `stretch`: its `auto` tracks take up what
// is left of a definite size.
fn size_tracks(tracks: &[Track], gap: f64, items: &[Contribution], room: Room, constraint: Constraint, stretch: bool) -> Vec<f64> {
    let base: Vec<f64> = tracks.iter().map(|t| if let Min::Fixed(v) = t.min { v } else { 0.0 }).collect();
    let limit: Vec<f64> = tracks.iter().map(|t| if let Max::Fixed(v) = t.max { v } else { f64::INFINITY }).collect();
    let mut sizing = Sizing { tracks, gap, constraint, growable: vec![false; tracks.len()], base, limit };
    sizing.lift_limits();
    sizing.resolve_intrinsic(items);
    // §12.6, maximize: the room left to the tracks that may grow, equally — every one to its limit where the axis is
    // indefinite, past the `max-height` of the container as well: Chrome and Firefox (bugzilla 1990170, WPT
    // css/css-grid/layout-algorithm/grid-track-ignores-max-size-001.html), where the text has them grow in "the grid
    // container's inner size as limited by its max-width/height".
    let all = Tracks { start: 0, len: tracks.len() };
    let definite = !is_auto(room.size);
    if constraint != Constraint::MinContent && !tracks.is_empty() {
        let grows: Vec<(f64, f64)> = sizing.limit.iter().zip(&sizing.base).map(|(limit, base)| (limit - base, 1.0)).collect();
        let wanted: f64 = grows.iter().map(|g| g.0).sum();
        let free = if definite { wanted.min(room.size - total(&sizing.base, gap)) } else { wanted };
        let mut grown = vec![0.0; tracks.len()];
        share_out(free, &grows, &mut grown);
        for (base, grown) in sizing.base.iter_mut().zip(grown) {
            *base += grown;
        }
    }
    // §12.7, expand the flexible tracks: to the definite size, or to the largest share an item or a track's own base
    // asks for — and no smaller a grid than the least, nor a larger than the most, it may be.
    if constraint != Constraint::MinContent && tracks.iter().any(|t| t.flex().is_some()) {
        let fr = if definite {
            sizing.fr_size(all, room.size)
        } else {
            let of_tracks = tracks.iter().zip(&sizing.base).filter_map(|(t, base)| t.flex().map(|factor| base / factor.max(1.0)));
            let of_items = items.iter().filter(|item| tracks[item.tracks.range()].iter().any(|t| t.flex().is_some())).map(|item| sizing.fr_size(item.tracks, item.max_content));
            let fr = of_tracks.chain(of_items).fold(0.0, f64::max);
            let expanded: Vec<f64> = tracks.iter().zip(&sizing.base).map(|(t, base)| t.flex().map_or(*base, |factor| base.max(fr * factor))).collect();
            let size = total(&expanded, gap);
            if size < room.min {
                sizing.fr_size(all, room.min)
            } else if size > room.max {
                sizing.fr_size(all, room.max)
            } else {
                fr
            }
        };
        for (t, base) in tracks.iter().zip(sizing.base.iter_mut()) {
            if let Some(factor) = t.flex() {
                *base = base.max(fr * factor);
            }
        }
    }
    // §12.8, stretch the `auto` tracks.
    let autos = tracks.iter().filter(|t| t.max == Max::Auto).count();
    if stretch && constraint == Constraint::Layout && autos > 0 {
        let free = if definite { room.size } else { room.min } - total(&sizing.base, gap);
        if free > 0.0 {
            for (t, base) in tracks.iter().zip(sizing.base.iter_mut()) {
                if t.max == Max::Auto {
                    *base += free / autos as f64;
                }
            }
        }
    }
    sizing.base
}

// ── the container ────────────────────────────────────────────────────────────────────────────────────────────────

// The space before the first of `n` tracks and between each two, `(lead, between)`, as `justify-content` /
// `align-content` (`GRID_*`) distributes `free` of room (CSS Box Alignment 3 §5.3) — where there is none to share out,
// `space-between`, `space-around` and `space-evenly` fall back to the start: the first is `start`, the others `safe
// center`.
fn distribute(code: u8, free: f64, n: usize) -> (f64, f64) {
    let n = n as f64;
    if free < 0.0 && code & GRID_SAFE != 0 {
        return (0.0, 0.0);
    }
    match code & !GRID_SAFE {
        GRID_CENTER => (free / 2.0, 0.0),
        GRID_END => (free, 0.0),
        GRID_SPACE_BETWEEN if free > 0.0 && n > 1.0 => (0.0, free / (n - 1.0)),
        GRID_SPACE_AROUND if free > 0.0 => (free / (2.0 * n), free / n),
        GRID_SPACE_EVENLY if free > 0.0 => (free / (n + 1.0), free / (n + 1.0)),
        _ => (0.0, 0.0),
    }
}
// One axis of the grid, sized: its tracks and the gutter between them — the gap, and the space its content distribution
// puts there, which an item across two tracks is as much wider by (§11.1).
#[derive(Clone)]
struct Sized {
    tracks: Vec<f64>,
    // …where each starts
    starts: Vec<f64>,
    gutter: f64,
}
impl Sized {
    // …in `room` (NaN: none to distribute).
    fn new(tracks: Vec<f64>, gap: f64, room: f64, code: u8) -> Sized {
        let free = room - total(&tracks, gap);
        let (lead, between) = if is_auto(free) || tracks.is_empty() { (0.0, 0.0) } else { distribute(code, free, tracks.len()) };
        let gutter = gap + between;
        let sums = tracks.iter().scan(0.0, |sum, track| Some(std::mem::replace(sum, *sum + track)));
        let starts = sums.enumerate().map(|(at, sum)| lead + sum + gutter * at as f64).collect();
        Sized { tracks, starts, gutter }
    }
    fn area(&self, tracks: Tracks) -> f64 {
        // (…none where a subgrid's edges are more than the tracks at them)
        (self.tracks[tracks.range()].iter().sum::<f64>() + self.gutter * (tracks.len as f64 - 1.0)).max(0.0)
    }
}
// How long `tracks` are with `gap` between them.
fn total(tracks: &[f64], gap: f64) -> f64 {
    tracks.iter().sum::<f64>() + gap * (tracks.len() as f64 - 1.0).max(0.0)
}

// ── what the layout leaves ───────────────────────────────────────────────────────────────────────────────────────

// A grid container's tracks as the pass last laid it out with them, columns then rows: what `getComputedStyle` reports of
// its `grid-template-columns` / `grid-template-rows` (§7.2.6, resolved.rs `track_listing`) — and the first column and row of
// each of its items, by its node, what a `reading-flow` goes by (reading_flow.rs).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct UsedTracks {
    pub(crate) axes: [UsedAxis; 2],
    pub(crate) items: std::boxed::Box<[(f64, [usize; 2])]>,
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct UsedAxis {
    // The line the implicit grid starts at, counted from the explicit grid's first (negative where an item is placed
    // before it), and how many copies of the template's auto repeat the explicit grid holds.
    pub(crate) origin: i32,
    pub(crate) copies: usize,
    // …and, a subgrid's axis, how many lines of the grid it is an item of it spans (`GridSpec::subgrid`).
    pub(crate) subgrid: Option<usize>,
    // Every track's size, in px, from `origin` on — a collapsed one's 0 (§7.2.3.2).
    pub(crate) sizes: std::boxed::Box<[f64]>,
}
impl Laid<'_> {
    // …the tracks it is laid out with now, `sized`.
    fn used(&self, sized: [&Sized; 2]) -> UsedTracks {
        UsedTracks {
            axes: [0, 1].map(|a| {
                let lines = &self.lines[a];
                let mut sizes = vec![0.0; (lines.range[1] - lines.range[0]) as usize];
                for (&at, &size) in lines.at.iter().zip(&sized[a].tracks) {
                    sizes[(at - lines.range[0]) as usize] = size;
                }
                UsedAxis { origin: lines.range[0], copies: lines.copies, subgrid: None, sizes: sizes.into_boxed_slice() }
            }),
            items: self.kids.iter().zip(&self.cells).map(|(&c, cell)| (self.pass.inputs[c].get().nid, cell.map(|tracks| tracks.start))).collect(),
        }
    }
}
// What the pass's grids were laid out with, by record: only a grid's LAST layout is its layout, as with its items' boxes
// (installed by `layout_block`, as `GridMemo` is). A pass that lays out no grid allocates nothing.
type Tracked = std::collections::BTreeMap<usize, UsedTracks>;
thread_local! {
    static USED_TRACKS: std::cell::RefCell<Option<Tracked>> = const { std::cell::RefCell::new(None) };
}
pub(super) struct TrackStore(Option<Tracked>);
impl TrackStore {
    pub(super) fn install() -> Self {
        TrackStore(USED_TRACKS.with(|m| m.borrow_mut().replace(Tracked::new())))
    }
    // What the pass laid its grids out with, in record order.
    pub(super) fn take() -> Vec<(usize, UsedTracks)> {
        USED_TRACKS.with(|m| m.borrow_mut().as_mut().map(std::mem::take)).unwrap_or_default().into_iter().collect()
    }
}
impl Drop for TrackStore {
    fn drop(&mut self) {
        USED_TRACKS.with(|m| *m.borrow_mut() = self.0.take());
    }
}
// Record `i`'s tracks as a layout of it leaves them — None for none, as a put-back measure or the check's restored
// state may have it.
pub(super) fn store_tracks(i: usize, tracks: Option<UsedTracks>) {
    USED_TRACKS.with(|m| {
        let mut store = m.borrow_mut();
        let Some(store) = store.as_mut() else { return };
        match tracks {
            Some(tracks) => store.insert(i, tracks),
            None => store.remove(&i),
        };
    });
}
// …and the ones the records `range` hold now, as `(offset into it, tracks)`, in record order.
pub(super) fn tracks_in(range: std::ops::Range<usize>) -> Vec<(usize, UsedTracks)> {
    let from = range.start;
    USED_TRACKS.with(|m| m.borrow().as_ref().map_or_else(Vec::new, |store| store.range(range).map(|(&i, tracks)| (i - from, tracks.clone())).collect()))
}

// Which records of a pass have a percentage height, or a width a ratio makes of a height they are stretched to, in them or
// under them — the only ones whose width may hang on the height of the grid area they are in. Found the first time a
// grid asks (installed by `layout_block`, as `IwMemo` is).
type HeightReaders = Option<Vec<bool>>;
thread_local! {
    static HEIGHT_READERS: std::cell::RefCell<Option<HeightReaders>> = const { std::cell::RefCell::new(None) };
}
pub(super) struct GridMemo(Option<HeightReaders>);
impl GridMemo {
    pub(super) fn install() -> Self {
        HANDED.with(|handed| handed.borrow_mut().clear());
        GridMemo(HEIGHT_READERS.with(|m| m.borrow_mut().replace(None)))
    }
}
impl Drop for GridMemo {
    fn drop(&mut self) {
        HEIGHT_READERS.with(|m| *m.borrow_mut() = self.0.take());
    }
}
// How the `kids` of grid `n` placed in `cells` are aligned by a baseline in their columns or their rows — the ones of `axis`,
// `tracks` (`Laid::baselines`): by their `justify-self` or `align-self` — but for an item whose baseline there is made of its
// edges and whose size there depends on the size of a track it spans that is intrinsically sized (a flexible one too, in a
// grid of no `definite` size), which does not take part and is aligned by its fallback alignment, whether a cycle comes
// about in the end or not. CSS Grid 2 §11.4 has so any item of such a size ("that item does not participate in baseline
// alignment"); one with lines of its own to align by takes part in Chrome 159 and Firefox 162, and here.
// Empty where no item is.
fn by_baseline(n: &Input, kids: &[usize], cells: &[[Tracks; 2]], axis: usize, tracks: &[Track], definite: bool, pass: Pass) -> Vec<Option<Baseline>> {
    let inputs = pass.inputs;
    // (…asked first, as almost no grid has one: no allocation for the rest)
    if !kids.iter().any(|&c| inputs[c].get().grid_self[axis] & GRID_BASELINE != 0) {
        return Vec::new();
    }
    let of = |(k, &c): (usize, &usize)| {
        let item = inputs[c].get();
        let spans = cells[k][axis];
        let sizes = if axis == 0 { [0, 2, 3] } else { [1, 4, 5] };
        let outer = item.outer();
        let depends = || sizes.iter().any(|&at| outer.pct_size(at)) && tracks[spans.range()].iter().any(|t| t.asks(definite));
        let by_edges = || item.orthogonal == (axis == 1) || !pass.has_baseline(c);
        (item.grid_self[axis] & GRID_BASELINE != 0 && !(depends() && by_edges())).then(|| {
            let last = item.grid_self[axis] & GRID_LAST != 0;
            // (…its first baseline from the side its blocks start at, its last from the side they end at)
            let far = crate::writing_modes::blocks_from_far(item.baseline_mode(n, axis), n.wm) != last;
            // (…and in the track it spans on that side, the last of them but where the columns run back from the right)
            let from_right = axis == 0 && n.from_right();
            Baseline { last, far, track: if far != from_right { spans.start + spans.len - 1 } else { spans.start } }
        })
    };
    let baselines: Vec<_> = kids.iter().enumerate().map(of).collect();
    if baselines.iter().any(Option::is_some) { baselines } else { Vec::new() }
}
fn reads_height(i: usize, inputs: &[Cell<Input>]) -> bool {
    HEIGHT_READERS.with(|m| {
        let mut m = m.borrow_mut();
        // (…outside a pass — the unit tests — every one may)
        let Some(readers) = m.as_mut() else { return true };
        let readers = readers.get_or_insert_with(|| {
            let mut reads = vec![false; inputs.len()];
            for (k, n) in inputs.iter().enumerate().rev() {
                let n = n.get();
                let ratio = n.aspect > 0.0 || (n.replaced && n.ratio);
                // (…and an orthogonal flow root's, whose inline size is laid out in its area's height: §7.3.1)
                reads[k] |= n.orthogonal || n.pct_h_decl || (ratio && (n.flex_stretch || matches!(n.grid_self[1], GRID_STRETCH | GRID_BY_RATIO)));
                if reads[k] && n.parent >= 0 && n.out_of_flow == 0 {
                    reads[n.parent as usize] = true;
                }
            }
            reads
        });
        readers[i]
    })
}

// What every function here is asked with: the pass's records and streams.
#[derive(Clone, Copy)]
struct Pass<'a> {
    inputs: &'a [Cell<Input>],
    runs: &'a [Run],
    run_texts: &'a [RunText],
    grids: &'a [f64],
    children: &'a [Vec<usize>],
}
impl Pass<'_> {
    // Whether box `c` has a baseline of its own to give (`child_baselines`), before it is laid out: a line, a control's
    // text, a row of cells, or a box in its flow that has one — a flex or grid container any item, a table none by a caption.
    fn has_baseline(&self, c: usize) -> bool {
        let item = self.inputs[c].get();
        let holds_items = matches!(item.display, DISPLAY_FLEX | DISPLAY_GRID);
        let is_caption = |k: usize| item.display == DISPLAY_TABLE && table_captions(c, self.inputs, self.children).any(|cap| cap == k);
        let gives = |&k: &usize| {
            let kid = self.inputs[k].get();
            kid.out_of_flow == 0 && kid.float_kind == 0 && !kid.opposes(&item) && (holds_items || !kid.orthogonal && !is_caption(k) && self.has_baseline(k))
        };
        let writes = item.form_control && !matches!(item.control_baseline, 0 | 2 | 3);
        let in_cells = item.display == DISPLAY_TABLE_ROW && !self.children[c].is_empty();
        !item.contained && (writes || in_cells || self.makes_line(&item) || self.children[c].iter().any(gives))
    }
    // Whether the inline content of `item` makes a line: a text with more than white space that collapses, a box on the
    // line, a break, or an inline box with an edge.
    fn makes_line(&self, item: &Input) -> bool {
        let runs = item.run_start.max(0) as usize..(item.run_start + item.run_count).max(0) as usize;
        self.runs[runs.clone()].iter().zip(&self.run_texts[runs]).any(|(run, text)| match run.kind {
            RUN_TEXT => text.as_deref().is_some_and(|t| t.iter().any(|&u| !is_ws_u16(u)) || crate::walk::white_space_only_is_content(t, run.ws_mode)),
            RUN_ATOMIC | RUN_BR | RUN_WBR => true,
            RUN_OPEN => run.plain != 0.0,
            RUN_CLOSE => run.lands,
            _ => false,
        })
    }
    // In which axes box `c` is a subgrid, where it is one in any.
    fn subgrid_axes(&self, c: usize) -> Option<[bool; 2]> {
        let item = self.inputs[c].get();
        let at = usize::try_from(item.grid_start).ok().filter(|_| item.display == DISPLAY_GRID)?;
        self.grids.get(at + GRID_SUBGRID).map(|&flags| [flags as u8 & 1 != 0, flags as u8 & 2 != 0]).filter(|flags| flags.contains(&true))
    }
    // Item `c` with its percentages and its keyword bounds against its area (a NaN height: not known), as it is written
    // back — an orthogonal one's percentage heights, its inline sizing, `auto` against a height not known, as anyone's
    // are, where the inline space it has is the initial containing block's (CSS Writing Modes 4 §7.3.1): Chrome's and
    // Firefox's `height: 100%` vertical item of a 32px-tall grid's `auto` row is 32 tall.
    // The inline space an orthogonal one has, which its keyword bounds are of too, is its area's height, and where that is
    // not known the space it was told it has before the rows are sized (`Laid::tell_room_ahead`).
    fn on_area(&self, c: usize, [area_w, area_h]: [f64; 2], failed: &Cell<bool>) -> Input {
        let Pass { inputs, runs, run_texts, grids, children } = *self;
        let told = inputs[c].get();
        let mut item = told;
        item.set_basis(area_w, area_h);
        inputs[c].set(if item.orthogonal && is_auto(area_h) {
            Input { orth_room: told.orth_room, ..item.through_outer(|o| o.with_percent_heights(area_h, f64::NAN)) }
        } else {
            item
        });
        resolve_keyword_bounds(c, area_w, inputs, runs, run_texts, grids, children, failed);
        inputs[c].get()
    }
    // Item `c`'s record in an area `area_h` tall (NaN: not known), as its width is asked there: its percentage heights resolved
    // against that, and an automatic height stretched to it — or taken for it, that of a box its ratio makes tall, which is
    // the automatic minimum of its width: none where it clips its overflow, as a table alone has one all the same, its rows'.
    // (…an orthogonal flow root's heights its inline sizing, and that height the inline space it has, CSS Writing Modes 4
    // §7.3.1 — where it is not known, the space it was told it has before the rows are sized: `Laid::room_ahead`)
    fn record_in(&self, c: usize, area_h: f64) -> Input {
        let raw = self.inputs[c].get();
        // (…whatever an earlier layout resolved its percentages to: those of its edges of nothing, as in any intrinsic
        // contribution — css-sizing-3 §5.2.1; `orthogonal_box` for an orthogonal one — and of its heights `auto` against one
        // not known)
        let told = if raw.orthogonal { raw } else { raw.with_percent_edges(0.0) };
        let record = told.through_outer(|item| {
            let item = item.with_percent_heights(area_h, f64::NAN);
            if is_auto(area_h) {
                return item;
            }
            let by_ratio = item.grid_self[1] == GRID_BY_RATIO && !(item.display == DISPLAY_TABLE && item.clip != 0);
            let stretched = is_auto(item.height) && item.height_kw == 0 && (item.grid_self[1] == GRID_STRETCH || by_ratio);
            if stretched { item.with_imposed_height(stretched_height(&item, area_h)) } else { item }
        });
        if raw.orthogonal && !is_auto(area_h) { Input { orth_room: area_h, ..record } } else { record }
    }
    // …and what `ask` says of its width there (…an orthogonal one's keyword bounds of its inline space there, which no layout
    // may have resolved yet).
    fn in_area<T>(&self, c: usize, area_h: f64, ask: impl FnOnce() -> T) -> T {
        if !reads_height(c, self.inputs) {
            return ask();
        }
        let mut held = Held::new(self.inputs);
        held.hold(c, self.record_in(c, area_h));
        if self.inputs[c].get().orthogonal {
            // (…one that is not measured fails what is asked as well)
            resolve_keyword_bounds(c, f64::NAN, self.inputs, self.runs, self.run_texts, self.grids, self.children, &Cell::new(false));
        }
        ask()
    }
    // Item `c`'s min-content and max-content widths, margins aside, its area `area_h` tall; None where a width is not measured.
    fn item_widths(&self, c: usize, area_h: f64) -> Widths {
        // (…of its size, whatever its alignment: an item stretched across its area asks of it what its ratio makes of its
        // height as an unstretched one does — Chrome's and Firefox's `justify-self: stretch; aspect-ratio: 1; min-height:
        // 82px` item grows its `auto` column to 82)
        // (…an orthogonal one's read as the grid's axes run, its block size across: `Input::outer`)
        let n = self.inputs[c].get();
        let mut unstretched = Held::new(self.inputs);
        if n.outer().stretch[0] {
            unstretched.hold(c, n.through_outer(|n| Input { stretch: [false, n.stretch[1]], ..n }));
        }
        self.in_area(c, area_h, || intrinsic_widths(c, self.inputs, self.runs, self.run_texts, self.grids, self.children))
    }
    // …and an orthogonal one's min-content and max-content heights, its own inline axis, where they are its content's: None
    // where a layout says how tall it is — of a size it declares or its ratio makes, which its content may not fit in.
    fn orthogonal_heights(&self, c: usize) -> Widths {
        let item = self.inputs[c].get();
        if item.replaced || !is_auto(item.width) || item.aspect > 0.0 {
            return None;
        }
        // (…with the percentages of its edges, of its area's width, which its intrinsic ones leave out)
        let edges = item.pct_edges_x();
        frame_widths(c, self.inputs, self.runs, self.run_texts, self.grids, self.children).map(|(min, max)| (min + edges, max + edges))
    }
}
// An item's MINIMUM contribution (§12.5, §6.6), outer sizes all: its min-content one where it declares its size, else its
// minimum size — a declared one, or the automatic minimum: its min-content one, no more than its tracks may grow to
// where all of them have a fixed maximum, for a box that is no scroll container, in a track of an `auto` minimum, and
// across a flexible one only where that is all it spans; its edges alone otherwise.
#[allow(clippy::too_many_arguments)]
fn minimum_contribution(min_content: f64, declared: bool, min_size: Option<f64>, scrolls: bool, edges: f64, tracks: Tracks, specs: &[Track], gap: f64) -> f64 {
    if declared {
        return min_content;
    }
    if let Some(min_size) = min_size {
        return min_size;
    }
    let spanned = &specs[tracks.range()];
    let automatic = !scrolls && spanned.iter().any(|t| t.min == Min::Auto) && (tracks.len == 1 || spanned.iter().all(|t| t.flex().is_none()));
    if !automatic {
        return edges.min(min_content);
    }
    let fixed: Option<f64> = spanned.iter().map(|t| if let Max::Fixed(max) = t.max { Some(max) } else { None }).sum();
    fixed.map_or(min_content, |max| min_content.min((max + gap * (tracks.len as f64 - 1.0)).max(edges)))
}
// How tall the area of an item across `tracks` is known to be before the rows are sized: as its rows' definite maxima say
// (§11.1) — or, where one row of no such maximum is all that is left to fill a definite height, what the others leave
// it, which the item's own content may still exceed.
// `open`: that one row.
fn area_height_ahead(tracks: Tracks, rows: &[Track], open: Option<usize>, gap: f64, size: f64, stretch: bool) -> f64 {
    let gaps = gap * (tracks.len as f64 - 1.0);
    if let Some(sum) = rows[tracks.range()].iter().map(Track::definite_max).sum::<Option<f64>>() {
        return sum + gaps;
    }
    match open {
        Some(at) if !is_auto(size) && tracks.range().contains(&at) && (rows[at].flex().is_some() || (stretch && rows[at].max == Max::Auto)) => {
            let others = (0..rows.len()).filter(|k| !tracks.range().contains(k)).filter_map(|k| rows[k].definite_max()).sum::<f64>();
            (size - others - gap * (rows.len() - tracks.len) as f64).max(0.0)
        }
        _ => f64::NAN,
    }
}

// One axis of the grid as it is placed: which tracks there are, in the implicit grid's `range` of them, counted from the
// explicit grid's first.
struct Lines<'a> {
    axis: Axis<'a>,
    copies: usize,
    at: Vec<i32>,
    range: [i32; 2],
}
impl<'a> Lines<'a> {
    fn of(placed: &mut Placement, axis: usize, spec: &Axis<'a>, copies: usize) -> Lines<'a> {
        let from = placed.origin[axis];
        Lines { axis: spec.clone(), copies, at: placed.collapse(axis, spec, copies), range: [from, from + placed.count[axis] as i32] }
    }
    // Its tracks — a subgrid's its grid's — with their percentages of `basis`, read off again where the rows' find a height to
    // be of (`Laid::resolve_rows`).
    fn tracks(&self, basis: f64) -> Vec<Track> {
        if let Some(handed) = &self.axis.handed {
            return handed.tracks.clone();
        }
        self.at.iter().map(|&at| self.axis.track(at, self.copies, basis)).collect()
    }
    // Where an out-of-flow box's `lines` are, the axis `sized`, from its content edge: NaN for an `auto` one, as one that
    // is not in the implicit grid is (§10.1).
    fn area(&self, lines: [Line; 2], names: &[f64], sized: &Sized) -> [f64; 2] {
        let axis = Axis { names, ..self.axis.clone() };
        let span = item_span(&axis, lines[0], lines[1], self.copies, axis.explicit(self.copies)[1] as i32);
        let Some(start) = span.start else { return [f64::NAN; 2] };
        let end_of = |k: usize| sized.starts[k] + sized.tracks[k];
        std::array::from_fn(|side| {
            let line = if side == 0 { start } else { start + span.len };
            if lines[side] == [0.0; 3] || !(self.range[0]..=self.range[1]).contains(&line) {
                return f64::NAN;
            }
            // (…the gutter at a line outside the area, whichever side of it that is on)
            let before = self.at.partition_point(|&at| at < line);
            match before.checked_sub(1) {
                _ if side == 0 && before < self.at.len() => sized.starts[before],
                Some(last) => end_of(last),
                None => sized.starts.first().copied().unwrap_or(0.0),
            }
        })
    }
}
// A grid container read for a layout: its grid, its items, and where they go.
struct Laid<'a> {
    kids: Vec<usize>,
    cells: Vec<[Tracks; 2]>,
    // …columns, then rows
    tracks: [Vec<Track>; 2],
    lines: [Lines<'a>; 2],
    holds_areas: bool,
    gaps: [f64; 2],
    rows_room: Room,
    // …whether its `auto` rows stretch to it.
    rows_stretch: bool,
    // …and how each item is aligned in its columns, and in its rows, by a baseline, where it is (`by_baseline`) — empty where
    // none is.
    baselines: [Vec<Option<Baseline>>; 2],
    // …the items that are subgrids of it, by their place among `kids`, and in which axes (§9) — and, where it is one itself,
    // its tracks in the axes it is handed them sized in.
    subgrids: Vec<(usize, [bool; 2])>,
    sized: [Option<Sized>; 2],
    // …what it takes of the tracks at its edges in each axis, `[near, far]`: its margin, border and padding there; and of
    // each side of a gutter, half of what its own gap is more than its grid's.
    edges: [[f64; 2]; 2],
    half_gap: [f64; 2],
    from_right: bool,
    pass: Pass<'a>,
}
// A grid item as one axis of the grid sees it: one of its own, or — where a subgrid is in its place — one of that one's
// (§9: "The subgrid's own grid items participate in the sizing of its parent grid in the subgridded dimension(s) and are
// aligned to it in those dimensions").
#[derive(Clone, Copy)]
struct Member {
    c: usize,
    // …where it is among the grid's own items, None for a subgrid's.
    own: Option<usize>,
    tracks: Tracks,
    // …what the subgrids it is in take of the tracks round it, `[near, far]`: "an extra layer of (potentially negative)
    // margin".
    outer: [f64; 2],
    // …the size of its area in the other axis, a subgrid's: NaN where it is not known.
    across: f64,
    baseline: Option<Baseline>,
    // …and whether it is no item but an edge of a subgrid: `outer` is all it asks for.
    is_edge: bool,
}
// When a grid asks for its members: to size its columns (its rows given where they are known, and the columns too where they
// are sized again), to size its rows in its columns, or laid out.
#[derive(Clone, Copy)]
enum Stage<'s> {
    Columns([Option<&'s Sized>; 2]),
    Rows(&'s Sized),
    LaidOut,
}
// An item's baseline alignment in its column or its row (CSS Box Alignment 3 §9.2, §9.3): by its first baseline or its
// `last`, and the baseline-sharing group it is in — the track's whose alignment context it takes part in, of the ones it
// spans, and the side of that its members are aligned from, `far` the right or the bottom one: a `last baseline` item of
// one block flow direction shares it with the `first baseline` ones of the opposite.
#[derive(Clone, Copy, PartialEq)]
struct Baseline {
    last: bool,
    far: bool,
    track: usize,
}
impl<'a> Laid<'a> {
    // `content_w`: the container's content width, NaN where it is what is asked. None where the stream does not hold it.
    fn of(i: usize, n: &Input, content_w: f64, pass: Pass<'a>) -> Option<Laid<'a>> {
        // The in-flow items, in record order — the out-of-flow children join no track.
        let kids: Vec<usize> = pass.children[i].iter().copied().filter(|&c| pass.inputs[c].get().out_of_flow == 0).collect();
        let grid = Grid::read(pass.grids, usize::try_from(n.grid_start).ok()?, kids.len(), handed(n.subgrid_tracks))?;
        let room = |size: f64, min: f64, max: f64, outside: f64| {
            let inner = |v: f64| if is_auto(v) { v } else { (v - outside).max(0.0) };
            // (…the least winning where they cross: a NaN one bounds nothing)
            Room { size, min: inner(min), max: if is_auto(max) { max } else { inner(max).max(inner(min)) } }
        };
        let columns_room = room(content_w, n.min_w, n.max_w, if n.border_box { n.edges_x() } else { 0.0 });
        let height = n.definite_content_h().unwrap_or(f64::NAN);
        let rows_room = room(height, n.min_h, n.max_h, if n.border_box { n.edges_y() } else { n.legend_spill });
        // (…a percentage gap of an indefinite size is nothing)
        let own_gaps = [0, 1].map(|a| grid.axes[a].gap(if a == 0 { if is_auto(content_w) { 0.0 } else { content_w } } else { n.definite_content_h().unwrap_or(0.0) }));
        let half_gap = [0, 1].map(|a| match &grid.axes[a].handed {
            Some(handed) if !grid.axes[a].head[7].is_nan() => (own_gaps[a] - handed.gutter) / 2.0,
            _ => 0.0,
        });
        let gaps = [0, 1].map(|a| grid.axes[a].handed.as_ref().map_or(own_gaps[a], |handed| handed.gutter + 2.0 * half_gap[a]));
        let copies = [grid.axes[0].copies(columns_room, gaps[0]), grid.axes[1].copies(rows_room, gaps[1])];
        let mut placed = Placement::of(&grid, copies, kids.len());
        let lines = [0, 1].map(|a| Lines::of(&mut placed, a, &grid.axes[a], copies[a]));
        let tracks = [lines[0].tracks(content_w), lines[1].tracks(height)];
        let baselines = [(0, content_w), (1, height)].map(|(a, size)| {
            let definite = grid.axes[a].handed.as_ref().map_or(!is_auto(size), |handed| handed.definite);
            by_baseline(n, &kids, &placed.cells, a, &tracks[a], definite, pass)
        });
        let subgrids = kids.iter().enumerate().filter_map(|(k, &c)| Some((k, pass.subgrid_axes(c)?))).collect();
        let edges = [[Input::m(n.ml) + n.bl + n.pl, Input::m(n.mr) + n.br + n.pr], [Input::m(n.mt) + n.bt + n.pt, Input::m(n.mb) + n.bb + n.pb]];
        let from_right = n.from_right();
        let mut laid = Laid { kids, cells: placed.cells, tracks, lines, holds_areas: grid.holds_areas, gaps, rows_room, rows_stretch: n.grid_align == GRID_STRETCH, baselines, subgrids, sized: [None, None], edges, half_gap, from_right, pass };
        for a in [0, 1] {
            // (…its grid's, less what it takes of each: "the parent's grid tracks will be sized as specified, and … the
            // subgrid's gutters will visually center-align with the parent grid's gutters", §9)
            let Some(sizes) = laid.lines[a].axis.handed.as_ref().and_then(|handed| handed.sizes.as_ref()) else { continue };
            let less = |(at, size): (usize, &f64)| size - laid.taken(a, Tracks { start: at, len: 1 }).iter().sum::<f64>();
            let sizes: Vec<f64> = sizes.iter().enumerate().map(less).collect();
            laid.tracks[a] = sizes.iter().map(|size| Track::fixed(size.max(0.0))).collect();
            laid.sized[a] = Some(Sized::new(sizes, laid.gaps[a], f64::NAN, GRID_START));
        }
        Some(laid)
    }
    // What the grid, a subgrid, takes on each side of an item across its `tracks`, `[near, far]`: its edge at its first and
    // its last track, else its half of the gutter (§9). Nothing in an axis of its own.
    fn taken(&self, axis: usize, tracks: Tracks) -> [f64; 2] {
        let Some(handed) = &self.lines[axis].axis.handed else { return [0.0; 2] };
        let (first, last) = (tracks.start == 0, tracks.start + tracks.len == handed.tracks.len());
        let at_edge = if axis == 0 && self.from_right { [last, first] } else { [first, last] };
        [0, 1].map(|side| if at_edge[side] { self.edges[axis][side] } else { self.half_gap[axis] })
    }
    // Item `k`, a subgrid in the axes `flags`, handed the tracks it spans there: sized where they are, with the `deepest` of
    // their baseline-sharing groups once that is known.
    fn hand(&self, k: usize, flags: [bool; 2], sized: [Option<&Sized>; 2], deepest: [Option<&[f64]>; 2]) {
        let cell = &self.pass.inputs[self.kids[k]];
        let item = cell.get();
        let axes = [0, 1].map(|a| {
            flags[a].then(|| {
                let Lines { axis, copies, at, .. } = &self.lines[a];
                let range = self.cells[k][a].range();
                let len = range.len() as i32;
                // (…its columns run the other way where its direction is not the grid's)
                let back = a == 0 && item.from_right() != self.from_right;
                let order = |j: usize| if back { range.end - 1 - j } else { range.start + j };
                let (tracks, definite) = match &axis.handed {
                    Some(handed) => (&handed.tracks, handed.definite),
                    None => (&self.tracks[a], a == 0 || !is_auto(self.rows_room.size)),
                };
                // (…a line by where it stands among the tracks there are, an `auto-fit` repeat's empty ones collapsed)
                let first = range.start as i32;
                let place = |line: i32| at.partition_point(|&track| track < line) as i32 - first;
                let turned = |line: i32| if back { len - line } else { line };
                let all: Vec<NamedLine> = axis.named_lines(*copies).collect();
                let mut names = Vec::new();
                let mut rest = &all[..];
                while let [one, after @ ..] = rest {
                    rest = after;
                    let (name, line, area) = *one;
                    if !area {
                        names.extend(Some(place(line)).filter(|at| (0..=len).contains(at)).map(|at| (name, turned(at), false)));
                    } else if let [(end_name, end, _), after @ ..] = after {
                        // (…"its implicitly-assigned line names will be assigned to the first and/or last line of the subgrid
                        // such that a named grid area exists representing that partially overlapped area")
                        rest = after;
                        let (start, end) = (place(line).max(0), place(*end).min(len));
                        if start < end {
                            let (start, end) = if back { (len - end, len - start) } else { (start, end) };
                            names.extend([(name, start, true), (*end_name, end, true)]);
                        }
                    }
                }
                Rc::new(Handed {
                    tracks: (0..range.len()).map(|j| tracks[order(j)]).collect(),
                    definite,
                    gutter: sized[a].map_or(self.gaps[a], |sized| sized.gutter),
                    sizes: sized[a].map(|sized| (0..range.len()).map(|j| sized.tracks[order(j)]).collect()),
                    names,
                    // (…as the subgrid holds them itself, without what this one takes round it)
                    deepest: deepest[a].map(|deepest| {
                        (0..range.len()).flat_map(|j| [0, 1].map(|far| deepest[order(j) * 2 + far] - self.taken(a, Tracks { start: order(j), len: 1 })[far])).collect()
                    }),
                })
            })
        });
        cell.set(Input { subgrid_tracks: hand(axes), ..item });
    }
    // The items `axis` is sized by and aligns, those of its subgrids for the subgrids.
    fn members(&self, axis: usize, stage: Stage, failed: &Cell<bool>) -> Vec<Member> {
        let mut members = Vec::with_capacity(self.kids.len());
        let mut subgrids = self.subgrids.iter().peekable();
        for (k, &c) in self.kids.iter().enumerate() {
            let flags = subgrids.next_if(|subgrid| subgrid.0 == k).map(|subgrid| subgrid.1);
            // (…laid out, it holds the tracks it was handed last)
            match (flags, stage) {
                (Some(flags), Stage::Columns(sized)) => self.hand(k, flags, sized, [None; 2]),
                (Some(flags), Stage::Rows(columns)) => self.hand(k, flags, [Some(columns), None], [None; 2]),
                _ => {}
            }
            match flags.filter(|flags| flags[axis]) {
                Some(flags) => on_deep_stack(|| self.members_of(k, flags, axis, stage, &mut members, failed)),
                None => members.push(Member {
                    c,
                    own: Some(k),
                    tracks: self.cells[k][axis],
                    outer: [0.0; 2],
                    across: f64::NAN,
                    baseline: self.baselines[axis].get(k).copied().flatten(),
                    is_edge: false,
                }),
            }
        }
        members
    }
    // …those of item `k`, a subgrid in the axes `flags`, `axis` one of them.
    fn members_of(&self, k: usize, flags: [bool; 2], axis: usize, stage: Stage, members: &mut Vec<Member>, failed: &Cell<bool>) {
        let Pass { inputs, .. } = self.pass;
        let c = self.kids[k];
        let (n, content_w) = match stage {
            // (…stretched in its area where its rows are its own, one not sized yet of the rows whose size is known: "assume
            // […] any row with a definite max track sizing function had that size and all other rows were infinite", §12.1)
            Stage::Columns([_, rows]) => {
                let area_h = match rows {
                    _ if flags[1] => f64::NAN,
                    Some(rows) => rows.area(self.cells[k][1]),
                    None => self.height_ahead(k, None),
                };
                (self.pass.record_in(c, area_h), f64::NAN)
            }
            Stage::Rows(columns) => {
                let area = [columns.area(self.cells[k][0]), f64::NAN];
                let own = self.pass.on_area(c, area, failed);
                (own, own.content_w(item_width(c, &own, area, self.pass, failed)))
            }
            Stage::LaidOut => (inputs[c].get(), f64::NAN),
        };
        let Some(grid) = Laid::of(c, &n, content_w, self.pass) else { return failed.set(true) };
        let columns = match stage {
            Stage::Rows(_) => match grid.column_contributions_ahead(&n) {
                Some(asked) => Some(grid.size_columns(&n, &asked, content_w)),
                None => return failed.set(true),
            },
            _ => None,
        };
        // (…its items about to be laid out as the rows ask, which is none of its own layout)
        if matches!(stage, Stage::Rows(_)) {
            contents_moved(c);
        }
        // (…its rows as its grid's are, or its own: as they come to in the columns, or, before those are sized, as a grid's are
        // then, `column_contributions_ahead`)
        let own_rows = match stage {
            Stage::Columns(sized) if !flags[1] && grid.kids.iter().any(|&c| reads_height(c, inputs)) => match sized {
                [Some(columns), Some(rows)] => self.rows_within(k, flags, [columns, rows], failed),
                _ => grid.rows_of_themselves(&n),
            },
            _ => None,
        };
        let rows = grid.sized[1].as_ref().or(own_rows.as_ref());
        let inner = match (stage, &columns) {
            (Stage::Rows(_), Some(columns)) => Stage::Rows(columns),
            (Stage::Columns(_), _) => Stage::Columns([grid.sized[0].as_ref(), rows]),
            _ => Stage::LaidOut,
        };
        let open = grid.open_row();
        let across = |k: usize| match (inner, rows) {
            (Stage::Rows(columns), _) => columns.area(grid.cells[k][0]),
            (Stage::Columns(_), Some(rows)) => rows.area(grid.cells[k][1]),
            (Stage::Columns(_), None) => grid.area_ahead(k, open),
            _ => f64::NAN,
        };
        let [cell, count] = [self.cells[k][axis].start, self.cells[k][axis].len];
        // (…what it takes at each edge the track there has room for, whatever is in it: csswg-drafts #7465 resolved to "simplify
        // this sizing" to what Chrome and Firefox do, "a single span-1 hypothetical item [in] the first/last track, with size
        // equal to the [margin, border and padding] on that edge", for the item §9 still has, as large as the closest one that
        // is in a track with the edge added, across the empty tracks to that edge. The gutters round a track with no item in it
        // take nothing of it, as WPT's grid-gap-002 and -010 have it and both engines: #13983 resolved to count them, which
        // neither the text nor an engine does yet.)
        let back = axis == 0 && grid.from_right != self.from_right;
        let place = |tracks: Tracks| cell + if back { count - tracks.start - tracks.len } else { tracks.start };
        let [near, far] = grid.edges[axis];
        let edge = |at: usize, outer: [f64; 2]| {
            let tracks = Tracks { start: place(Tracks { start: at, len: 1 }), len: 1 };
            (outer != [0.0; 2]).then_some(Member { c, own: None, tracks, outer, across: f64::NAN, baseline: None, is_edge: true })
        };
        let [at_near, at_far] = if axis == 0 && grid.from_right { [count - 1, 0] } else { [0, count - 1] };
        if count == 1 {
            members.extend(edge(0, [near, far]));
        } else {
            members.extend(edge(at_near, [near, 0.0]).into_iter().chain(edge(at_far, [0.0, far])));
        }
        members.extend(grid.members(axis, inner, failed).into_iter().map(|m| {
            let [near, far] = grid.taken(axis, m.tracks);
            Member {
                own: None,
                across: m.own.map_or(m.across, across),
                tracks: Tracks { start: place(m.tracks), ..m.tracks },
                outer: [m.outer[0] + near, m.outer[1] + far],
                baseline: m.baseline.map(|b| Baseline { track: place(Tracks { start: b.track, len: 1 }), ..b }),
                ..m
            }
        }));
    }
    // The rows of item `k`, a subgrid of the columns alone, as they come to laid out in its area of the grid's `[columns, rows]`.
    fn rows_within(&self, k: usize, flags: [bool; 2], [columns, rows]: [&Sized; 2], failed: &Cell<bool>) -> Option<Sized> {
        let c = self.kids[k];
        in_scratch(c, self.pass.inputs, self.pass.children, |boxes| {
            self.hand(k, flags, [Some(columns), None], [None; 2]);
            let area = [columns.area(self.cells[k][0]), rows.area(self.cells[k][1])];
            let own = self.pass.on_area(c, area, failed);
            let w = item_width(c, &own, area, self.pass, failed);
            let stretched = stretches_down(&own);
            let n = own.with_imposed_height(if stretched { stretched_height(&own, area[1]) } else { f64::NAN }).with_ratio_height(w).with_contained_height();
            let grid = Laid::of(c, &n, n.content_w(w), self.pass)?;
            let columns = grid.sized[0].clone()?;
            Some(grid.rows_in_columns(&n, &columns, boxes, failed))
        })
    }
    // The records a question about the columns writes in put back once it is answered: those told of the room they have
    // (`tell_room_ahead`), those of its subgrids, handed their tracks, and of the items of theirs.
    fn held(&self) -> Held<'a> {
        let Pass { inputs, children, .. } = self.pass;
        let mut held = Held::new(inputs);
        let hold = |held: &mut Held, c: usize| held.hold(c, inputs[c].get());
        self.kids.iter().filter(|&&c| inputs[c].get().orthogonal).for_each(|&c| hold(&mut held, c));
        let mut within: Vec<usize> = self.subgrids.iter().map(|&(k, _)| self.kids[k]).collect();
        within.iter().for_each(|&c| hold(&mut held, c));
        while let Some(grid) = within.pop() {
            for &c in &children[grid] {
                hold(&mut held, c);
                within.extend(self.pass.subgrid_axes(c).map(|_| c));
            }
        }
        held
    }
    // Whether an item of item `k`, a subgrid in `axis`, is aligned there by a baseline.
    fn aligns_within(&self, k: usize, axis: usize) -> bool {
        let Pass { inputs, children, .. } = self.pass;
        let mut within = vec![self.kids[k]];
        while let Some(grid) = within.pop() {
            for &c in children[grid].iter().filter(|&&c| inputs[c].get().out_of_flow == 0) {
                let item = inputs[c].get();
                if self.pass.subgrid_axes(c).is_some_and(|flags| flags[axis]) {
                    within.push(c);
                } else if item.grid_self[axis] & GRID_BASELINE != 0 {
                    return true;
                }
            }
        }
        false
    }
    // The rows' percentages, and their gap's, of `height`, the one they came to as `auto` (§7.2.1; CSS Box Alignment 3
    // §8.3): whether there are any.
    fn resolve_rows(&mut self, height: f64) -> bool {
        self.rows_room = Room { size: height, min: f64::NAN, max: f64::NAN };
        let [_, rows] = &self.lines;
        if !rows.axis.has_percentage() {
            return false;
        }
        self.tracks[1] = rows.tracks(height);
        self.gaps[1] = rows.axis.gap(height);
        true
    }
    // The areas of the out-of-flow boxes that name lines of the grid, at record `i` and `n` there, left in their records.
    fn place_areas(&self, i: usize, n: &Input, content_w: f64, sized: [&Sized; 2]) {
        let mut within = vec![i];
        while let Some(box_) = within.pop() {
            for &c in &self.pass.children[box_] {
                within.push(c);
                let held = self.pass.inputs[c].get();
                if held.cb_index != i as i32 || held.area_start < 0 {
                    continue;
                }
                let (columns, column_names, rest) = read_area(&self.pass.grids[held.area_start as usize..]);
                let (rows, row_names, _) = read_area(rest);
                let [start, end] = self.lines[0].area(columns, column_names, sized[0]);
                let [top, bottom] = self.lines[1].area(rows, row_names, sized[1]);
                let [left, right] = if n.from_right() { [content_w - end, content_w - start] } else { [start, end] };
                self.pass.inputs[c].set(Input { cb_rect: [n.pl + left, n.pt + top, n.pl + right, n.pt + bottom], ..held });
            }
        }
    }
    // The shims of `members` of grid `n` in `axis` (CSS Box Alignment 3 §9.3), each as `laid` says, by its place among them:
    // how far each one aligned by a baseline is from the side of its area its group is aligned from, for its baseline to line
    // up with the deepest of the group — and those deepest ones. 0 for each other item; empty where no item is aligned by one.
    // (…a group larger than its area goes past the start of it on the far side: WPT's grid-minimum-contribution-baseline-shim-
    // vertical-rl, Chrome and Firefox. The text would keep it within: it is placed "according to its fallback alignment", a
    // `safe` one, as csswg-drafts #1611 resolved for `last baseline` and #13539, not closed yet, found right.)
    fn shims(&self, n: &Input, axis: usize, members: &[Member], laid: &dyn Fn(usize) -> Box) -> [Vec<f64>; 2] {
        if members.iter().all(|m| m.baseline.is_none()) {
            return [Vec::new(), Vec::new()];
        }
        // (…what an item holds on that side of its baseline, its margin there with it, and what the subgrids it is in take)
        let held = |(at, m): (usize, &Member)| {
            let item = self.pass.inputs[m.c].get();
            m.baseline.map(|b| {
                let laid = laid(at);
                let baseline = item_baseline(n, &item, &laid, axis, b.last);
                let (size, [near, far]) = if axis == 0 { (laid.w, [item.ml, item.mr]) } else { (laid.h, [item.mt, item.mb]) };
                let own = if b.far { size - baseline + Input::m(far) } else { baseline + Input::m(near) };
                let side = b.far as usize;
                (b, own + m.outer[side] + self.taken(axis, Tracks { start: b.track, len: 1 })[side])
            })
        };
        let held: Vec<_> = members.iter().enumerate().map(held).collect();
        // (…the deepest of each group, by track, the ones aligned from its near side then its far: one a negative margin
        // leaves holding less than nothing is the deepest of a group of its own all the same. A subgrid's are its grid's.)
        let group = |b: Baseline| b.track * 2 + b.far as usize;
        let known = self.lines[axis].axis.handed.as_ref().and_then(|handed| handed.deepest.clone());
        let mut deepest = known.unwrap_or_else(|| vec![f64::NEG_INFINITY; self.tracks[axis].len() * 2]);
        for &(b, v) in held.iter().flatten() {
            deepest[group(b)] = deepest[group(b)].max(v);
        }
        [held.iter().map(|h| h.map_or(0.0, |(b, v)| deepest[group(b)] - v)).collect(), deepest]
    }
    // What the items ask of the columns they span, each one's area as tall as `area_h` says — a subgrid's, as the `rows` make
    // it where they are known. None where a width is not measured.
    fn column_contributions(&self, n: &Input, definite: bool, sized: [Option<&Sized>; 2], area_h: &dyn Fn(usize) -> f64) -> Option<Vec<Contribution>> {
        let failed = Cell::new(false);
        let _held = self.held();
        let mut members = self.members(0, Stage::Columns(sized), &failed);
        self.keep_asking(0, definite, &mut members);
        let tall = |m: &Member| m.own.map_or(m.across, area_h);
        let widths = |m: &Member| {
            if m.is_edge {
                return Some((0.0, 0.0));
            }
            self.pass.item_widths(m.c, tall(m))
        };
        let sizes = members.iter().map(widths).collect::<Option<Vec<_>>>()?;
        // (…an item whose blocks stack across the grid's lines aligned by the baselines of its own, any other by its edges)
        let mut laid = vec![None; if members.iter().any(|m| m.baseline.is_some()) { members.len() } else { 0 }];
        let Pass { inputs, runs, run_texts, grids, children } = self.pass;
        for (m, laid) in members.iter().zip(&mut laid).filter(|(m, _)| m.baseline.is_some() && inputs[m.c].get().orthogonal) {
            *laid = Some(self.pass.in_area(m.c, tall(m), || orthogonal_box(m.c, inputs, runs, run_texts, grids, children))?);
        }
        (!failed.get()).then(|| self.contributions(n, 0, &members, &sizes, &|at| laid.get(at).copied().flatten()))
    }
    // What `members` ask of the tracks they span in `axis`, their least and their most in `sizes`, margins aside — those
    // aligned by a baseline with their shims, as a margin on the side their group is aligned from (§12.5 step 1), by the
    // baselines of their boxes as `laid`, or of one of each of those sizes.
    fn contributions(&self, n: &Input, axis: usize, members: &[Member], sizes: &[(f64, f64)], laid: &dyn Fn(usize) -> Option<Box>) -> Vec<Contribution> {
        let shims = [0, 1].map(|most| {
            let sized = |at: usize| {
                let size = if most == 1 { sizes[at].1 } else { sizes[at].0 };
                laid(at).unwrap_or(Box::at(0.0, if axis == 0 { [0.0, 0.0, size, 0.0] } else { [0.0, 0.0, 0.0, size] }))
            };
            let [shims, _] = self.shims(n, axis, members, &sized);
            shims
        });
        let shim = |most: usize, at: usize| shims[most].get(at).copied().unwrap_or(0.0);
        members.iter().zip(sizes).enumerate().map(|(at, (m, &sizes))| self.contribution(m, axis, sizes, [shim(0, at), shim(1, at)])).collect()
    }
    // …and one of them, its shims `shims`.
    fn contribution(&self, m: &Member, axis: usize, (min, max): (f64, f64), shims: [f64; 2]) -> Contribution {
        let tracks = m.tracks;
        if m.is_edge {
            let edges = m.outer[0] + m.outer[1];
            return Contribution { tracks, minimum: edges, min_content: edges, max_content: edges, is_edge: true };
        }
        // (…read as the grid's axes run, an orthogonal one's: `Input::outer`)
        let item = self.pass.inputs[m.c].get().outer();
        let (declared, floor, edges, margins, scrolls) = if axis == 0 {
            let floor = if item.pct_size(2) { 0.0 } else { item.decl_min_w };
            let floor = if is_auto(floor) || item.decl_border_box { floor } else { floor + item.decl_edges_x };
            (!is_auto(item.decl_w) || item.width_kw != 0 || item.bound_kw[0] != 0, floor, item.decl_edges_x, item.decl_margin_x, item.scrolls_x)
        } else {
            // (…its area's height is what is asked, so a percentage of it is `auto` here)
            let item = item.with_percent_heights(f64::NAN, f64::NAN);
            let floor = if item.pct_size(4) { 0.0 } else { item.min_h };
            let floor = item.border_height(floor);
            (!is_auto(item.height) || item.height_kw != 0, floor, item.edges_y(), Input::m(item.mt) + Input::m(item.mb), item.scrolls_y)
        };
        let [margins, most] = shims.map(|shim| margins + m.outer[0] + m.outer[1] + shim);
        let floor = (!is_auto(floor)).then(|| floor.max(edges) + margins);
        let minimum = minimum_contribution(min + margins, declared, floor, scrolls, edges + margins, tracks, &self.tracks[axis], self.gaps[axis]);
        Contribution { tracks, minimum, min_content: min + margins, max_content: max + most, is_edge: false }
    }
    // Those of `members` the tracks of `axis` are sized by.
    fn keep_asking(&self, axis: usize, definite: bool, members: &mut Vec<Member>) {
        members.retain(|m| self.tracks[axis][m.tracks.range()].iter().any(|t| t.asks(definite)));
    }
    // The rows as they come to without a layout, where each item they are sized by has a height of its own: one it declares,
    // a replaced box's, or an orthogonal one's inline size. None where some item's height is its content's. A grid of no
    // definite height is no room for them yet, whatever its `min-height` and `max-height`: no row is a size the container
    // gives it before the columns are sized (§12.1 step 1) — Chrome's and Firefox's `1fr` row of a 20x10 picture in a `min-
    // height: 90px` grid leaves the grid 20 wide. (Those aligned by a baseline unshimmed: a first look, which the rows sized
    // after correct.)
    fn rows_of_themselves(&self, n: &Input) -> Option<Sized> {
        let ask = |&Member { c, is_edge, .. }: &Member| {
            if is_edge {
                return Some((0.0, 0.0));
            }
            let raw = self.pass.inputs[c].get();
            if raw.orthogonal && !raw.replaced && is_auto(raw.width) {
                return self.pass.orthogonal_heights(c);
            }
            let item = raw.outer().with_percent_heights(f64::NAN, f64::NAN);
            let height = if item.replaced {
                replaced_height(&item, used_width(&item, replaced_own_width(&item, None)?))
            } else {
                item.definite_content_h()? + item.edges_y()
            };
            Some((height, height))
        };
        let failed = Cell::new(false);
        let mut members = self.members(1, Stage::Columns([None; 2]), &failed);
        self.keep_asking(1, !is_auto(self.rows_room.size), &mut members);
        let sizes = members.iter().map(ask).collect::<Option<Vec<_>>>().filter(|_| !failed.get())?;
        let items: Vec<_> = members.iter().zip(sizes).map(|(m, size)| self.contribution(m, 1, size, [0.0; 2])).collect();
        let room = if is_auto(self.rows_room.size) { Room { size: f64::NAN, min: f64::NAN, max: f64::NAN } } else { self.rows_room };
        Some(self.rows_in(n, &items, room))
    }
    // The columns' contributions before the rows are sized.
    fn column_contributions_ahead(&self, n: &Input) -> Option<Vec<Contribution>> {
        let open = self.open_row();
        let _held = self.held();
        self.tell_rooms_ahead();
        self.column_contributions(n, true, [None; 2], &|k| self.area_ahead(k, open))
    }
    // How tall item `k`'s area is taken for before the rows are sized, where the columns are sized again after: not a replaced
    // item's, whose own height may be what its row is sized by.
    fn area_ahead(&self, k: usize, open: Option<usize>) -> f64 {
        if self.pass.inputs[self.kids[k]].get().replaced && self.tracks[1][self.cells[k][1].range()].iter().any(|t| t.definite_max().is_none()) {
            return f64::NAN;
        }
        self.height_ahead(k, open)
    }
    // The one row of no definite maximum, where there is one alone (`area_height_ahead`).
    fn open_row(&self) -> Option<usize> {
        let rows = &self.tracks[1];
        let mut open = (0..rows.len()).filter(|&at| rows[at].definite_max().is_none());
        open.next().filter(|_| open.next().is_none())
    }
    // How tall item `k`'s area is known to be before the rows are sized (`area_height_ahead`), `open` that row.
    fn height_ahead(&self, k: usize, open: Option<usize>) -> f64 {
        area_height_ahead(self.cells[k][1], &self.tracks[1], open, self.gaps[1], self.rows_room.size, self.rows_stretch)
    }
    // Item `k` told, where it is an orthogonal flow root, the inline space it has before the rows are sized: as tall as its
    // area is known to be then, else the initial containing block (CSS Grid 2 §12.1 step 1, CSS Writing Modes 4 §7.3.1) — but none
    // for a replaced box of a ratio alone, which asks nothing of its row and takes what the others make of it (Chrome 159,
    // Firefox 162: a vertical `<svg viewBox>` beside a 100px item is 100 tall, and alone in an `auto` row 0).
    fn tell_room_ahead(&self, k: usize, open: Option<usize>) {
        let cell = &self.pass.inputs[self.kids[k]];
        let item = cell.get();
        if item.orthogonal {
            let ahead = self.height_ahead(k, open);
            cell.set(Input { orth_room: if ahead.is_nan() && item.replaced && item.ratio_only { 0.0 } else { ahead }, ..item });
        }
    }
    // …each of them.
    fn tell_rooms_ahead(&self) {
        let open = self.open_row();
        (0..self.kids.len()).for_each(|k| self.tell_room_ahead(k, open));
    }
    fn size_columns(&self, n: &Input, items: &[Contribution], content_w: f64) -> Sized {
        if let Some(sized) = &self.sized[0] {
            return sized.clone();
        }
        let room = Room { size: content_w, min: f64::NAN, max: f64::NAN };
        let tracks = size_tracks(&self.tracks[0], self.gaps[0], items, room, Constraint::Layout, n.grid_justify == GRID_STRETCH);
        Sized::new(tracks, self.gaps[0], content_w, n.grid_justify)
    }
    // The rows, round `items`.
    fn rows_round(&self, n: &Input, items: &[Contribution]) -> Sized {
        self.rows_in(n, items, self.rows_room)
    }
    // …in `room`.
    fn rows_in(&self, n: &Input, items: &[Contribution], room: Room) -> Sized {
        if let Some(sized) = &self.sized[1] {
            return sized.clone();
        }
        let tracks = size_tracks(&self.tracks[1], self.gaps[1], items, room, Constraint::Layout, n.grid_align == GRID_STRETCH);
        Sized::new(tracks, self.gaps[1], room.size, n.grid_align)
    }
    // …with what the items ask of them: as tall as they are at their columns' widths (§11.1, step 2).
    fn size_rows(&self, n: &Input, columns: &Sized, laid_out: &mut [Option<LaidItem>], boxes: &mut [Box], failed: &std::cell::Cell<bool>) -> (Vec<Contribution>, Sized) {
        let pass @ Pass { inputs, runs, run_texts, grids, children } = self.pass;
        let open = self.open_row();
        let mut members = self.members(1, Stage::Rows(columns), failed);
        self.keep_asking(1, !is_auto(self.rows_room.size), &mut members);
        let mut heights = Vec::with_capacity(members.len());
        for m in &members {
            let c = m.c;
            if m.is_edge {
                heights.push((0.0, 0.0));
                continue;
            }
            // (…its area's height is what is asked, so a percentage of it is `auto` here — but the inline space an orthogonal
            // one has is as tall as the area is known to be, §12.1)
            let area_w = match m.own {
                Some(k) => {
                    self.tell_room_ahead(k, open);
                    columns.area(self.cells[k][0])
                }
                None => m.across,
            };
            let item = pass.on_area(c, [area_w, f64::NAN], failed);
            // (…and that one's height is its inline size, its content's narrowest to its widest: Chrome's and Firefox's
            // vertical `aa bb cc dd` makes a `min-content` row as tall as its longest word)
            if item.orthogonal
                && let Some(range) = pass.orthogonal_heights(c)
            {
                heights.push(range);
                continue;
            }
            let w = item_width(c, &item, [area_w, f64::NAN], pass, failed);
            let reads = INDEF_PCT_H_READS.with(|n| n.get());
            let (_, stands) = measure_box(c, w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed);
            if let Some(k) = m.own {
                laid_out[k] = Some(LaidItem { stands, w, indefinite: INDEF_PCT_H_READS.with(|n| n.get()) != reads });
            }
            let [_, h] = boxes[c].placed_size();
            heights.push((h, h));
        }
        let laid = |at: usize| {
            let item = inputs[members[at].c].get();
            (!item.orthogonal || item.replaced).then(|| boxes[members[at].c])
        };
        let items = self.contributions(n, 1, &members, &heights, &laid);
        let rows = self.rows_round(n, &items);
        (items, rows)
    }
    // The rows of a grid asked nothing else, as they come to laid out in `columns`.
    fn rows_in_columns(mut self, n: &Input, columns: &Sized, boxes: &mut [Box], failed: &std::cell::Cell<bool>) -> Sized {
        let mut laid_out = vec![None; self.kids.len()];
        let sized = self.size_rows(n, columns, &mut laid_out, boxes, failed);
        let height = total(&sized.1.tracks, self.gaps[1]);
        self.settle_rows(n, columns, height, sized, &mut laid_out, boxes, failed)
    }
    // …and, the container `height` tall, its rows in that height (§12): between its least and its most, with their
    // percentages of it — but for rows of neither those nor `fr`s, which run over one they are too tall for as they are
    // (`size_tracks`), aligned in it.
    #[allow(clippy::too_many_arguments)]
    fn settle_rows(
        &mut self,
        n: &Input,
        columns: &Sized,
        height: f64,
        (asked, rows): (Vec<Contribution>, Sized),
        laid_out: &mut [Option<LaidItem>],
        boxes: &mut [Box],
        failed: &std::cell::Cell<bool>,
    ) -> Sized {
        if !is_auto(self.rows_room.size) {
            return rows;
        }
        let resolved = clamp_min_max(height, self.rows_room.min, self.rows_room.max);
        if self.resolve_rows(resolved) {
            return self.size_rows(n, columns, laid_out, boxes, failed).1;
        }
        let own = total(&rows.tracks, self.gaps[1]);
        if resolved > own || self.tracks[1].iter().any(|t| t.flex().is_some()) {
            // (…in the height they came to themselves only flexible ones are other sizes: `0.5fr` is half of it)
            return self.rows_round(n, &asked);
        }
        if resolved < own && self.sized[1].is_none() {
            return Sized::new(rows.tracks, self.gaps[1], resolved, n.grid_align);
        }
        rows
    }
}
// A grid's (min-content, max-content) content widths: its columns sized under each constraint (§12.1) — where an item's width
// hangs on its area's height, in the rows as they come to without a layout, or, where that is not known or a subgrid has rows of its
// own, in those they come to in the columns of a first look.
pub(super) fn grid_intrinsic_widths(i: usize, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Option<(f64, f64)> {
    let n = inputs[i].get();
    let pass = Pass { inputs, runs, run_texts, grids, children };
    let laid = Laid::of(i, &n, f64::NAN, pass)?;
    let reads = laid.kids.iter().any(|&c| reads_height(c, inputs));
    let known = if reads { laid.rows_of_themselves(&n) } else { None };
    let looks_again = reads && (known.is_none() || laid.subgrids.iter().any(|&(_, [_, rows])| !rows));
    let in_rows = |[columns, rows]: [Option<&Sized>; 2]| {
        let _held = laid.held();
        laid.tell_rooms_ahead();
        laid.column_contributions(&n, false, [columns, rows], &|k| rows.map_or_else(|| laid.height_ahead(k, laid.open_row()), |rows| rows.area(laid.cells[k][1])))
    };
    let items = in_rows([None, known.as_ref()])?;
    let under = |constraint: Constraint| {
        let room = Room { size: f64::NAN, min: f64::NAN, max: f64::NAN };
        let sized = |items: &[Contribution]| size_tracks(&laid.tracks[0], laid.gaps[0], items, room, constraint, false);
        let mut tracks = sized(&items);
        if looks_again {
            let columns = Sized::new(tracks, laid.gaps[0], f64::NAN, n.grid_justify);
            let failed = Cell::new(false);
            let rows = in_scratch(i, inputs, children, |boxes| Some(Laid::of(i, &n, f64::NAN, pass)?.rows_in_columns(&n, &columns, boxes, &failed))).filter(|_| !failed.get())?;
            tracks = sized(&in_rows([Some(&columns), Some(&rows)])?);
        }
        Some(total(&tracks, laid.gaps[0]))
    };
    Some((under(Constraint::MinContent)?, under(Constraint::MaxContent)?))
}

// Where a box of its own size sits in the room it is aligned in, as a fraction of what it leaves of that, `free`
// (`GRID_*`) — one to stretch that is another size at the start, the right one of an axis running back from it
// (`reversed`).
pub(super) fn align_frac(code: u8, free: f64, reversed: bool) -> f64 {
    match code & !(GRID_SAFE | GRID_BASELINE | GRID_LAST) {
        GRID_CENTER | GRID_END if code & GRID_SAFE != 0 && free < 0.0 => reversed as u8 as f64,
        GRID_CENTER => 0.5,
        GRID_END => 1.0,
        GRID_STRETCH if reversed => 1.0,
        _ => 0.0,
    }
}
// A grid item's used margins in one axis of its area, `room` long, and where its box starts in it: an `auto` one takes
// the room the box leaves (CSS Grid 2 §10.2), which its alignment places it in otherwise.
pub(super) fn item_place(size: f64, room: f64, margins: [f64; 2], autos: [bool; 2], align: u8, reversed: bool) -> (f64, [f64; 2]) {
    let [lead, trail] = margins;
    if autos == [false; 2] {
        let free = room - size - lead - trail;
        return (lead + free * align_frac(align, free, reversed), margins);
    }
    let [lead, trail] = if reversed {
        let (trail, lead) = auto_margin_split(autos[1], autos[0], trail, lead, room, size);
        [lead, trail]
    } else {
        auto_margin_split(autos[0], autos[1], lead, trail, room, size).into()
    };
    (lead, [lead, trail])
}

// A GRID container (§11.1). Its columns are sized round its items' widths, its rows round their heights at those widths,
// and the columns again — then the rows — where a row's height changes what an item asks across (a percentage height, a
// preferred aspect ratio). Each item is laid out in the area its tracks make, its containing block: its percentages are
// of that, and one that stretches is as large as it, less its margins. Bare text directly in the grid is an anonymous
// ITEM with a box of its own (§4), walked as an ordinary block record with no element behind it. An out-of-flow child
// joins no track: it sits at the grid's content origin as its static position and `place_out_of_flow` sizes and places
// it.
// Whether the rows of the grid `n` are all `auto`, each as tall as what is in it, whatever that is.
pub(super) fn rows_fit_items(n: &Input, grids: &[f64]) -> bool {
    let grid = usize::try_from(n.grid_start).ok().and_then(|at| Grid::read(grids, at, 0, Default::default()));
    n.subgrid_tracks == 0 && grid.is_some_and(|grid| grid.axes[1].tracks.is_empty() && grid.axes[1].auto.is_empty())
}
#[allow(clippy::too_many_arguments)]
pub(super) fn measure_grid(
    i: usize,
    w: f64,
    imposed_h: f64,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
) -> MInfo {
    let n = inputs[i].get().with_imposed_height(imposed_h).with_ratio_height(w).with_contained_height();
    let margins = |n: &Input| {
        // A grid establishes an independent formatting context: its margins do not collapse with its items'.
        let top = CMargin::of(Input::m(n.mt));
        MInfo::apart(top, CMargin::of(Input::m(n.mb)))
    };
    let pass = Pass { inputs, runs, run_texts, grids, children };
    let content_w = n.content_w(w);
    let [content_left, content_top] = [n.bl + n.pl, n.bt + n.pt];
    for &c in &children[i] {
        if inputs[c].get().placed_after() {
            // (…sized, and aligned in the content box, by `place_out_of_flow`)
            [boxes[c].x, boxes[c].y] = [content_left, content_top];
        }
    }
    let Some((mut laid, mut wanted)) = Laid::of(i, &n, content_w, pass).and_then(|laid| laid.column_contributions_ahead(&n).map(|wanted| (laid, wanted))) else {
        failed.set(true);
        return margins(&n);
    };
    let mut laid_out = vec![None; laid.kids.len()];
    let mut columns = laid.size_columns(&n, &wanted, content_w);
    let (mut asked, mut rows) = laid.size_rows(&n, &columns, &mut laid_out, boxes, failed);
    // …which is how tall the container is: the text (§5.2, §12.1) doesn't say whether it is as tall as these rows or as the
    // ones sized again below — Chrome and Firefox take these, and let the others run over
    let height = total(&rows.tracks, laid.gaps[1]);
    // (…again where an item's width hangs on its area's height, at the heights the rows have now)
    if !wanted.is_empty() && laid.kids.iter().any(|&c| reads_height(c, inputs)) {
        let Some(again) = laid.column_contributions(&n, true, [Some(&columns), Some(&rows)], &|k| rows.area(laid.cells[k][1])) else {
            failed.set(true);
            return margins(&n);
        };
        let moved = |a: &Contribution, b: &Contribution| a.min_content != b.min_content || a.max_content != b.max_content || a.minimum != b.minimum;
        if again.iter().zip(&wanted).any(|(a, b)| moved(a, b)) {
            wanted = again;
            columns = laid.size_columns(&n, &wanted, content_w);
            (asked, rows) = laid.size_rows(&n, &columns, &mut laid_out, boxes, failed);
        }
    }
    let rows = laid.settle_rows(&n, &columns, height, (asked, rows), &mut laid_out, boxes, failed);
    let from_right = n.from_right();
    // (…the deepest of each baseline-sharing group, where it is known before the items are laid out: a subgrid's)
    let known = laid.lines.each_ref().map(|lines| lines.axis.handed.as_ref().and_then(|handed| handed.deepest.as_deref()));
    for &(k, flags) in &laid.subgrids {
        laid.hand(k, flags, [Some(&columns), Some(&rows)], known);
    }
    for (k, &c) in laid.kids.iter().enumerate() {
        let [across, down] = laid.cells[k];
        let [area_w, area_h] = [columns.area(across), rows.area(down)];
        let own = pass.on_area(c, [area_w, area_h], failed);
        let item_w = item_width(c, &own, [area_w, area_h], pass, failed);
        // (…read as the grid's axes run, an orthogonal one's inline size its height: `Input::outer`)
        let item = own.outer();
        let stretched = stretches_down(&item);
        let room = stretched_height(&item, area_h);
        // (…laid out as it was to size the rows where it comes out the same: at the same width, with no percentage in it
        // that its area's height now answers, and as tall as its area stretches it by its content, not a bound of its own,
        // which its content was not laid out in — or a block of flow content, whose height places nothing in it)
        let as_was = laid_out[k].filter(|laid| laid.w == item_w && !laid.indefinite && !item.pct_h_decl && item.subgrid_tracks == 0);
        let flows = matches!(item.display, DISPLAY_BLOCK | DISPLAY_TEXT_BLOCK) && !item.replaced && !(item.aspect > 0.0) && item.block_align == 0 && !own.orthogonal;
        if stretched && !(as_was.is_some() && (flows || boxes[c].h == room && !boxes[c].clamped_h)) {
            measure_stretched(c, item_w, room, laid_out[k].is_some() && item.height_at(room) == boxes[c].h, inputs, runs, run_texts, grids, children, boxes, failed);
        } else {
            if !as_was.is_some_and(|laid| laid.stands) {
                // (…a height of its area's that is its content's is its own)
                if own.stretch_sizes[1] || !own.pct_sizes[1].is_nan() {
                    inputs[c].set(Input { height_is_own: laid_out[k].is_some() && item.height_at(item.border_height(item.height)) == boxes[c].h, ..own });
                }
                measure(c, item_w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0);
            }
            if stretched {
                if flows {
                    // (…its auto height, as it was just laid out, what a keyword bound is)
                    let [least, most] = item.height_bounds(boxes[c].h);
                    boxes[c].h = clamp_min_max(room, least, most).max(item.with_legend_spill(boxes[c].legend_spill).least_height());
                }
                boxes[c].clamped_h = false;
            }
        }
        let auto = item.auto_margins;
        // (…its area counted from the right where the inline axis runs from there)
        let left = if from_right { content_w - columns.starts[across.start] - area_w } else { columns.starts[across.start] };
        // (…one aligned by a baseline from the side its group is)
        let [across_at, down_at] = [0, 1].map(|a| match laid.baselines[a].get(k) {
            Some(Some(b)) => if b.far { GRID_END } else { GRID_START },
            _ => item.grid_self[a],
        });
        let (x, _) = item_place(item_w, area_w, [Input::m(item.ml), Input::m(item.mr)], [auto & 1 != 0, auto & 2 != 0], across_at, from_right);
        let (y, _) = item_place(boxes[c].placed_size()[1], area_h, [Input::m(item.mt), Input::m(item.mb)], [auto & 4 != 0, auto & 8 != 0], down_at, false);
        boxes[c].x = content_left + left + x;
        boxes[c].y = content_top + rows.starts[down.start] + y;
    }
    // …those aligned by a baseline moved off that side by their shims, at the sizes they came to — the items of a subgrid by
    // that one's own layout, told how deep the groups they share are
    let aligning: Vec<(usize, [bool; 2])> = laid.subgrids.iter().map(|&(k, flags)| (k, [0, 1].map(|a| flags[a] && laid.aligns_within(k, a)))).filter(|(_, aligns)| aligns.contains(&true)).collect();
    let mut deepest = [None, None];
    for a in [0, 1] {
        let within = aligning.iter().any(|(_, aligns)| aligns[a]);
        if laid.baselines[a].is_empty() && !within {
            continue;
        }
        let members = laid.members(a, Stage::LaidOut, failed);
        let [shims, groups] = laid.shims(&n, a, &members, &|at| boxes[members[at].c]);
        for (m, shim) in members.iter().zip(shims) {
            let (Some(_), Some(b)) = (m.own, m.baseline) else { continue };
            let at = &mut boxes[m.c];
            *(if a == 0 { &mut at.x } else { &mut at.y }) += if b.far { -shim } else { shim };
        }
        // (…none where no item of theirs is left in a group: `by_baseline`)
        deepest[a] = Some(groups).filter(|groups| within && known[a].is_none() && !groups.is_empty());
    }
    for (k, aligns) in aligning {
        if !(0..2).any(|a| aligns[a] && deepest[a].is_some()) {
            continue;
        }
        let c = laid.kids[k];
        let flags = laid.subgrids.iter().find(|subgrid| subgrid.0 == k).map_or([false; 2], |subgrid| subgrid.1);
        laid.hand(k, flags, [Some(&columns), Some(&rows)], [0, 1].map(|a| deepest[a].as_deref().or(known[a])));
        let Box { x, y, w, h, clamped_h, .. } = boxes[c];
        let item = inputs[c].get();
        if stretches_down(&item) {
            measure_stretched(c, w, h, false, inputs, runs, run_texts, grids, children, boxes, failed);
        } else {
            measure(c, w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0);
        }
        boxes[c] = Box { x, y, clamped_h, ..boxes[c] };
    }
    if laid.holds_areas {
        laid.place_areas(i, &n, content_w, [&columns, &rows]);
    }
    store_tracks(i, Some(laid.used([&columns, &rows])));
    // …and each item that is a subgrid how many lines of it it spans in each of its subgridded axes (§9)
    for &(k, flags) in &laid.subgrids {
        USED_TRACKS.with(|m| {
            let mut store = m.borrow_mut();
            let Some(tracks) = store.as_mut().and_then(|store| store.get_mut(&laid.kids[k])) else { return };
            for (a, axis) in tracks.axes.iter_mut().enumerate().filter(|&(a, _)| flags[a]) {
                axis.subgrid = Some(laid.cells[k][a].len + 1);
            }
        });
    }

    // …its baselines its first and its last row's, by the items aligned by theirs in it, else by the first and the last
    // item, row by row (§10.6). One across more rows than one is aligned in its first by its first baseline and in its
    // last by its last (CSS Box Alignment 3 §9.2).
    // (…an item §11.4 leaves out of baseline alignment no such item: `kids` are in record order)
    let aligned = |c: usize, last: bool| laid.kids.binary_search(&c).ok().and_then(|k| *laid.baselines[1].get(k)?).is_some_and(|b| b.last == last);
    let baseline = |last: bool| {
        let items = 0..laid.kids.len();
        let rows = |k: usize| laid.cells[k][1].range();
        let column = |k: usize| laid.cells[k][0].start;
        let end = if last { items.clone().max_by_key(|&k| (rows(k).end, column(k)))? } else { items.clone().min_by_key(|&k| (rows(k).start, column(k)))? };
        let row = if last { laid.tracks[1].len() - 1 } else { 0 };
        let shared = |k: usize| laid.baselines[1].get(k).copied().flatten().map_or(rows(k).start, |b| b.track);
        let in_row = items.filter(|&k| shared(k) == row).map(|k| laid.kids[k]);
        items_baseline(&n, in_row, laid.kids[end], last, aligned, inputs, boxes)
    };
    let (first, last) = (baseline(false), baseline(true));
    boxes[i].nid = n.nid;
    boxes[i].w = w;
    let content = height + n.least_height();
    let box_h = if is_auto(n.height) {
        content
    } else if n.height_is_floor {
        // (…a height its preferred aspect ratio gave it, a FLOOR its rows grow past)
        content.max(n.border_height(n.height).max(n.least_height()))
    } else {
        n.border_height(n.height).max(n.least_height())
    };
    let [least, most] = n.height_bounds(if n.height_is_floor { box_h } else { content });
    boxes[i].h = clamp_min_max(box_h, least, most).max(n.least_height());
    boxes[i].clamped_h = is_auto(n.height) && boxes[i].h != box_h;
    set_item_baselines(&n, &mut boxes[i], first, last);
    margins(&n)
}

// Whether an item is stretched down its area: `align-self` says so, and its height is automatic, no keyword's.
fn stretches_down(item: &Input) -> bool {
    item.grid_self[1] == GRID_STRETCH && is_auto(item.height) && item.height_kw == 0
}
// The border-box height an item stretches to in an area `area_h` tall.
fn stretched_height(item: &Input, area_h: f64) -> f64 {
    (area_h - Input::m(item.mt) - Input::m(item.mb)).max(item.edges_y())
}
// How an item was last measured to size the rows: whether its contents stand so, how wide, and whether a percentage in it
// found no height to be of.
#[derive(Clone, Copy)]
struct LaidItem {
    stands: bool,
    w: f64,
    indefinite: bool,
}
// The border-box width of an item in an area `[wide, tall]` (NaN: not known yet) — `own` its record, which an orthogonal
// one's sizing is read off as the grid's axes run (`Input::outer`), its block size what is asked.
fn item_width(c: usize, own: &Input, [area_w, area_h]: [f64; 2], pass: Pass, failed: &std::cell::Cell<bool>) -> f64 {
    let Pass { inputs, runs, run_texts, grids, children } = pass;
    let item = &own.outer();
    let room = (area_w - Input::m(item.ml) - Input::m(item.mr)).max(0.0);
    // (…a keyword's, on a box of a preferred aspect ratio whose `normal` alignment is `start` (§6.2), whatever height its
    // area has: its ratio makes no width of one it isn't stretched to)
    let seen_h = if item.width_kw != 0 && item.grid_self[1] == GRID_BY_RATIO { f64::NAN } else { area_h };
    let of_content = || pass.in_area(c, seen_h, || content_sized_width(c, room, inputs, runs, run_texts, grids, children)).unwrap_or_else(|| {
        failed.set(true);
        0.0
    });
    if item.width_kw != 0 {
        // (…an intrinsic-size KEYWORD is the item's own content measured against that area: `fit-content` is the room the
        // area leaves clamped between its min- and max-content, as `block_child_width` gives a block child the room its
        // containing block leaves)
        used_width(own, of_content())
    } else if (item.form_control || item.replaced) && item.grid_self[0] == GRID_STRETCH && is_auto(item.width) {
        // (…a form control, or a picture that says so, STRETCHED across its area fills it, as a box does — its replaced
        // size set aside: Chrome's list box in a 100px track is 100 wide)
        let width = if item.border_box { room } else { (room - item.edges_x()).max(0.0) };
        used_width(&Input { width, ..*item }, area_w)
    } else if item.grid_self[0] != GRID_STRETCH && is_auto(item.width) && !item.replaced {
        // (…one aligned in its area rather than stretched across it is as wide as its content wants there, the
        // shrink-to-fit width: CSS Box Alignment 3 §6.1 — Chrome's `place-items: center` span is its text wide)
        ratio_floor(c, used_width(own, of_content()), inputs, runs, run_texts, grids, children)
    } else if !item.replaced && item.aspect > 0.0 && item.stretch == [false, true] && !is_auto(area_h) && is_auto(item.width) && stretches_down(item) {
        // (…and one of a preferred aspect ratio that `align-self: stretch` stretches down its area, as wide as that height
        // makes it: `justify-self: normal` stretches it across where nothing else sizes it)
        let width = resolve_width(&item.with_imposed_height(stretched_height(item, area_h)), area_w);
        pass.in_area(c, area_h, || ratio_floor(c, width, inputs, runs, run_texts, grids, children))
    } else if own.orthogonal && item.replaced && item.ratio_only && is_auto(item.width) && is_auto(item.height) {
        // (…an orthogonal picture of a ratio alone what that makes of the room down its area)
        used_width(item, own.ratio_room(area_w))
    } else if item.replaced && !is_auto(area_h) && stretches_down(item) {
        // (…a replaced box stretched down its area as wide as its ratio makes it of that: Chrome's 2:1 picture in a 60px
        // row is 120 wide)
        resolve_width(&item.with_imposed_height(stretched_height(item, area_h)), area_w)
    } else {
        ratio_floor(c, resolve_width(item, area_w), inputs, runs, run_texts, grids, children)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(v: f64) -> Track {
        Track::fixed(v)
    }
    const AUTO: Track = Track { min: Min::Auto, max: Max::Auto };
    fn fr(factor: f64) -> Track {
        Track { min: Min::Auto, max: Max::Flex(factor) }
    }
    fn item(start: usize, len: usize, min: f64, max: f64) -> Contribution {
        Contribution { tracks: Tracks { start, len }, minimum: min, min_content: min, max_content: max, is_edge: false }
    }
    fn room(size: f64) -> Room {
        Room { size, min: f64::NAN, max: f64::NAN }
    }
    fn sizes(tracks: &[Track], items: &[Contribution], size: f64) -> Vec<f64> {
        size_tracks(tracks, 0.0, items, room(size), Constraint::Layout, true)
    }

    #[test]
    fn auto_tracks_share_the_room_and_fr_takes_it() {
        assert_eq!(sizes(&[AUTO, AUTO], &[item(0, 1, 20.0, 20.0), item(1, 1, 40.0, 40.0)], 100.0), [40.0, 60.0]);
        assert_eq!(sizes(&[AUTO, fr(1.0)], &[item(0, 1, 20.0, 20.0), item(1, 1, 40.0, 40.0)], 100.0), [20.0, 80.0]);
        assert_eq!(sizes(&[fr(1.0), fr(1.0)], &[item(0, 1, 60.0, 60.0)], 100.0), [60.0, 40.0]);
        assert_eq!(sizes(&[fr(0.5), fr(0.25)], &[], 100.0), [50.0, 25.0]);
    }

    // With no size to fill, the flexible tracks take the largest share one of them asks for, held between the least and
    // the most the container may be.
    #[test]
    fn an_indefinite_axis_sizes_fr_by_its_content() {
        let items = [item(0, 1, 30.0, 30.0), item(1, 1, 80.0, 80.0)];
        assert_eq!(sizes(&[fr(1.0), fr(2.0)], &items, f64::NAN), [40.0, 80.0]);
        let sized = |min: f64, max: f64| size_tracks(&[fr(1.0), fr(2.0)], 0.0, &items, Room { size: f64::NAN, min, max }, Constraint::Layout, true);
        assert_eq!(sized(300.0, f64::NAN), [100.0, 200.0]);
        assert_eq!(sized(f64::NAN, 110.0), [30.0, 80.0]);
    }

    // A spanning item's size goes to the tracks its content may size, past their limits only where they all are full.
    #[test]
    fn a_spanning_item_grows_the_intrinsic_tracks_it_spans() {
        assert_eq!(sizes(&[fixed(50.0), AUTO], &[item(0, 2, 120.0, 120.0)], f64::NAN), [50.0, 70.0]);
        assert_eq!(sizes(&[AUTO, AUTO], &[item(0, 1, 10.0, 10.0), item(0, 2, 50.0, 50.0)], f64::NAN), [10.0, 40.0]);
        assert_eq!(size_tracks(&[AUTO, AUTO], 10.0, &[item(0, 2, 50.0, 50.0)], room(f64::NAN), Constraint::Layout, true), [20.0, 20.0]);
    }

    #[test]
    fn fit_content_stops_at_its_cap() {
        let fit = Track { min: Min::Auto, max: Max::FitContent(60.0) };
        assert_eq!(sizes(&[fit], &[item(0, 1, 20.0, 200.0)], 500.0), [60.0]);
        assert_eq!(sizes(&[fit], &[item(0, 1, 80.0, 200.0)], 500.0), [80.0]);
        assert_eq!(sizes(&[fit], &[item(0, 1, 20.0, 40.0)], 500.0), [40.0]);
    }

    fn side(kind: f64, v: f64) -> Side {
        [kind, v, 0.0]
    }
    fn axis(tracks: usize, repeat: [f64; 3], names: &[[f64; 3]]) -> AxisSpec {
        AxisSpec { tracks: vec![[side(SIDE_LENGTH, 50.0); 2]; tracks], repeat, names: names.to_vec(), gap: [0.0, 0.0, f64::NAN], ..Default::default() }
    }
    const NO_LINE: Line = [0.0; 3];
    fn lines(column: [f64; 2], row: [f64; 2]) -> [Line; 4] {
        [[0.0, column[0], 0.0], [0.0, column[1], 0.0], [0.0, row[0], 0.0], [0.0, row[1], 0.0]]
    }
    fn placed(spec: &GridSpec, copies: [usize; 2]) -> Vec<[usize; 4]> {
        let mut stream = Vec::new();
        spec.write(&mut stream);
        let grid = Grid::read(&stream, 0, spec.items.len(), [None, None]).expect("a grid");
        let placed = Placement::of(&grid, copies, spec.items.len());
        placed.cells.iter().map(|[c, r]| [c.start, c.len, r.start, r.len]).collect()
    }

    #[test]
    fn auto_placement_goes_round_what_is_placed() {
        let columns = || axis(3, [0.0; 3], &[]);
        let span = |n: f64| [[1.0, n, 0.0], NO_LINE, NO_LINE, NO_LINE];
        let items = vec![lines([2.0, 0.0], [1.0, 0.0]), [NO_LINE; 4], span(2.0), [NO_LINE; 4]];
        let spec = GridSpec { axes: [columns(), AxisSpec::default()], items, ..Default::default() };
        // (…the last one past the second row's span, not back in the hole the first row keeps)
        assert_eq!(placed(&spec, [0, 0]), [[1, 1, 0, 1], [0, 1, 0, 1], [0, 2, 1, 1], [2, 1, 1, 1]]);
        let dense = GridSpec { dense: true, ..spec };
        assert_eq!(placed(&dense, [0, 0])[3], [2, 1, 0, 1]);
        let down = GridSpec { by_column: true, axes: [AxisSpec::default(), columns()], items: vec![[NO_LINE; 4]; 4], ..Default::default() };
        assert_eq!(placed(&down, [0, 0]), [[0, 1, 0, 1], [0, 1, 1, 1], [0, 1, 2, 1], [1, 1, 0, 1]]);
    }

    #[test]
    fn lines_count_from_either_end_and_by_name() {
        let at = |spec: AxisSpec, copies: usize, start: Line, end: Line| {
            let spec = GridSpec { axes: [spec, AxisSpec::default()], ..Default::default() };
            let mut stream = Vec::new();
            spec.write(&mut stream);
            let grid = Grid::read(&stream, 0, 0, [None, None]).expect("a grid");
            let count = grid.axes[0].explicit(copies)[1] as i32;
            item_span(&grid.axes[0], start, end, copies, count)
        };
        let line = |n: f64| [0.0, n, 0.0];
        let five = || axis(5, [0.0; 3], &[]);
        let span = |start: i32, len: i32| Span { start: Some(start), len };
        assert_eq!(at(five(), 0, line(-2.0), NO_LINE), span(4, 1));
        assert_eq!(at(five(), 0, line(1.0), line(-1.0)), span(0, 5));
        assert_eq!(at(five(), 0, line(4.0), line(2.0)), span(1, 2));
        assert_eq!(at(five(), 0, line(2.0), [1.0, 3.0, 0.0]), span(1, 3));
        assert_eq!(at(five(), 0, line(8.0), NO_LINE), span(7, 1));
        assert_eq!(at(five(), 0, NO_LINE, line(3.0)), span(1, 1));
        assert_eq!(at(five(), 0, [1.0, 2.0, 0.0], [1.0, 3.0, 0.0]), Span { start: None, len: 2 });
        // …`a` before the second track of a `repeat(auto-fill, …)` of two, in each copy, and `b` after it
        let named = || axis(3, [0.0, 2.0, REPEAT_FILL], &[[1.0, NAME_IN_REPEAT, 1.0], [2.0, NAME_IN_TEMPLATE, 2.0]]);
        assert_eq!(at(named(), 3, [0.0, 2.0, 1.0], NO_LINE), span(3, 1));
        assert_eq!(at(named(), 3, [0.0, 0.0, 1.0], [0.0, 0.0, 2.0]), span(1, 5));
        assert_eq!(at(named(), 3, [0.0, 1.0, 1.0], [1.0, 2.0, 1.0]), span(1, 4));
        // …and a name no line has is every implicit one's
        assert_eq!(at(named(), 3, [0.0, 0.0, 9.0], NO_LINE), span(8, 1));
    }

    #[test]
    fn an_auto_repeat_fills_its_axis() {
        let copies = |size: f64, min: f64, gap: f64, tracks: usize, repeat: [f64; 3]| {
            let spec = GridSpec { axes: [axis(tracks, repeat, &[]), AxisSpec::default()], ..Default::default() };
            let mut stream = Vec::new();
            spec.write(&mut stream);
            Grid::read(&stream, 0, 0, [None, None]).expect("a grid").axes[0].copies(Room { size, min, max: f64::NAN }, gap)
        };
        let fill = [0.0, 1.0, REPEAT_FILL];
        assert_eq!(copies(400.0, f64::NAN, 0.0, 1, fill), 8);
        assert_eq!(copies(400.0, f64::NAN, 10.0, 1, fill), 6);
        assert_eq!(copies(400.0, f64::NAN, 0.0, 3, [1.0, 1.0, REPEAT_FILL]), 6);
        assert_eq!(copies(30.0, f64::NAN, 0.0, 1, fill), 1);
        assert_eq!(copies(f64::NAN, 120.0, 0.0, 1, fill), 3);
        assert_eq!(copies(f64::NAN, f64::NAN, 0.0, 1, fill), 1);
    }
}

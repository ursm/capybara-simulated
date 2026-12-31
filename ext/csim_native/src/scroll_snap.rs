// SCROLL SNAPPING (CSS Scroll Snap 1): a scroll container of a `scroll-snap-type` comes to rest where a box in it of a
// `scroll-snap-align` is aligned in its scrollport — a carousel at a slide, wherever a script scrolls it to (§6) — and is
// brought back there when a layout moves that box from under it (§4.2, "Re-snapping After Layout Changes").
//
// Each layout pass notes the containers and the areas it lays out (`ScrollSnaps::note`), so a page of neither pays for no
// more than that. Which of the valid positions a scroll ends at is the UA's to choose (§6.2), and is Blink's choice here.

use std::cell::RefCell;

use rustc_hash::FxHashMap;
use style::properties::ComputedValues;
use style::values::computed::{ScrollSnapAlign, ScrollSnapStop, ScrollSnapType};
use style_traits::ToCss;

use crate::dom::{NodeId, RealmArena};
use crate::geometry::{box_style, flat_inclusive_ancestor, is_fixed, laid, scroll_range, scrolled_by};
use crate::layout::CLIP_SCROLLS;
use crate::scroll_into_view::{box_in, grown, scroll_margin, viewing_region};
use crate::skipped_scrollers::Waiting;
use crate::walk::{flow_sides, Side};

// The snap containers of the last layout, with how each snaps, and its snap areas, with how each asks to be aligned — read
// off their text, as the style engine keeps the parts of either value to itself.
#[derive(Default)]
pub(crate) struct ScrollSnaps {
    containers: Vec<(NodeId, [Strictness; 2])>,
    areas: Vec<(NodeId, [Align; 2])>,
    // The area each container came to rest at in each axis, by its last scroll or layout: none where it snapped to nothing,
    // though one be aligned there as near as it can be — a proximity container scrolled past its end (Chrome and Firefox).
    resting: RefCell<FxHashMap<NodeId, Resting>>,
    // …and each container as that layout settled it, which the next is told from: the transforms of its areas are the styles'
    // by then, not those it was laid out under.
    settled: Vec<(NodeId, Container)>,
}
impl ScrollSnaps {
    // …for the next layout to note its own in.
    pub(crate) fn renewed(&self) -> ScrollSnaps {
        let resting = self.resting.borrow();
        let resting = self.containers.iter().filter_map(|(p, _)| Some((*p, *resting.get(p)?))).collect();
        ScrollSnaps { resting: RefCell::new(resting), ..Default::default() }
    }
    // A box the layout made, of `style`: whether it `scrolls`, the root's being the viewport.
    pub(crate) fn note(&mut self, id: NodeId, style: &ComputedValues, scrolls: bool) {
        let b = style.get_box();
        if scrolls && b.scroll_snap_type != ScrollSnapType::none() {
            self.containers.push((id, strictness(style)));
        }
        if b.scroll_snap_align != ScrollSnapAlign::none() {
            let text = b.scroll_snap_align.to_css_string();
            let (block, inline) = text.split_once(' ').unwrap_or((&text, &text));
            self.areas.push((id, [Align::of(block), Align::of(inline)]));
        }
    }
    pub(crate) fn any(&self) -> bool {
        !self.containers.is_empty()
    }
    pub(crate) fn containers(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.containers.iter().map(|&(p, _)| p)
    }
}

type Resting = [Option<NodeId>; 2];

// Whether box `id` is the area its container has come to rest at, `[x, y]` — or, where none is, the last of those larger than
// the snapport that it shows nothing but, the inner of two (Chrome): each place in one is a valid snap position (§5.3).
pub(crate) fn snapped_to(arena: &RealmArena, id: NodeId) -> [bool; 2] {
    let snaps = &arena.scroll_snaps;
    let container = || {
        let p = captured_by(arena, id)?;
        let &(_, how) = snaps.containers.iter().find(|(of, _)| *of == p)?;
        let asked = snaps.areas.iter().copied().find(|(of, _)| *of == id)?;
        let resting = snaps.resting.borrow().get(&p).copied().unwrap_or_default();
        Some((p, resting, Container::holding(arena, p, how, &[asked])?, arena.get(p)?.scroll))
    };
    container().map_or([false; 2], |(p, resting, own, at)| {
        // (…the others looked at only where it is one)
        let last = |axis: usize| own.covered(axis, at).is_some() && Container::of(arena, p).and_then(|c| c.covered(axis, at)) == Some(id);
        [0, 1].map(|axis| resting[axis].map_or_else(|| last(axis), |area| area == id))
    })
}

// Whether a box of this style, the `root`'s the viewport, snaps what scrolls in it.
pub(crate) fn snaps(style: &ComputedValues, root: bool) -> bool {
    let b = style.get_box();
    b.scroll_snap_type != ScrollSnapType::none() && (root || b.overflow_x.is_scrollable() || b.overflow_y.is_scrollable())
}
// Whether a box may be either, by its style.
pub(crate) fn declares(b: &style::properties::style_structs::Box) -> bool {
    b.scroll_snap_type != ScrollSnapType::none() || b.scroll_snap_align != ScrollSnapAlign::none()
}

// Whether the style text `css` may name the property, without which nothing of its page snaps: it does, or an escape in it
// spells a letter, which the name may be written with.
pub(crate) fn named(css: &str) -> bool {
    const NAME: &[u8] = b"scroll-snap-type";
    let css = css.as_bytes();
    css.iter().enumerate().any(|(at, c)| match c {
        b's' | b'S' => css.get(at..at + NAME.len()).is_some_and(|t| t.eq_ignore_ascii_case(NAME)),
        b'\\' => crate::container_queries::spells_letter(css, at + 1),
        _ => false,
    })
}

// How a scroll asks for the offset it ends at: a place of its own (`scrollTo`, `scrollTop`, a scroll into view), or one a
// way from where the container is (`scrollBy`), which ends no nearer than it began (§6.1's "intended direction") — but in
// a mandatory container with nothing further on, which has nowhere else to rest.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Aim {
    Place,
    Way,
}

// How strictly a container snaps in each axis, `[x, y]` (§3.1).
#[derive(Clone, Copy, PartialEq)]
enum Strictness {
    None,
    Proximity,
    Mandatory,
}
fn strictness(style: &ComputedValues) -> [Strictness; 2] {
    let text = style.get_box().scroll_snap_type.to_css_string();
    let (axis, how) = text.split_once(' ').unwrap_or((&text, "proximity"));
    let how = if how == "mandatory" { Strictness::Mandatory } else { Strictness::Proximity };
    let block = usize::from(!style.writing_mode.is_vertical());
    let snaps = |of: usize| match axis {
        "x" => of == 0,
        "y" => of == 1,
        "block" => of == block,
        "inline" => of != block,
        "both" => true,
        _ => false,
    };
    [0, 1].map(|axis| if snaps(axis) { how } else { Strictness::None })
}

// Where an area asks to be aligned in an axis (§6.1).
#[derive(Clone, Copy, PartialEq)]
enum Align {
    None,
    Start,
    End,
    Center,
}
impl Align {
    fn of(keyword: &str) -> Align {
        match keyword {
            "start" => Align::Start,
            "end" => Align::End,
            "center" => Align::Center,
            _ => Align::None,
        }
    }
}

// A snap area as the offsets of its container see it, each `[x, y]`: the one that aligns it, those the snapport is
// within it at where it is the larger (§5.3), and those it is in sight at.
#[derive(PartialEq)]
struct Area {
    id: NodeId,
    aligned: [Option<f64>; 2],
    covering: [Option<[f64; 2]>; 2],
    seen: [[f64; 2]; 2],
    stops: bool,
}
// A snap container as its last layout left it, with the areas it captures: those it is the nearest scroll container of.
#[derive(PartialEq)]
struct Container {
    how: [Strictness; 2],
    port: [f64; 2],
    range: [[f64; 2]; 2],
    areas: Vec<Area>,
}
impl Container {
    fn of(arena: &RealmArena, p: NodeId) -> Option<Container> {
        let &(_, how) = arena.scroll_snaps.containers.iter().find(|(of, _)| *of == p)?;
        let areas: Vec<_> = arena.scroll_snaps.areas.iter().copied().filter(|&(id, _)| captured_by(arena, id) == Some(p)).collect();
        Container::holding(arena, p, how, &areas)
    }
    // …every one of the page, each area's container asked for once.
    fn all(arena: &RealmArena) -> Vec<(NodeId, Container)> {
        let snaps = &arena.scroll_snaps;
        if snaps.containers.is_empty() {
            return Vec::new();
        }
        let mut captured: FxHashMap<NodeId, Vec<(NodeId, [Align; 2])>> = Default::default();
        for &(id, asked) in &snaps.areas {
            if let Some(p) = captured_by(arena, id) {
                captured.entry(p).or_default().push((id, asked));
            }
        }
        let holding = |&(p, how): &(NodeId, _)| Some((p, Container::holding(arena, p, how, captured.get(&p).map_or(&[], Vec::as_slice))?));
        snaps.containers.iter().filter_map(holding).collect()
    }
    fn holding(arena: &RealmArena, p: NodeId, how: [Strictness; 2], areas: &[(NodeId, [Align; 2])]) -> Option<Container> {
        let port = viewing_region(arena, p, Some(p) == arena.layout_root)?;
        let range = scroll_range(arena, p)?;
        let areas = areas.iter().filter_map(|&(id, asked)| Area::of(arena, id, asked, p, port, range)).collect();
        Some(Container { how, port: [port[2], port[3]], range, areas })
    }

    fn clamp(&self, to: [f64; 2]) -> [f64; 2] {
        [0, 1].map(|axis| to[axis].clamp(self.range[axis][0], self.range[axis][1]))
    }

    // Where a scroll of `from` to `to`, past the end as it may ask, ends in `axis`, the other axis at `across`, and the
    // area it snaps to there — one that leaves the area `beside` in sight, if any is given: none where it is not to snap.
    fn choose(&self, axis: usize, from: f64, to: f64, across: f64, beside: Option<&Area>, aim: Aim) -> Option<(f64, &Area)> {
        if self.how[axis] == Strictness::None {
            return None;
        }
        let areas = || self.areas.iter().filter(|a| a.seen_at(1 - axis, across));
        let shown = |v: f64| beside.is_none_or(|b| b.seen_at(axis, v));
        let aligned = || areas().filter_map(|a| Some((a.aligned[axis]?, a))).filter(|(v, _)| shown(*v));
        let nearest = |at: &(f64, &Area), other: &(f64, &Area)| (at.0 - to).abs().total_cmp(&(other.0 - to).abs());
        let ahead = |v: f64| (v - from) * (to - from) > 0.0;
        let mandatory = self.how[axis] == Strictness::Mandatory;
        let near = |(v, _): &(f64, &Area)| mandatory || (v - to).abs() <= self.port[axis] / 3.0;
        if aim == Aim::Way {
            // (…stopped by the first area on the way that asks no scroll to pass it, §5.4)
            let stop = aligned().filter(|(v, a)| a.stops && ahead(*v) && (v - from).abs() <= (to - from).abs());
            if let Some(stop) = stop.min_by(|a, b| (a.0 - from).abs().total_cmp(&(b.0 - from).abs())) {
                return Some(stop).filter(near);
            }
        }
        let onward = aligned().filter(|(v, _)| aim == Aim::Way && ahead(*v)).min_by(nearest);
        // (…anywhere, where a scroll by an offset has none ahead in a container that is to end at one)
        let anywhere = aim == Aim::Place || mandatory && onward.is_none();
        let best = onward.or_else(|| aligned().min_by(nearest).filter(|_| anywhere));
        // (…an area larger than the snapport is as well shown anywhere within it: where a scroll by an offset ends in one it
        // stays, and any other unless another is aligned so near on either side that no place between them is free of one)
        let before = aligned().map(|(v, _)| v).filter(|&v| v < to).fold(f64::NEG_INFINITY, f64::max);
        let after = aligned().map(|(v, _)| v).filter(|&v| v > to).fold(f64::INFINITY, f64::min);
        let free = after - before > self.port[axis];
        // (…one out of sight in the other axis as well, but only where the scroll goes anyway: Chrome and Firefox)
        let reached = to.clamp(self.range[axis][0], self.range[axis][1]);
        let covering = self.areas.iter().filter_map(|a| a.covering[axis].map(|[first, last]| (to.clamp(first, last), a)));
        // (…a scroll past its end going back to that, where one short of its start does not go on to it: Firefox, and Chrome
        // but for an area alone in its container)
        let covering = covering.filter(|&(v, _)| v <= reached);
        let covering = covering.filter(|&(v, _)| free || aim == Aim::Way && v == to);
        let covering = covering.filter(|&(v, a)| (v == reached || a.seen_at(1 - axis, across)) && shown(v) && (ahead(v) || anywhere));
        // (…of several as well shown there, one in sight in the other axis: of a grid's tiles, the one the scroll goes to)
        let unseen = |a: &Area| !a.seen_at(1 - axis, across);
        let covering = covering.min_by(|a, b| nearest(a, b).then_with(|| unseen(a.1).cmp(&unseen(b.1))));
        [best, covering].into_iter().flatten().min_by(nearest).filter(near)
    }

    // …in both, none in an axis the scroll does not ask for or leaves where it is: where the area of one is out of sight
    // once the other has snapped, the axis that moves the less is kept and the other's chosen again with it in sight
    // (§6.2, "Snapping in Both Axes").
    fn snapped(&self, from: [f64; 2], asked: [Option<f64>; 2], aim: Aim) -> [Option<f64>; 2] {
        let to = self.clamp([0, 1].map(|axis| asked[axis].unwrap_or(from[axis])));
        let choose = |axis: usize, across: f64, beside: Option<&Area>| {
            let asked = asked[axis].filter(|&v| aim == Aim::Place || v != from[axis])?;
            self.choose(axis, from[axis], asked, across, beside, aim)
        };
        let (x, y) = match (choose(0, to[1], None), choose(1, to[0], None)) {
            (Some(x), Some(y)) if [x.0, y.0] != to && (!x.1.seen_at(1, y.0) || !y.1.seen_at(0, x.0)) => {
                // (…unless one in sight with it is as well shown there: a tile of a grid beside the one the other axis took)
                let (beside_x, beside_y) = (choose(1, x.0, Some(x.1)), choose(0, y.0, Some(y.1)));
                if beside_y.is_some_and(|(v, _)| v == x.0) || beside_x.is_some_and(|(v, _)| v == y.0) {
                    (Some(x), Some(y))
                } else if (x.0 - to[0]).abs() <= (y.0 - to[1]).abs() {
                    (Some(x), beside_x)
                } else {
                    (beside_y, Some(y))
                }
            }
            chosen => chosen,
        };
        [x, y].map(|chosen| chosen.map(|(v, _)| v))
    }

    // The areas aligned in `axis` where it is at `at`, in sight there.
    fn aligned_at(&self, axis: usize, at: [f64; 2]) -> impl Iterator<Item = &Area> {
        self.areas.iter().filter(move |a| a.aligned_at(axis, at[axis]) && a.seen_at(1 - axis, at[1 - axis]))
    }
    // The last of the areas in sight there that the snapport is within in `axis`, where it snaps in it.
    fn covered(&self, axis: usize, at: [f64; 2]) -> Option<NodeId> {
        let covers = |a: &&Area| self.how[axis] != Strictness::None && a.covers(axis, at[axis]) && a.seen_at(1 - axis, at[1 - axis]);
        self.areas.iter().rfind(covers).map(|a| a.id)
    }
    // The one it comes to rest at in each axis, at `at`: of several, one aligned in the other axis as well — where it snaps
    // in one alone the first, in sight or not (Chrome; Firefox follows none of a grid's as they move).
    fn resting_at(&self, at: [f64; 2]) -> Resting {
        [0, 1].map(|axis| {
            if self.how[1 - axis] == Strictness::None {
                return self.areas.iter().find(|a| a.aligned_at(axis, at[axis])).map(|a| a.id);
            }
            let squarely = self.aligned_at(axis, at).find(|a| a.aligned_at(1 - axis, at[1 - axis]));
            squarely.or_else(|| self.aligned_at(axis, at).next()).map(|a| a.id)
        })
    }
    // …and at the next layout, having come to rest at `noted`: of several aligned there, one the focus is in (§4.2) — none
    // if the one it was at is gone, whose neighbours it does not follow (Chrome and Firefox).
    fn rested_at(&self, arena: &RealmArena, at: [f64; 2], noted: Resting) -> Resting {
        [0, 1].map(|axis| {
            let noted = self.areas.iter().find(|a| noted[axis] == Some(a.id))?;
            let there = || self.aligned_at(axis, at);
            let focused = arena.focus.and_then(|f| there().find(|a| flat_inclusive_ancestor(arena, a.id, f)));
            focused.or(Some(noted).filter(|a| a.aligned_at(axis, at[axis]))).or_else(|| there().next()).map(|a| a.id)
        })
    }
}
impl Area {
    // Box `id`, which asks for `[block, inline]`, as an area of `p`, whose snapport is at `port` and whose offsets run over
    // `range`.
    fn of(arena: &RealmArena, id: NodeId, [block, inline]: [Align; 2], p: NodeId, port: [f64; 4], range: [[f64; 2]; 2]) -> Option<Area> {
        let (style, around) = (box_style(arena, id)?, box_style(arena, p)?);
        let at = arena.get(p)?.scroll;
        let [x, y, w, h] = grown(box_in(arena, id, p)?, scroll_margin(arena, id));
        let asked = if around.writing_mode.is_vertical() { [block, inline] } else { [inline, block] };
        let stops = style.get_box().scroll_snap_stop == ScrollSnapStop::Always;
        let mut area = Area { id, aligned: [None; 2], covering: [None; 2], seen: [[0.0; 2]; 2], stops };
        for (axis, (start, size)) in [(x, w), (y, h)].into_iter().enumerate() {
            let visible = port[axis + 2];
            let start = at[axis] + start - port[axis];
            let end = start + size - visible;
            area.seen[axis] = [start - visible, end + visible];
            // (…its start the container's, and its own where it is larger than the snapport, §5.3)
            let larger = size > visible;
            let from_far = starts_far(if larger { &style } else { &around })[axis];
            let place = match asked[axis] {
                Align::None => continue,
                Align::Center => (start + end) / 2.0,
                Align::Start if !from_far => start,
                Align::End if from_far => start,
                _ => end,
            };
            let within = |v: f64| v.clamp(range[axis][0], range[axis][1]);
            area.aligned[axis] = Some(within(place));
            area.covering[axis] = larger.then(|| [within(start), within(end)]);
        }
        Some(area)
    }
    fn aligned_at(&self, axis: usize, at: f64) -> bool {
        self.aligned[axis].is_some_and(|v| (v - at).abs() < 0.5)
    }
    fn covers(&self, axis: usize, at: f64) -> bool {
        self.covering[axis].is_some_and(|[first, last]| (first..=last).contains(&at))
    }
    fn seen_at(&self, axis: usize, at: f64) -> bool {
        self.seen[axis][0] <= at && at <= self.seen[axis][1]
    }
}

// Whether the flow of `style` starts from the far edge — the right, the bottom — in each axis, `[x, y]`.
fn starts_far(style: &ComputedValues) -> [bool; 2] {
    let [block, _, inline, _] = flow_sides(style);
    [Side::Right, Side::Bottom].map(|far| block == far || inline == far)
}
// The scroll container that captures `id` as an area of its own: the nearest that scrolls it, the root for the viewport —
// none past a fixed box, which none does.
pub(crate) fn captured_by(arena: &RealmArena, id: NodeId) -> Option<NodeId> {
    let mut at = id;
    loop {
        if arena.get(at).and_then(|n| laid(arena, n)).is_some_and(is_fixed) {
            return None;
        }
        let (p, scrolls_it) = scrolled_by(arena, at)?;
        let scrolls = arena.get(p).and_then(|n| laid(arena, n)).is_some_and(|b| b.clip & CLIP_SCROLLS != 0);
        if Some(p) == arena.layout_root || scrolls_it && scrolls {
            return Some(p);
        }
        at = p;
    }
}

// Where a scroll of box `p` to `to` ends, in the axes it asks for: at the snap position it snaps to, if it does, else
// there.
pub(crate) fn snapped(arena: &RealmArena, p: NodeId, to: [Option<f64>; 2], aim: Aim) -> [Option<f64>; 2] {
    let (Some(from), Some(c)) = (arena.get(p).map(|n| n.scroll), Container::of(arena, p)) else { return to };
    let chosen = c.snapped(from, to, aim);
    let ends = c.clamp([0, 1].map(|axis| to[axis].unwrap_or(from[axis])));
    let ends = [0, 1].map(|axis| chosen[axis].unwrap_or(ends[axis]));
    let mut resting = arena.scroll_snaps.resting.borrow_mut();
    let (was, now) = (resting.get(&p).copied(), c.resting_at(ends));
    let rests = |axis: usize| match was {
        // (…in an axis it does not ask for, where it was)
        Some(was) if to[axis].is_none() => was[axis],
        _ => now[axis].filter(|_| to[axis].is_none() || chosen[axis].is_some()),
    };
    resting.insert(p, [0, 1].map(rests));
    ends.map(Some)
}

// A container as a layout is about to replace it: where it is, and the area it rests at in each axis.
pub(crate) struct Rest {
    of: NodeId,
    was: Container,
    at: [f64; 2],
    areas: Resting,
}
pub(crate) fn rests(arena: &mut RealmArena) -> Vec<Rest> {
    let settled = std::mem::take(&mut arena.scroll_snaps.settled);
    let at_rest = |(of, was): (NodeId, Container)| {
        let at = arena.get(of)?.scroll;
        let areas = was.rested_at(arena, at, *arena.scroll_snaps.resting.borrow().get(&of)?);
        Some(Rest { of, at, areas, was })
    };
    settled.into_iter().filter_map(at_rest).collect()
}
// …and after it, the offset each moves to: where that area is aligned now — or, where it is gone or there was none, where a
// scroll to where the container is would end, content first laid out among it. One the layout left as it was stays, at a
// place a proximity container does not snap from as well. One nobody sees waits (skipped_scrollers.rs),
// and one that `waited` since the last layout starts over.
pub(crate) fn resnap(arena: &mut RealmArena, rested: &[Rest], waited: &Waiting) -> Vec<(NodeId, [f64; 2])> {
    let settled = Container::all(arena);
    let moved = |(p, c): &(NodeId, Container)| {
        let p = *p;
        if arena.waiting_scrollers.holds(p) {
            return None;
        }
        let rest = rested.iter().find(|r| r.of == p).filter(|_| !waited.holds(p));
        if rest.is_some_and(|r| arena.get(p).is_some_and(|n| r.at == n.scroll) && r.was == *c) {
            return None;
        }
        brought_back(arena, p, c, rest.map(|r| r.areas))
    };
    let moves = settled.iter().filter_map(moved).collect();
    arena.scroll_snaps.settled = settled;
    moves
}
// …and those of `ready`, which waited, as the layout stands.
pub(crate) fn snap_waiting(arena: &RealmArena, ready: &[NodeId]) -> Vec<(NodeId, [f64; 2])> {
    ready.iter().filter_map(|&p| brought_back(arena, p, &Container::of(arena, p)?, None)).collect()
}
// Where container `p`, laid out as `c`, moves to, if it moves — `kept` the areas it rested at, else those noted last.
fn brought_back(arena: &RealmArena, p: NodeId, c: &Container, kept: Option<Resting>) -> Option<(NodeId, [f64; 2])> {
    let at = arena.get(p)?.scroll;
    let kept = kept.or_else(|| arena.scroll_snaps.resting.borrow().get(&p).copied()).unwrap_or_default();
    // (…anywhere within one it still shows nothing but)
    let rests = |a: &Area, axis: usize| if a.covers(axis, at[axis]) { Some(at[axis]) } else { a.aligned[axis] };
    let kept = [0, 1].map(|axis| c.areas.iter().find(|a| c.how[axis] != Strictness::None && kept[axis] == Some(a.id)).and_then(|a| Some((rests(a, axis)?, a.id))));
    let chosen = match kept {
        [None, None] => c.snapped(at, at.map(Some), Aim::Place),
        _ => [0, 1].map(|axis| kept[axis].map(|(v, _)| v).or_else(|| Some(c.choose(axis, at[axis], at[axis], at[1 - axis], None, Aim::Place)?.0))),
    };
    let to = [0, 1].map(|axis| chosen[axis].unwrap_or(at[axis]));
    let now = c.resting_at(to);
    let resting = [0, 1].map(|axis| kept[axis].map(|(_, id)| id).or(now[axis].filter(|_| chosen[axis].is_some())));
    arena.scroll_snaps.resting.borrow_mut().insert(p, resting);
    (to != at).then_some((p, to))
}

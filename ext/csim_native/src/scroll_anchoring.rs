// SCROLL ANCHORING (CSS Scroll Anchoring 1): a scroller scrolled away from its block-start edge keeps one node of its
// content — its ANCHOR NODE — where it is in its scrollport as the layout around it moves, by moving its own offset by as
// much as the layout moved the anchor (§2.2). A lazy frame that grows above the fold, an image that loads above what
// was scrolled to, no longer pushes it out of view; Chrome and Firefox both do it.
//
// The anchor is SELECTED on the boxes of the last layout, before the next one replaces them (§2.1, Chrome's
// `NotifyBeforeLayout`), and kept from one layout to the next until it is INVALIDATED (§2.1.1): its scroller scrolled
// by anything but anchoring (scroll_boxes.rs `scroll_move`), an adjustment SUPPRESSED, the anchor gone from the tree or
// out of its scroller's reach. Each layout then measures where it put the anchor's block-start edge and moves the
// offset by the difference (`adjust`) — unless a SUPPRESSION TRIGGER fired since the last (§2.2.2): a change to a
// property that moves boxes on purpose, on the anchor or an ancestor of it up to the scroller, or an element of the
// scroller's going out of flow or back in (`ScrollAnchors::restyled`), which content that repositions itself in a
// `scroll` handler relies on.
//
// A layout is the suppression window here (§2.2.1): each pass ends one, and every geometry read runs a pass first, so
// an adjustment is never seen half-made — `scrollY` read after a change above the anchor reads it adjusted. A page
// with a scrolled box is laid out in a rendering update for a change that may move one (scroll_stirs.rs), so an adjustment
// no read asked for is made there, its `scroll` event the next update's; in contents nobody sees it waits until someone
// reads or sees them (skipped_scrollers.rs), and its anchor is chosen then (`Unseen`).
//
// The anchor is an element's box, or a TEXT node's pieces on its lines together (text_geometry.rs `text_box`): the text of a
// block that is only partly visible is a better anchor than the block, whose own top no text added in it moves.

use std::cell::RefCell;
use std::collections::HashSet;
use rustc_hash::{FxHashMap, FxHashSet};

use style::computed_values::position::T as Position;
use style::properties::ComputedValues;
use style::values::computed::OverflowAnchor;

use crate::deep_stack::on_deep_stack;
use crate::dom::{NodeId, NodeKind, RealmArena};
use crate::geometry::{anchor_children, box_style, contained, flat_inclusive_ancestor, flat_parent, has_offset, laid, placed_box, reach, scroll_range, scroll_shift, transform_chain, transformed_rect};
use crate::layout::{CLIP_SCROLLS, CLIP_X, CLIP_Y, POSITION_ABSOLUTE, POSITION_FIXED, POSITION_STICKY};
use crate::scroll_into_view::{inset, rect_in, scroll_padding};
use crate::walk::{Prior, Side};

// A realm's scroll anchors, and since its last layout the suppression triggers fired and what left the tree.
#[derive(Default)]
pub(crate) struct ScrollAnchors {
    held: FxHashMap<NodeId, Held>,
    triggers: RefCell<Triggers>,
    detached: FxHashSet<NodeId>,
    // The scrollers adjusted since the last rendering update began, those it moves going round (`Round`), and those left to
    // rest until they are scrolled.
    adjusted: FxHashSet<NodeId>,
    rounds: FxHashMap<NodeId, Round>,
    resting: FxHashSet<NodeId>,
}
// A scroller an adjustment moved in each update of late, where the content above its anchor is laid out by a scroll-driven
// animation: scrolled back by what the content shrank, it is where the content is tall again. The text has no end to that.
// Firefox 162 stops anchoring the scroller, a script's scroll or none, after ten adjustments in a row that come to nothing;
// Chrome 159 goes on for ever, but makes two of them in a frame, so what it shows stands still where the page was scrolled.
// Ten here too, and back at `base` — one of the offsets it goes through, taken anew at each power of two (Brent's cycle
// detection) — and until it is scrolled, by a script too: anchored again from there, as in Chrome — but only where a progress
// timeline follows the scroller, whatever its animations change: what a script moves to and fro in any other is anchored for as
// long as it goes on, as in Chrome.
struct Round {
    base: f64,
    times: u32,
    at: f64,
}
const ROUND_TIMES: u32 = 10;
// (…in a row: an update apart, or two)
const ROUND_GAP_MS: f64 = 34.0;
// What a scroller holds: its anchor, and the scroller's offset in its block axis as the layout began, which the adjustment
// moves from — the layout's own clamp to a range the content shrank (geometry.rs `clamped_scrolls`) is no move of the
// anchor's.
struct Held {
    anchor: Anchor,
    offset: f64,
    unseen: Option<Box<Unseen>>,
}
// An anchor node, and where a layout put its block-start edge: from its scroller's padding edge on that side, in the
// layout's coordinates — no scroll offset in it, its scroller's or another's, so a nested scroller's scroll moves no anchor
// of the one around it.
#[derive(Clone, Copy)]
struct Anchor {
    node: NodeId,
    at: f64,
}
// …of a scroller in contents nobody sees, or that the layout to come may leave unseen (skipped_scrollers.rs), or whose anchor is a
// text that layout may leave with nothing on a line (`is_blank`): what it chooses its anchor of once it is seen again, by where the last layout anybody saw had each — the one it kept, then the
// candidates of a selection on that layout's boxes, in their order — whatever became of them meanwhile (Chrome, which
// lays none of it out until then); and the suppression triggers fired since.
#[derive(Default)]
struct Unseen {
    candidates: Vec<(Anchor, Examined)>,
    triggers: Triggers,
}
impl Unseen {
    fn of(arena: &RealmArena, sc: &Scroller, kept: Anchor) -> Unseen {
        let mut found = Vec::new();
        on_deep_stack(|| survey(arena, sc, top_candidates(arena, sc), &mut found));
        let placed = found.into_iter().filter_map(|(node, examined)| Some((Anchor { node, at: sc.at(arena, node)? }, examined)));
        Unseen { candidates: std::iter::once((kept, Examined::Select)).chain(placed).collect(), triggers: Triggers::default() }
    }
    // The first that is still there: the deepest of them in one that was only partly visible.
    fn chosen(&self, arena: &RealmArena, sc: &Scroller) -> Option<Anchor> {
        let mut chosen: Option<Anchor> = None;
        for &(anchor, examined) in &self.candidates {
            if chosen.is_some_and(|around| !flat_inclusive_ancestor(arena, around.node, anchor.node)) {
                break;
            }
            if reachable(arena, sc, anchor.node) {
                chosen = Some(anchor);
                if examined == Examined::Select {
                    break;
                }
            }
        }
        chosen
    }
}
// The boxes a restyle changed a property of that §2.2.2 names — an element's, or one of its pseudo-elements' by its index
// in `walk::PSEUDOS` (`Triggers::key`) — and the elements it took out of flow or put back in.
#[derive(Default, Clone)]
struct Triggers {
    moved: HashSet<(NodeId, Option<usize>)>,
    out_of_flow: FxHashSet<NodeId>,
}

impl ScrollAnchors {
    // The nodes held, each where the layout to come tells how far it moved.
    pub(crate) fn nodes(&self) -> impl Iterator<Item = NodeId> + use<'_> {
        self.held.values().map(|held| held.anchor.node)
    }
    // `scroller` scrolled by something other than anchoring: its anchor is selected again, on the boxes of the next layout.
    pub(crate) fn forget(&mut self, scroller: NodeId) {
        self.held.remove(&scroller);
        self.rounds.remove(&scroller);
        self.resting.remove(&scroller);
    }
    // `run`, nodes with what is in them, left the tree while some box held a scroll offset, and the boxes the last layout
    // gave them went with it: put back, they are new boxes, no anchor of a selection on the old (Chrome, Firefox).
    pub(crate) fn detached(&mut self, run: &[NodeId]) {
        self.detached.extend(run);
    }
    pub(crate) fn forget_triggers(&self) {
        self.triggers.take();
    }
    // Element `id` — or its pseudo-element `which` of `walk::PSEUDOS` — restyled from `was` to `is`, where some box holds a
    // scroll offset: a suppression trigger, where it changed one of the properties §2.2.2 lists (Chrome's
    // `ScrollAnchorDisablingPropertyChanged`, its transform among them) or went from in flow to out of it, or back.
    pub(crate) fn restyled(&self, id: NodeId, which: Option<usize>, was: &ComputedValues, is: &ComputedValues) {
        let out_of_flow = |s: &ComputedValues| matches!(s.get_box().clone_position(), Position::Absolute | Position::Fixed);
        if out_of_flow(was) != out_of_flow(is) {
            self.triggers.borrow_mut().out_of_flow.insert(id);
        }
        if moves_boxes(was, is) {
            self.triggers.borrow_mut().moved.insert((id, which));
        }
    }
}

impl Triggers {
    fn extend(&mut self, more: &Triggers) {
        self.moved.extend(&more.moved);
        self.out_of_flow.extend(&more.out_of_flow);
    }
    // What a restyle of box `n` is recorded by: its element, and which pseudo-element of it `n` is, if any.
    fn key(arena: &RealmArena, n: NodeId) -> (NodeId, Option<usize>) {
        match arena.get(n).and_then(|d| d.generated_of) {
            Some((origin, which)) if !crate::dom::is_element_backed(usize::from(which)) => (origin, Some(usize::from(which))),
            _ => (n, None),
        }
    }
}

// Whether a restyle from `was` to `is` changed a property whose change suppresses an adjustment: an inset, a margin, a
// padding, a size or its min / max, `position`, or a transform.
fn moves_boxes(was: &ComputedValues, is: &ComputedValues) -> bool {
    let (wp, ip) = (was.get_position(), is.get_position());
    let (wm, im) = (was.get_margin(), is.get_margin());
    let (wd, id) = (was.get_padding(), is.get_padding());
    let (wb, ib) = (was.get_box(), is.get_box());
    wp.top != ip.top
        || wp.right != ip.right
        || wp.bottom != ip.bottom
        || wp.left != ip.left
        || wp.width != ip.width
        || wp.height != ip.height
        || wp.min_width != ip.min_width
        || wp.min_height != ip.min_height
        || wp.max_width != ip.max_width
        || wp.max_height != ip.max_height
        || wm.margin_top != im.margin_top
        || wm.margin_right != im.margin_right
        || wm.margin_bottom != im.margin_bottom
        || wm.margin_left != im.margin_left
        || wd.padding_top != id.padding_top
        || wd.padding_right != id.padding_right
        || wd.padding_bottom != id.padding_bottom
        || wd.padding_left != id.padding_left
        || wb.clone_position() != ib.clone_position()
        || wb.transform != ib.transform
        || wb.translate != ib.translate
        || wb.rotate != ib.rotate
        || wb.scale != ib.scale
}

// A scroller as the anchoring reads it: the axis its block flow runs in (`[x, y]` index) and whether its block-start
// edge is that axis's far one (`vertical-rl`), where its padding edge on that side is in the layout's coordinates, and its
// OPTIMAL VIEWING REGION — its scrollport less its `scroll-padding` (CSS Scroll Snap 1 §4) — where the page shows it, the
// viewport for the root's.
struct Scroller<'a> {
    id: NodeId,
    axis: usize,
    far: bool,
    edge: f64,
    region: [f64; 4],
    // …and the runs of the layout asked of, which say where its texts are (`TextGeometry`).
    prior: Option<&'a Prior>,
}
impl<'a> Scroller<'a> {
    fn of(arena: &RealmArena, prior: Option<&'a Prior>, id: NodeId) -> Option<Scroller<'a>> {
        let style = box_style(arena, id)?;
        let block_start = crate::walk::flow_sides(&style)[0];
        let (axis, far) = match block_start {
            Side::Top => (1, false),
            Side::Bottom => (1, true),
            Side::Left => (0, false),
            Side::Right => (0, true),
        };
        // (…its scrollport in the layout's coordinates, and the scroll shift that carries it to where the page shows it)
        let (port, [sx, sy]) = if Some(id) == arena.layout_root {
            let [w, h] = arena.viewport;
            ([0.0, 0.0, w, h], [0.0; 2])
        } else {
            let b = laid(arena, arena.get(id)?)?;
            let e = b.edges.unwrap_or([0.0; 12]);
            ([b.x + e[7], b.y + e[4], b.w - e[5] - e[7], b.h - e[4] - e[6]], scroll_shift(arena, id))
        };
        let [x, y, w, h] = port;
        let edge = if far { [x + w, y + h][axis] } else { [x, y][axis] };
        let region = inset([x - sx, y - sy, w, h], scroll_padding(arena, id, [w, h]));
        Some(Scroller { id, axis, far, edge, region, prior })
    }
    // Its offset in its block axis.
    fn offset(&self, arena: &RealmArena) -> f64 {
        crate::scroll_boxes::shown_offset(arena, self.id, self.axis)
    }
    // `rect` of box `node`, in the layout's coordinates, where the transforms on it and around it in this scroller put
    // it: a box is seen, and moved, where it is drawn, not where it was laid out (Chrome, Firefox).
    fn transformed(&self, arena: &RealmArena, node: NodeId, rect: [f64; 4]) -> [f64; 4] {
        let Some(chain) = transform_chain(arena, node) else { return rect };
        let [x, y, w, h] = rect;
        let [sx, sy] = scroll_shift(arena, node);
        let shown = transformed_rect(&chain, [x - sx, y - sy, w, h]);
        let shown = if Some(self.id) == arena.layout_root { Some(shown) } else { rect_in(arena, shown, self.id) };
        shown.map_or(rect, |[x, y, w, h]| [x + sx, y + sy, w, h])
    }
    // Where the layout put `node`: an element's box, or a text's.
    fn placed(&self, arena: &RealmArena, node: NodeId) -> Option<[f64; 4]> {
        if is_text(arena, node) { arena.with_text(self.prior, |g| arena.text_box(g, node))? } else { placed_box(arena, node) }
    }
    // Where the layout put `node`'s block-start edge, from this scroller's (`Anchor::at`).
    fn at(&self, arena: &RealmArena, node: NodeId) -> Option<f64> {
        let [x, y, w, h] = self.transformed(arena, node, self.placed(arena, node)?);
        let start = if self.far { [x + w, y + h][self.axis] } else { [x, y][self.axis] };
        Some(start - self.edge)
    }
}

// What examining a candidate came to (§2.1, Chrome's `ExamineResult`): not an anchor, nor anything in it; an anchor; an
// anchor unless something in it is; or no anchor itself — a non-atomic inline — but its content may hold one.
#[derive(Clone, Copy, PartialEq)]
enum Examined {
    Skip,
    Select,
    Constrain,
    Descend,
}

// Before a layout replaces the boxes of the last: each scroller whose offset in its block axis is not 0, and whose
// `overflow-anchor` is not `none`, holds its anchor — the one it kept, where that is still in its reach, else one selected
// on these boxes. Every other scroller holds none, and one that waited to be seen what it held as it was last.
pub(crate) fn hold(arena: &mut RealmArena, prior: Option<&Prior>) {
    if arena.scrolled_nodes.is_empty() && arena.scroll_anchors.held.is_empty() {
        arena.scroll_anchors.detached.clear();
        return;
    }
    let mut held = std::mem::take(&mut arena.scroll_anchors.held);
    held.retain(|s, _| arena.scrolled_nodes.contains(s));
    let mut resting = std::mem::take(&mut arena.scroll_anchors.resting);
    resting.retain(|s| arena.scrolled_nodes.contains(s));
    let mut may_wait = crate::skipped_scrollers::Hiders::that_may();
    for &s in &arena.scrolled_nodes {
        if arena.waiting_scrollers.holds(s) {
            if let Some(unseen) = held.get_mut(&s).and_then(|h| h.unseen.as_mut()) {
                unseen.candidates.retain(|(anchor, _)| !arena.scroll_anchors.detached.contains(&anchor.node));
            }
            continue;
        }
        let anchored = (!opted_out(arena, s) && !resting.contains(&s))
            .then(|| Scroller::of(arena, prior, s))
            .flatten()
            .filter(|sc| sc.offset(arena) != 0.0)
            .and_then(|sc| {
                let kept = held.get(&s).map(|h| h.anchor.node).filter(|&node| reachable(arena, &sc, node));
                let node = kept.or_else(|| select(arena, &sc))?;
                let anchor = Anchor { node, at: sc.at(arena, node)? };
                let waits = may_wait.of(arena, s).is_some() || is_blank(arena, node);
                let unseen = waits.then(|| Box::new(Unseen::of(arena, &sc, anchor)));
                Some(Held { anchor, offset: sc.offset(arena), unseen })
            });
        match anchored {
            Some(h) => held.insert(s, h),
            None => held.remove(&s),
        };
    }
    arena.scroll_anchors.held = held;
    arena.scroll_anchors.resting = resting;
    arena.scroll_anchors.detached.clear();
}

// After the layout: the offset each scroller holding an anchor moves to, by as much as the layout moved the anchor's
// block-start edge in its block axis — none where it did not move, or a suppression trigger fired, which invalidates the
// anchor, as the scroller being one no more does (Chrome and Firefox). The move clamps it to the range the scroller's box
// has now (scroll_boxes.rs `layout_move`). One nobody sees waits. The triggers are spent.
pub(crate) fn adjust(arena: &mut RealmArena, prior: Option<&Prior>) -> Vec<(NodeId, [f64; 2])> {
    let triggers = std::mem::take(&mut *arena.scroll_anchors.triggers.borrow_mut());
    let mut held = std::mem::take(&mut arena.scroll_anchors.held);
    let mut moves = Vec::new();
    held.retain(|&s, h| {
        if arena.waiting_scrollers.holds(s) {
            if let Some(unseen) = &mut h.unseen {
                unseen.triggers.extend(&triggers);
            }
            return true;
        }
        settled(arena, prior, s, h, &triggers, &mut moves)
    });
    arena.scroll_anchors.held = held;
    arena.scroll_anchors.adjusted.extend(moves.iter().map(|&(s, _)| s));
    // (…in tree order: Chrome 159; Firefox 162 has another, of no order in the page)
    moves.sort_by_cached_key(|&(s, _)| crate::style::tree_path(arena, s));
    moves
}
// …and those of `ready`, which waited.
pub(crate) fn adjust_waiting(arena: &mut RealmArena, prior: Option<&Prior>, ready: &[NodeId]) -> Vec<(NodeId, [f64; 2])> {
    let mut held = std::mem::take(&mut arena.scroll_anchors.held);
    let mut moves = Vec::new();
    for s in ready {
        if held.get_mut(s).is_some_and(|h| !settled(arena, prior, *s, h, &Triggers::default(), &mut moves)) {
            held.remove(s);
        }
    }
    arena.scroll_anchors.held = held;
    moves
}
// As a rendering update begins, at `now`: the scrollers a progress timeline follows (`followed`) whose adjustments since the
// last go round (`Round`) are anchored no more until they are scrolled.
pub(crate) fn rest(arena: &mut RealmArena, now: f64, followed: impl Fn(&RealmArena, NodeId) -> bool) {
    for s in std::mem::take(&mut arena.scroll_anchors.adjusted) {
        let Some(offset) = Scroller::of(arena, None, s).filter(|_| followed(arena, s)).map(|sc| sc.offset(arena)) else { continue };
        let round = arena.scroll_anchors.rounds.entry(s).or_insert(Round { base: offset, times: 0, at: now });
        if now - round.at > ROUND_GAP_MS {
            *round = Round { base: offset, times: 0, at: now };
        }
        round.times += 1;
        round.at = now;
        if round.times >= ROUND_TIMES && (offset - round.base).abs() < 1e-3 {
            arena.scroll_anchors.rounds.remove(&s);
            arena.scroll_anchors.held.remove(&s);
            arena.scroll_anchors.resting.insert(s);
        } else if round.times.is_power_of_two() {
            round.base = offset;
        }
    }
}
// Whether scroller `s` keeps the anchor it `held` where the layout put it, the move that takes noted in `moves`.
fn settled(arena: &RealmArena, prior: Option<&Prior>, s: NodeId, held: &mut Held, triggers: &Triggers, moves: &mut Vec<(NodeId, [f64; 2])>) -> bool {
    let Some(sc) = Scroller::of(arena, prior, s).filter(|_| has_offset(arena, s)) else { return false };
    if let Some(mut unseen) = held.unseen.take() {
        unseen.triggers.extend(triggers);
        let Some(anchor) = unseen.chosen(arena, &sc) else { return false };
        held.anchor = anchor;
        return settled(arena, prior, s, held, &unseen.triggers, moves);
    }
    let Held { anchor, offset, .. } = held;
    let Some(at) = sc.at(arena, anchor.node) else { return false };
    let Some([min, max]) = scroll_range(arena, s).map(|range| range[sc.axis]) else { return false };
    let delta = at - anchor.at;
    // (…nor by one in a box that goes with other scrolling than the scroller's, that of what it is placed by: anchors.rs)
    if delta == 0.0 || !within(arena, &sc, Some(anchor.node), |n| crate::anchors::is_carried(arena, n)) {
        // (…one the range alone scrolled has its anchor selected anew, §2.1.1: Firefox 162; Chrome 159 keeps the one it had. The
        // range an adjustment ends at does not, being one "originating from scroll anchoring": both)
        return (min..=max).contains(offset);
    }
    // (…nor for an offset the scroller has no more of, scrolled from its other edge now: Chrome and Firefox)
    if *offset < 0.0 && min == 0.0 || *offset > 0.0 && max == 0.0 || suppressed(arena, s, anchor.node, triggers) {
        return false;
    }
    let Some(node) = arena.get(s) else { return false };
    let mut to = node.scroll;
    to[sc.axis] = *offset + delta;
    anchor.at = at;
    moves.push((s, to));
    true
}

// Whether a suppression trigger fired for `scroller`'s adjustment to `anchor`: a property changed on the anchor or an
// ancestor of it up to the scroller, or anything in the scroller went out of flow or back in.
fn suppressed(arena: &RealmArena, scroller: NodeId, anchor: NodeId, triggers: &Triggers) -> bool {
    std::iter::successors(Some(anchor), |&n| (n != scroller).then(|| flat_parent(arena, n)).flatten()).any(|n| triggers.moved.contains(&Triggers::key(arena, n)))
        || triggers.out_of_flow.iter().any(|&n| flat_inclusive_ancestor(arena, scroller, n))
}

// Whether the box the last layout gave `id` is one no more: its style is `display: none` now, an excluded subtree (§2.1),
// or it left the tree since (`ScrollAnchors::detached`).
fn boxless(arena: &RealmArena, id: NodeId, style: &ComputedValues) -> bool {
    style.get_box().clone_display().is_none() || arena.scroll_anchors.detached.contains(&id)
}

fn is_text(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| n.kind == NodeKind::Text)
}

// Whether `id` is a text with nothing in it now, or white space alone, which may be on no line.
fn is_blank(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| n.kind == NodeKind::Text && n.data.iter().all(|&u| matches!(u, 0x09 | 0x0A | 0x0C | 0x0D | 0x20)))
}

// Whether `id` opts out of anchoring — `overflow-anchor: none` (§3): a scroller, for its own anchor; any other element,
// for itself and its content.
fn opted_out(arena: &RealmArena, id: NodeId) -> bool {
    box_style(arena, id).is_some_and(|s| s.get_box().overflow_anchor == OverflowAnchor::None)
}

// Whether `node` is in an EXCLUDED SUBTREE of `sc`'s (§2.1) by its position: fixed or sticky, which no scroll of `sc`'s
// moves as it moves the rest, or absolutely positioned in a block outside it — the viewport's scrolling moves a box
// whose block is the initial one, so none of the root's is (Chrome's `CandidateMayMoveWithScroller`). Asked of the box
// the last layout laid out as well as of the style now: an anchor is selected on that layout's boxes, and a box laid
// out fixed is where no scroll moved it, whatever its style says since.
fn stays_put(arena: &RealmArena, sc: &Scroller, node: NodeId, style: &ComputedValues) -> bool {
    let laid_as = arena.get(node).and_then(|n| laid(arena, n)).map_or(0, |b| b.position);
    let stays = |position: u8| match position {
        POSITION_FIXED | POSITION_STICKY => true,
        POSITION_ABSOLUTE if Some(sc.id) != arena.layout_root => {
            !arena.get(node).and_then(|n| n.containing_block).is_some_and(|cb| flat_inclusive_ancestor(arena, sc.id, cb))
        }
        _ => false,
    };
    stays(laid_as) || stays(crate::walk::position_code(style.get_box().clone_position()))
}

// Whether `n` roots an excluded subtree of `sc`'s (§2.1) as an ancestor of a candidate: it opts out, or stays put.
fn excludes(arena: &RealmArena, sc: &Scroller, n: NodeId) -> bool {
    opted_out(arena, n) || box_style(arena, n).is_some_and(|s| stays_put(arena, sc, n, &s))
}

// Whether the walk up from `from` meets `sc` before an element `stop` holds for.
fn within(arena: &RealmArena, sc: &Scroller, from: Option<NodeId>, mut stop: impl FnMut(NodeId) -> bool) -> bool {
    let mut at = from;
    while let Some(n) = at.filter(|&n| n != sc.id) {
        if stop(n) {
            return false;
        }
        at = flat_parent(arena, n);
    }
    at.is_some()
}

// Whether the anchor `sc` kept is still one it may keep: a box of the last layout's, in `sc`, in no excluded subtree —
// as things are now too (`boxless`), though the last layout's box is still there to read.
fn reachable(arena: &RealmArena, sc: &Scroller, node: NodeId) -> bool {
    let root = Some(sc.id) == arena.layout_root;
    if is_text(arena, node) {
        let kept = !arena.scroll_anchors.detached.contains(&node) && sc.placed(arena, node).is_some();
        return kept && flat_parent(arena, node).is_some_and(|p| p == sc.id || in_reach(arena, sc, p));
    }
    (node != sc.id || root) && arena.get(node).is_some_and(|n| laid(arena, n).is_some()) && in_reach(arena, sc, node)
}
// …as element `node` is, and what is round it.
fn in_reach(arena: &RealmArena, sc: &Scroller, node: NodeId) -> bool {
    let gone = |n| box_style(arena, n).is_none_or(|s| boxless(arena, n, &s));
    !gone(node) && within(arena, sc, Some(node), |n| gone(n) || excludes(arena, sc, n))
}

// The anchor node §2.1 selects for `sc` on the boxes of the last layout: the focused element where it is editable and a
// viable candidate (a PRIORITY CANDIDATE), else the first its content's candidates yield, in tree order — the root's
// own box, for the viewport's: the viewport's scroller is no box of the page's, and the root a candidate in it.
fn select(arena: &RealmArena, sc: &Scroller) -> Option<NodeId> {
    if let Some(focused) = priority_candidate(arena, sc) {
        return Some(focused);
    }
    let mut anchor = None;
    on_deep_stack(|| top_candidates(arena, sc).into_iter().any(|c| find(arena, sc, c, &mut anchor)));
    anchor
}
fn top_candidates(arena: &RealmArena, sc: &Scroller) -> Vec<NodeId> {
    if Some(sc.id) == arena.layout_root { vec![sc.id] } else { with_contained(arena, sc.id, scrolled(arena, sc.id)) }
}

// What box `id` holds that its own scrolling moves: all but a fieldset's rendered legend.
fn scrolled(arena: &RealmArena, id: NodeId) -> Vec<NodeId> {
    let mut children = anchor_children(arena, id);
    children.retain(|&c| !arena.get(c).and_then(|n| laid(arena, n)).is_some_and(|b| b.legend));
    children
}

// The anchor a PRIORITY CANDIDATE yields (§2.1): the focused element where it is editable (Chrome: in an editing host),
// its box — or, a non-atomic inline, its nearest ancestor's that is no inline — where that is `sc`'s content outside any
// scroller inside it and in no excluded subtree, examined as any candidate: itself, or deeper content of it where it is
// only partly visible — a paragraph of a tall editor scrolled to, where the editor's own top would never move.
fn priority_candidate(arena: &RealmArena, sc: &Scroller) -> Option<NodeId> {
    let focused = arena.focus.filter(|&f| arena.is_editable(f))?;
    let mut node = focused;
    while arena.get(node).is_some_and(|n| laid(arena, n).is_none()) {
        node = flat_parent(arena, node)?;
    }
    let scrolls = |n| arena.get(n).and_then(|nd| laid(arena, nd)).is_some_and(|b| b.clip & CLIP_SCROLLS != 0);
    if !within(arena, sc, flat_parent(arena, node), |n| scrolls(n) || excludes(arena, sc, n)) {
        return None;
    }
    let mut anchor = None;
    on_deep_stack(|| find(arena, sc, node, &mut anchor));
    anchor
}

// The CANDIDATE EXAMINATION of §2.1 from `c` down (Chrome's `FindAnchorRecursive`): `anchor` the deepest viable candidate
// found so far; whether the search ends here.
fn find(arena: &RealmArena, sc: &Scroller, c: NodeId, anchor: &mut Option<NodeId>) -> bool {
    let examined = examine(arena, sc, c);
    match examined {
        Examined::Skip => return false,
        Examined::Select => {
            *anchor = Some(c);
            return true;
        }
        Examined::Constrain => *anchor = Some(c),
        Examined::Descend => {}
    }
    // (…deep content first: a descendant fully or partly visible is a better anchor than the box around it)
    let deeper = with_contained(arena, c, anchor_children(arena, c));
    deeper.into_iter().any(|n| on_deep_stack(|| find(arena, sc, n, anchor))) || examined == Examined::Constrain
}
// …and all it could come to, were those before one gone: each candidate that is an anchor, in tree order.
fn survey(arena: &RealmArena, sc: &Scroller, candidates: Vec<NodeId>, found: &mut Vec<(NodeId, Examined)>) {
    for c in candidates {
        let examined = examine(arena, sc, c);
        if matches!(examined, Examined::Select | Examined::Constrain) {
            found.push((c, examined));
        }
        if matches!(examined, Examined::Constrain | Examined::Descend) {
            on_deep_stack(|| survey(arena, sc, with_contained(arena, c, anchor_children(arena, c)), found));
        }
    }
}
// What box `c` holds: its `children`, and then the positioned boxes deeper in it that it is the containing block of — which
// the examination of what is between comes to only where that is no box out of view (Chrome's `FindAnchorInOOFs`).
fn with_contained(arena: &RealmArena, c: NodeId, mut children: Vec<NodeId>) -> Vec<NodeId> {
    children.extend(contained(arena, c));
    children
}

// One candidate (§2.1): skipped in an excluded subtree or with a box of the last layout's that is one no more (`boxless`),
// though it is still there to read, or where its box takes no room or lies wholly outside `sc`'s region; selected
// where it lies wholly inside it; else an anchor unless its content holds a better one. A non-atomic inline is no
// anchor, only the way to what it holds.
fn examine(arena: &RealmArena, sc: &Scroller, c: NodeId) -> Examined {
    if is_text(arena, c) {
        let there = !arena.scroll_anchors.detached.contains(&c);
        return sc.placed(arena, c).filter(|_| there).map_or(Examined::Skip, |rect| seen(arena, sc, c, rect));
    }
    let Some(style) = box_style(arena, c) else { return Examined::Skip };
    if boxless(arena, c, &style) || style.get_box().overflow_anchor == OverflowAnchor::None || stays_put(arena, sc, c, &style) {
        return Examined::Skip;
    }
    let Some(b) = arena.get(c).and_then(|n| laid(arena, n)) else { return Examined::Descend };
    // (…its SCROLL ANCHORING BOUNDING RECT: its border box, which a box that does not clip its content extends down to
    // the end of its scrollable overflow — Chrome's `RelativeBounds`, which extends no other edge)
    let mut h = b.h;
    if b.clip & (CLIP_X | CLIP_Y) == 0 {
        if let Some([_, _, _, bottom]) = reach(arena, c) {
            h = h.max(bottom - b.y);
        }
    }
    seen(arena, sc, c, [b.x, b.y, b.w, h])
}
// …by how much of its `rect`, in the layout's coordinates, is in the region.
fn seen(arena: &RealmArena, sc: &Scroller, c: NodeId, rect: [f64; 4]) -> Examined {
    let [x, y, w, h] = sc.transformed(arena, c, rect);
    let [sx, sy] = scroll_shift(arena, c);
    let [x, y] = [x - sx, y - sy];
    let [rx, ry, rw, rh] = sc.region;
    if w <= 0.0 || h <= 0.0 || x >= rx + rw || x + w <= rx || y >= ry + rh || y + h <= ry {
        return Examined::Skip;
    }
    if x >= rx && y >= ry && x + w <= rx + rw && y + h <= ry + rh {
        Examined::Select
    } else {
        Examined::Constrain
    }
}

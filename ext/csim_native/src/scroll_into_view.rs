// Bringing a box into view — and a driver's scroll of one — which scroll boxes move, and to where: planned over the
// boxes the last layout left, and applied by the caller in order through the `scrollLeft` / `scrollTop` setters, which
// fire the events (layout.js `applyScrollPlan`). Each step of a plan is applied while the plan is made, since an inner
// scroller's move is what carries the target for the outer ones, and the offsets are put back before it is answered.

use crate::dom::{NodeId, RealmArena};
use crate::geometry::{box_style, edges, flat_parent, inverse_homography, is_fixed, is_table_box, laid, laid_out_box, rendered_box, scroll_range, transform_chain, transformed_rect};
use crate::walk::Side;
use crate::layout::CLIP_SCROLLS;
use crate::scroll_boxes::scroll_holder;
use crate::style::StyleEngine;

// Where a box is aligned in a scrollport along one axis (`ScrollIntoViewOptions`' `block` / `inline`), by the code the
// bindings name it with (layout.js `ALIGN`).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Align {
    Start = 0,
    Center = 1,
    End = 2,
    Nearest = 3,
}
impl Align {
    fn of(code: i32) -> Align {
        [Align::Center, Align::End, Align::Nearest].into_iter().find(|&a| a as i32 == code).unwrap_or(Align::Start)
    }
}

// The plan for CSSOM View §12.4's `scrollIntoView`: for EVERY ancestor scrolling box, innermost outwards — the
// viewport the last of them — the move that aligns `id`'s border box, grown by its `scroll-margin`, as `block` and
// `inline` ask, clamped to the box's range. Empty for an element with no box (§12.4 stops there: running the alignment
// against a zero rect scrolled the page toward its top) or a fixed one, which no scroller moves; and none past a fixed
// ancestor, which carries `id` with it — scrolling what lies outside it would move the page under it, and the target
// not at all.
fn cssom_plan(arena: &mut RealmArena, id: NodeId, block: Align, inline: Align) -> Vec<(NodeId, [f64; 2])> {
    let root = arena.layout_root;
    if rendered_box(arena, id).is_none() || Some(id) != root && arena.get(id).and_then(|n| laid(arena, n)).is_some_and(is_fixed) {
        return Vec::new();
    }
    // (…the box scrolled to is the border box grown by the gap a page asks to be left around it — how a site with a
    // fixed header keeps an anchor from landing under it)
    let margin = box_style(arena, id).map_or([0.0; 4], |s| {
        let m = s.get_margin();
        [m.clone_scroll_margin_top(), m.clone_scroll_margin_right(), m.clone_scroll_margin_bottom(), m.clone_scroll_margin_left()].map(|l| f64::from(l.px()))
    });
    let start = if Some(id) == root { root } else { flat_parent(arena, id) };
    align_through(arena, start, |arena| rendered_box(arena, id), margin, block, inline).0
}
// …and for a box in the document of the navigable `container` holds — `rect`, in that document's viewport — the
// container's document's part of it: its scrolling boxes from the container's out (CSSOM View "scroll a target into
// view": "for each ancestor element or viewport that establishes a scrolling box", the documents of ancestor navigables
// among them), the box carried by each, and where it is in this document's viewport once they moved.
fn frame_plan(arena: &mut RealmArena, container: NodeId, rect: [f64; 4], block: Align, inline: Align) -> (Vec<(NodeId, [f64; 2])>, Option<[f64; 4]>) {
    let in_viewport = |arena: &RealmArena| {
        let [x, y, ..] = rendered_box(arena, container)?;
        let e = edges(arena, container).unwrap_or([0.0; 12]);
        Some([x + e[7] + e[3] + rect[0], y + e[4] + e[0] + rect[1], rect[2], rect[3]])
    };
    align_through(arena, Some(container), in_viewport, [0.0; 4], block, inline)
}
// The moves of every scrolling box from `start` out — the viewport the last — that align the target box (`target`: where
// it is in the viewport as the boxes stand), grown by `margin`, as `block` and `inline` ask; none past a fixed box, which
// carries it; and where the target is once they moved.
fn align_through(
    arena: &mut RealmArena,
    start: Option<NodeId>,
    target: impl Fn(&RealmArena) -> Option<[f64; 4]>,
    margin: [f64; 4],
    block: Align,
    inline: Align,
) -> (Vec<(NodeId, [f64; 2])>, Option<[f64; 4]>) {
    let root = arena.layout_root;
    let [top, right, bottom, left] = margin;
    let mut plan = Plan::default();
    let mut at = start;
    while let Some(p) = at {
        let is_root = Some(p) == root;
        let pb = arena.get(p).and_then(|n| laid(arena, n)).copied();
        if is_root || pb.is_some_and(|b| b.clip & CLIP_SCROLLS != 0) {
            if let (Some(port), Some([x, y, w, h])) = (scrollport(arena, p, is_root), target(arena).and_then(|r| rect_in(arena, r, p))) {
                let [ax, ay] = physical(arena, p, block, inline);
                let dy = align_delta(y - top - port[1], h + top + bottom, port[3], ay);
                let dx = align_delta(x - left - port[0], w + left + right, port[2], ax);
                if dx != 0.0 || dy != 0.0 {
                    plan.step(arena, p, [dx, dy]);
                }
            }
            if is_root {
                break;
            }
        }
        if pb.is_some_and(|b| is_fixed(&b)) {
            break;
        }
        at = flat_parent(arena, p);
    }
    let landed = target(arena);
    (plan.done(arena), landed)
}

// The plan a driver's interaction runs first (Blink's `scrollIntoViewIfNeeded`, CDP `DOM.scrollIntoViewIfNeeded`, which
// Cuprite and Playwright click through, and ChromeDriver's element click): every scroll box from the innermost out that
// `id` does not fully show in — the viewport the last — moved by `delta_if_needed`, and none it does. A gratuitous
// scroll moves the page out from under the rest of a test, and fires `scroll` at every ancestor an editor or a virtual
// scroller reacts to; but one that shows only PART of it is moved, `overflow: hidden` included (Chrome 158 through
// ChromeDriver and CDP alike: a 100px-wide block 80px into a 100px `overflow: hidden` box scrolls it to 80 and clicks
// the block's centre).
fn if_needed_plan(arena: &mut RealmArena, id: NodeId, nearest: bool) -> Vec<(NodeId, [f64; 2])> {
    let root = arena.layout_root;
    let [vw, vh] = arena.viewport;
    if rendered_box(arena, id).is_none() {
        return Vec::new();
    }
    let mut plan = Plan::default();
    let mut at = Some(id);
    while let Some(p) = at {
        at = flat_parent(arena, p);
        let is_root = Some(p) == root;
        let scrolls = arena.get(p).and_then(|n| laid(arena, n)).is_some_and(|b| b.clip & CLIP_SCROLLS != 0);
        if !is_root && !(p != id && scrolls) {
            continue;
        }
        let visible = if is_root { Some([0.0, 0.0, vw, vh]) } else { laid_out_box(arena, p) };
        let (Some([vx, vy, vw, vh]), Some([x, y, w, h])) = (visible, box_in(arena, id, p)) else { continue };
        // (…already fully showing in THIS box: left alone, the one case Blink's `IfNeeded` does nothing for)
        if fits_within(x - vx, w, vw) && fits_within(y - vy, h, vh) {
            continue;
        }
        let dx = delta_if_needed(x - vx, w, vw, nearest);
        let dy = delta_if_needed(y - vy, h, vh, nearest);
        if dx != 0.0 || dy != 0.0 {
            plan.step(arena, p, [dx, dy]);
        }
    }
    plan.done(arena)
}

// The scrollport `p` aligns against, `[x, y, w, h]` in viewport coordinates: the viewport for the root, else its PADDING
// box — borders neither scroll nor count toward the span (Chrome aligns `end` against `top + clientHeight`) — where the
// page's scrolling put it, untransformed, as the clip is and as its client box is.
fn scrollport(arena: &RealmArena, p: NodeId, is_root: bool) -> Option<[f64; 4]> {
    if is_root {
        let [w, h] = arena.viewport;
        return Some([0.0, 0.0, w, h]);
    }
    let [x, y, w, h] = laid_out_box(arena, p)?;
    let e = edges(arena, p).unwrap_or([0.0; 12]);
    // (…the CLIENT box: a table's is its border box, its borders sitting in its grid)
    let table = box_style(arena, p).is_some_and(|s| is_table_box(arena, p, &s));
    let [cw, ch] = if table { [w, h] } else { [(w - e[5] - e[7]).max(0.0), (h - e[4] - e[6]).max(0.0)] };
    Some([x + e[7], y + e[4], cw, ch])
}

// A plan as it is made: where each box it moved goes, and where each was — held only until it is put back.
#[derive(Default)]
struct Plan {
    moves: Vec<(NodeId, [f64; 2])>,
    was: Vec<(NodeId, [f64; 2])>,
}
impl Plan {
    // Move `p` by `delta`, clamped to its range — applied now, so the boxes outside it see it.
    fn step(&mut self, arena: &mut RealmArena, p: NodeId, delta: [f64; 2]) {
        let Some(was) = arena.get(p).map(|n| n.scroll) else { return };
        let to = match scroll_range(arena, p) {
            Some(range) => [0, 1].map(|a| (was[a] + delta[a]).clamp(range[a][0], range[a][1])),
            None => [was[0] + delta[0], was[1] + delta[1]],
        };
        // (…a box its range holds where it is — one that clips without scrolling, `overflow: hidden` on content that
        // fits — is no move: nothing of the page's is touched, not even the generation a scroll moves)
        if to == was {
            return;
        }
        self.was.push((p, was));
        self.moves.push((p, to));
        set_scroll(arena, p, to);
    }
    // …and answered with every offset it moved put back as it was: the caller applies the moves through the setters,
    // which compare against what a box has now and fire the events.
    fn done(self, arena: &mut RealmArena) -> Vec<(NodeId, [f64; 2])> {
        for &(p, was) in self.was.iter().rev() {
            set_scroll(arena, p, was);
        }
        self.moves
    }
}

fn set_scroll(arena: &mut RealmArena, p: NodeId, to: [f64; 2]) {
    arena.scrolled();
    if let Some(node) = arena.get_mut_quietly(p) {
        node.scroll = to;
    }
}

// `id`'s border box in `p`'s own coordinates — the frame its scrollport and its offsets are in: the box the page
// measures, mapped back through every transform on `p`'s way to the viewport (Chrome scrolls a `scale(0.5)` scroller
// to the target's offset in its content, 400, not to where the halved box is drawn, 198.5). None where a transform
// flattens it, and nothing maps back.
fn box_in(arena: &RealmArena, id: NodeId, p: NodeId) -> Option<[f64; 4]> {
    rect_in(arena, rendered_box(arena, id)?, p)
}
// …a rect of the viewport's so.
fn rect_in(arena: &RealmArena, r: [f64; 4], p: NodeId) -> Option<[f64; 4]> {
    match transform_chain(arena, p) {
        Some(m) => Some(transformed_rect(&inverse_homography(&m)?, r)),
        None => Some(r),
    }
}

// `block` and `inline` as the alignments on `p`'s physical axes, `[x, y]` (CSSOM View §12.3 reads them in the scroll
// box's writing mode): a vertical mode's block axis is the horizontal one, and an axis whose start is its right or
// bottom edge — an rtl inline axis, a `vertical-rl` block axis — has its start and end the other way about.
fn physical(arena: &RealmArena, p: NodeId, block: Align, inline: Align) -> [Align; 2] {
    let Some(style) = box_style(arena, p) else { return [inline, block] };
    let [block_start, _, inline_start, _] = crate::walk::flow_sides(&style);
    let flip = |a: Align, far: bool| match (a, far) {
        (Align::Start, true) => Align::End,
        (Align::End, true) => Align::Start,
        _ => a,
    };
    if matches!(block_start, Side::Left | Side::Right) {
        [flip(block, block_start == Side::Right), flip(inline, inline_start == Side::Bottom)]
    } else {
        [flip(inline, inline_start == Side::Right), flip(block, block_start == Side::Bottom)]
    }
}

// CSSOM View §12.3 for one axis: how far the scroller must move so a box at `pos` (scrollport-relative) of length `size`
// sits where `align` asks in a `visible`-long scrollport. `nearest` is the one that may not move: not while the box
// fully fits, else the least move to the closer edge — crossing over for a box LONGER than the port, where a start edge
// sticking out aligns the END edge (the minimal move, since the long box covers the port either way).
fn align_delta(pos: f64, size: f64, visible: f64, align: Align) -> f64 {
    match align {
        Align::Center => pos - (visible - size) / 2.0,
        Align::End => (pos + size) - visible,
        Align::Start => pos,
        Align::Nearest if fits_within(pos, size, visible) => 0.0,
        Align::Nearest if pos < 0.0 => if size > visible { (pos + size) - visible } else { pos },
        Align::Nearest => if size > visible { pos } else { (pos + size) - visible },
    }
}

// Blink's `ScrollAlignment::CenterIfNeeded` for one axis, each branch measured against Chrome 151: FULLY SHOWN — inside
// the port, or covering it — moves nothing; PARTIALLY shown moves the least to the closer edge (a 1000px panel 100px
// down a 681px viewport lands at 100); ENTIRELY out of view is CENTRED, rounded to a whole pixel as Blink keeps a scroll
// offset, half up (1549 for the 1548.5 the centre works out to, from above and from below alike). `nearest` takes the
// least move in every case, as Selenium's element-click does.
fn delta_if_needed(pos: f64, size: f64, visible: f64, nearest: bool) -> f64 {
    if fits_within(pos, size, visible) {
        return 0.0;
    }
    let least = if pos < 0.0 || size > visible { pos } else { (pos + size) - visible };
    if nearest || (pos < visible && pos + size > 0.0) {
        return least;
    }
    crate::walk::js_round(pos - (visible - size) / 2.0)
}

// Is a box at `pos` of length `size` fully shown in a `visible`-long port — inside it, or covering it?
fn fits_within(pos: f64, size: f64, visible: f64) -> bool {
    (pos >= 0.0 && pos + size <= visible) || (pos <= 0.0 && pos + size >= visible)
}

// How a driver scrolls the box an element's scroll moves (Capybara's `scroll_to` and `scroll_to(:current, offset:)`): to
// a point, by an offset from where it is, or to a keyword's place on the block axis — its top, its bottom, its middle —
// the inline axis staying.
const SCROLL_TO: i32 = 0;
const SCROLL_BY: i32 = 1;
const SCROLL_TOP: i32 = 2;
const SCROLL_BOTTOM: i32 = 3;
const SCROLL_CENTER: i32 = 4;

// The plan for a driver's scroll of `id` (`how`, `given` its point or offset): the move of the box that keeps its offset
// (scroll_boxes.rs `scroll_holder`) — the VIEWPORT's, kept on the root, for the document's scrolling element; none for
// the root in quirks mode, where a real driver's `scrollTo` on `<html>` moves nothing (which is why Capybara's
// `scroll_to` takes `quirks: true` to aim at the body); `id`'s own for any other element, as a real driver's
// `body.scrollTo()` in standards mode moves the body alone — the bottom the far end of its range, where
// `scroll_to(:bottom)` goes, and clamped to that range, as a browser clamps a scroll past the end to the end and a page
// reads the same number back as `scrollHeight - clientHeight`. A box with no box has none, and goes to 0.
fn driver_plan(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, quirks: bool, how: i32, given: [f64; 2], now: f64) -> Vec<(NodeId, [f64; 2])> {
    let Some(p) = scroll_holder(engine, arena, id, quirks, now) else { return Vec::new() };
    let Some(at) = arena.get(p).map(|n| n.scroll) else { return Vec::new() };
    let range = scroll_range(arena, p);
    let end = range.map_or(0.0, |r| r[1][1]);
    let to = match how {
        SCROLL_TO => given,
        SCROLL_BY => [at[0] + given[0], at[1] + given[1]],
        SCROLL_TOP => [at[0], 0.0],
        SCROLL_BOTTOM => [at[0], end],
        SCROLL_CENTER => [at[0], end / 2.0],
        _ => at,
    };
    vec![(p, [0, 1].map(|axis| range.map_or(0.0, |r| to[axis].max(r[axis][0]).min(r[axis][1]))))]
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    crate::dom::register(scope, ns, "scrollIntoViewPlan", plan_op, context_id);
    crate::dom::register(scope, ns, "scrollFrameTargetPlan", frame_plan_op, context_id);
    crate::dom::register(scope, ns, "driverScrollPlan", driver_plan_op, context_id);
    crate::dom::register(scope, ns, "caretRevealPlan", caret_reveal_plan_op, context_id);
}

// The moves of a plan as the bindings apply them: `[scroller nid, x, y, …]`.
fn plan_value<'s>(scope: &mut v8::PinScope<'s, '_>, plan: Vec<(NodeId, [f64; 2])>) -> v8::Local<'s, v8::Float64Array> {
    let out: Vec<f64> = plan.into_iter().flat_map(|(p, [x, y])| [p.to_f64(), x, y]).collect();
    crate::dom::f64_array(scope, &out)
}

// __dom.scrollFrameTargetPlan(containerNid, x, y, w, h, block, inline) -> Float64Array `[x, y, w, h, scroller nid, x, y,
// …]`: the moves of this document's scrolling boxes that bring a box of the document the container's navigable holds —
// `x, y, w, h` in that document's viewport — into view (`frame_plan`), led by where it then is in this one's viewport
// (NaN where it has no box here), for the parent's part in turn.
fn frame_plan_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope, &args);
    let Some(container) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let rect = [1, 2, 3, 4].map(|i| args.get(i).number_value(scope).unwrap_or(0.0));
    let [block, inline] = [5, 6].map(|i| Align::of(args.get(i).int32_value(scope).unwrap_or(0)));
    let arena = crate::dom::realm(scope, cid);
    let (plan, landed) = frame_plan(arena, container, rect, block, inline);
    let mut out: Vec<f64> = landed.unwrap_or([f64::NAN; 4]).to_vec();
    out.extend(plan.into_iter().flat_map(|(p, [x, y])| [p.to_f64(), x, y]));
    rv.set(crate::dom::f64_array(scope, &out).into());
}

// __dom.scrollIntoViewPlan(nid, ifNeeded, block, inline) -> Float64Array `[scroller nid, x, y, …]`, innermost first: the
// moves that bring `nid` into view — §12.4's `scrollIntoView` with `block` / `inline` as alignment codes (0 start, 1
// center, 2 end, 3 nearest), or with `ifNeeded` a driver's scroll-if-needed, centring (`inline` 1) or the least move
// (3).
fn plan_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope, &args);
    let if_needed = args.get(1).is_true();
    let [block, inline] = [2, 3].map(|i| Align::of(args.get(i).int32_value(scope).unwrap_or(0)));
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let arena = crate::dom::realm(scope, cid);
    let plan = if if_needed { if_needed_plan(arena, id, inline == Align::Nearest) } else { cssom_plan(arena, id, block, inline) };
    rv.set(plan_value(scope, plan).into());
}

// The move that shows a caret at `rect` (in the viewport) in `root` — a textarea, an editing host that scrolls — as an
// editor follows its caret: the least move along the block axis that holds the caret's box in its scrollport (`nearest`,
// Chrome: a 16px font's caret on 20px lines, 21 and then 41; a caret taller than the scrollport moved as `nearest`
// moves a box larger than it); none where `root` is no scroll container or its scrollport has no height. The
// rect mapped into `root`'s own frame, as `box_in` maps a target's: a transformed editor scrolls by its content.
fn caret_reveal_plan(arena: &mut RealmArena, root: NodeId, rect: [f64; 4]) -> Vec<(NodeId, [f64; 2])> {
    if !arena.get(root).and_then(|n| laid(arena, n)).is_some_and(|b| b.clip & CLIP_SCROLLS != 0) {
        return Vec::new();
    }
    let Some([_, top, _, height]) = scrollport(arena, root, false).filter(|p| p[3] > 0.0) else { return Vec::new() };
    let Some(rect) = rect_in(arena, rect, root) else { return Vec::new() };
    let dy = align_delta(rect[1] - top, rect[3], height, Align::Nearest);
    let mut plan = Plan::default();
    if dy != 0.0 {
        plan.step(arena, root, [0.0, dy]);
    }
    plan.done(arena)
}
// __dom.caretRevealPlan(rootNid, nid, offset) -> Float64Array `[scroller nid, x, y]`, or empty: the move that shows the
// caret at (`nid`, `offset`) — its rect as the last recording pass placed it, the box of what is there where the text
// has none (text_geometry.rs `caret_rect_of`) — in `rootNid` (`caret_reveal_plan`).
fn caret_reveal_plan_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope, &args);
    let (Some(root), Some(node)) = (crate::dom::nid_arg(scope, &args, 0), crate::dom::nid_arg(scope, &args, 1)) else { return };
    let offset = args.get(2).uint32_value(scope).unwrap_or(0);
    let Some(rect) = crate::text_geometry::caret_rect_of(scope, cid, node, offset, false, true) else { return };
    let plan = caret_reveal_plan(crate::dom::realm(scope, cid), root, rect);
    rv.set(plan_value(scope, plan).into());
}

// __dom.driverScrollPlan(nid, docNid, how, x, y) -> Float64Array `[scroller nid, x, y]`, or empty: the move a driver's
// scroll of `nid` makes (`driver_plan`), in its document's mode (`document_mode`).
fn driver_plan_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let doc = crate::dom::nid_arg(scope, &args, 1);
    let how = args.get(2).int32_value(scope).unwrap_or(-1);
    let given = [3, 4].map(|i| args.get(i).number_value(scope).filter(|v| !v.is_nan()).unwrap_or(0.0));
    let plan = crate::rendered::with_engine(scope, &args, |engine, arena, now| {
        let quirks = arena.document_mode(doc).0;
        driver_plan(engine, arena, id, quirks, how, given, now)
    });
    rv.set(plan_value(scope, plan.unwrap_or_default()).into());
}

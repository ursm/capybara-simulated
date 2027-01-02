// Bringing a box into view — and a driver's scroll of one — which scroll boxes move, and to where: planned over the
// boxes the last layout left, and then made in order as the boxes' own scrolls are (scroll_boxes.rs `scroll_move`), which
// queue the events. Each step of a plan is applied while the plan is made, since an inner scroller's move is what carries
// the target for the outer ones, and the offsets are put back before the moves are made.

use style::values::computed::{Length, NonNegativeLengthPercentageOrAuto};
use style::values::generics::length::GenericLengthPercentageOrAuto;

use crate::content_visibility::open_around;
use crate::dom::{dom, nid_arg, realm, realm_id, NodeId, RealmArena};
use crate::geometry::{
    box_style, edges, inverse_homography, is_fixed, is_table_box, laid, laid_out_box, rendered_box, scroll_range, scrolled_by, scrollport_edges, scrolls_content, transform_chain, transformed_rect,
};
use crate::rendered::Skipped;
use crate::walk::Side;
use crate::layout::CLIP_SCROLLS;
use crate::keys::{SCROLL_ACROSS, SCROLL_FORWARD, SCROLL_LINE, SCROLL_PAGE};
use crate::scroll_boxes::{relative_move, scroll_holder, scroll_move, user_scrolls};
use crate::scroll_snap::{snapped, Aim};
use crate::walk_ops::{lay_out_around, lay_out_for, lay_out_scroller, lay_out_shown, settle_waiting};

// Where a box is aligned in a scrollport along one axis (`ScrollIntoViewOptions`' `block` / `inline`).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Align {
    Start,
    Center,
    // …`Center`, but where the box is shown already — wholly, down the page, or in part, across it: a focused element's
    // (focus_update.rs).
    CenterUnlessShown,
    End,
    Nearest,
}
impl Align {
    // …by a `ScrollLogicalPosition`'s name, or one the driver's `scroll_to` aligns by.
    fn named(name: &str) -> Align {
        match name {
            "center" => Align::Center,
            "end" => Align::End,
            "nearest" => Align::Nearest,
            _ => Align::Start,
        }
    }
}

// The plan for CSSOM View §12.4's `scrollIntoView`: for EVERY ancestor scrolling box, innermost outwards — the
// viewport the last of them — the move that aligns `id`'s border box, grown by its `scroll-margin`, as `aligns` asks on
// the axes `[x, y]` (`physical`), clamped to the box's range. Empty for an element with no box (§12.4 stops there: running the alignment
// against a zero rect scrolled the page toward its top) or a fixed one, which no scroller moves; and none past a fixed
// ancestor, which carries `id` with it — scrolling what lies outside it would move the page under it, and the target
// not at all — but the viewport in the axes either follows an anchor in that the page carries (Chrome and Firefox).
fn cssom_plan(arena: &mut RealmArena, id: NodeId, aligns: [Align; 2]) -> Vec<(NodeId, [f64; 2])> {
    let root = arena.layout_root;
    if rendered_box(arena, id).is_none() {
        return Vec::new();
    }
    // (…the box scrolled to is the border box grown by the gap a page asks to be left around it — how a site with a
    // fixed header keeps an anchor from landing under it)
    let margin = scroll_margin(arena, id);
    align_through(arena, Some((id, root == Some(id))), |arena| rendered_box(arena, id), margin, aligns).0
}
// The gaps a page asks to be left around `id` as it is scrolled to, `[top, right, bottom, left]` (CSS Scroll Snap 1 §5.1).
pub(crate) fn scroll_margin(arena: &RealmArena, id: NodeId) -> [f64; 4] {
    box_style(arena, id).map_or([0.0; 4], |s| {
        let m = s.get_margin();
        [m.clone_scroll_margin_top(), m.clone_scroll_margin_right(), m.clone_scroll_margin_bottom(), m.clone_scroll_margin_left()].map(|l| f64::from(l.px()))
    })
}
// …and those it asks to be left within the scrollport of `p`, `size` big, as what is under a sticky header is no place to
// scroll to (§5.2, the OPTIMAL VIEWING REGION).
pub(crate) fn scroll_padding(arena: &RealmArena, p: NodeId, [w, h]: [f64; 2]) -> [f64; 4] {
    box_style(arena, p).map_or([0.0; 4], |s| {
        let pad = |v: &NonNegativeLengthPercentageOrAuto, basis: f64| match v {
            GenericLengthPercentageOrAuto::LengthPercentage(lp) => f64::from(lp.0.resolve(Length::new(basis as f32)).px()),
            GenericLengthPercentageOrAuto::Auto => 0.0,
        };
        let p = s.get_padding();
        [pad(&p.scroll_padding_top, h), pad(&p.scroll_padding_right, w), pad(&p.scroll_padding_bottom, h), pad(&p.scroll_padding_left, w)]
    })
}
// `[x, y, w, h]` less `[top, right, bottom, left]` of it.
pub(crate) fn inset([x, y, w, h]: [f64; 4], [top, right, bottom, left]: [f64; 4]) -> [f64; 4] {
    [x + left, y + top, (w - left - right).max(0.0), (h - top - bottom).max(0.0)]
}
// …and for a box in the document of the navigable `container` holds — `rect`, in that document's viewport — the
// container's document's part of it: its scrolling boxes from the container's out (CSSOM View "scroll a target into
// view": "for each ancestor element or viewport that establishes a scrolling box", the documents of ancestor navigables
// among them), the box carried by each, and where it is in this document's viewport once they moved.
fn frame_plan(arena: &mut RealmArena, container: NodeId, rect: [f64; 4], aligns: [Align; 2]) -> (Vec<(NodeId, [f64; 2])>, Option<[f64; 4]>) {
    let in_viewport = |arena: &RealmArena| {
        let [x, y, ..] = rendered_box(arena, container)?;
        let e = edges(arena, container).unwrap_or([0.0; 12]);
        let [left, top, width, height] = rect.map(|v| v * crate::geometry::zoom_of(arena, container));
        Some([x + e[7] + e[3] + left, y + e[4] + e[0] + top, width, height])
    };
    align_through(arena, Some((container, true)), in_viewport, [0.0; 4], aligns)
}
// The moves of every scrolling box from `start` out — the viewport the last — that align the target box (`target`: where
// it is in the viewport as the boxes stand), grown by `margin`, as `aligns` asks; past a fixed box, which
// carries it, the viewport's alone, in the axes that box follows an anchor in; and where the target is once they moved.
// Up the boxes whose scrolling carries it (`scrolled_by`): an
// out-of-flow box's containing block chain, so no scroller between an absolute box and its containing block — nor any
// ancestor of an element in the top layer — is moved for it, as no such scroll would move it.
fn align_through(
    arena: &mut RealmArena,
    start: Option<(NodeId, bool)>,
    target: impl Fn(&RealmArena) -> Option<[f64; 4]>,
    margin: [f64; 4],
    aligns: [Align; 2],
) -> (Vec<(NodeId, [f64; 2])>, Option<[f64; 4]>) {
    let root = arena.layout_root;
    let mut plan = Plan::default();
    let mut at = start;
    let mut held = [false; 2];
    while let Some((p, scrolls_it)) = at {
        let is_root = Some(p) == root;
        let pb = arena.get(p).and_then(|n| laid(arena, n)).copied();
        if is_root || scrolls_it && arena.get(p).zip(pb).is_some_and(|(n, b)| scrolls_content(n, &b)) {
            if let (Some(port), Some(rect)) = (viewing_region(arena, p, is_root), target(arena).and_then(|r| rect_in(arena, r, p))) {
                let [x, y, w, h] = grown(rect, margin);
                let [ax, ay] = aligns;
                let dy = if held[1] { 0.0 } else { align_delta(y - port[1], h, port[3], ay) };
                let part_shown = x < port[0] + port[2] && x + w > port[0];
                let dx = if held[0] || ax == Align::CenterUnlessShown && part_shown { 0.0 } else { align_delta(x - port[0], w, port[2], ax) };
                if dx != 0.0 || dy != 0.0 {
                    plan.step(arena, p, [dx, dy]);
                }
            }
            if is_root {
                break;
            }
        }
        if pb.is_some_and(|b| is_fixed(&b)) {
            held = crate::anchors::carried_by_page(arena, p).map(|carried| !carried);
            if held == [true; 2] {
                break;
            }
        }
        at = scrolled_by(arena, p);
    }
    let landed = target(arena);
    (plan.done(arena), landed)
}

// The plan a driver's interaction runs first (Blink's `scrollIntoViewIfNeeded`, CDP `DOM.scrollIntoViewIfNeeded`, which
// Cuprite and Playwright click through, and ChromeDriver's element click): every scroll box from the innermost out that
// `id` does not fully show in — the viewport the last, each less its `scroll-padding` — moved by `delta_if_needed`, and
// none it does. A gratuitous scroll moves the page out from under the rest of a test, and fires `scroll` at every ancestor
// an editor or a virtual scroller reacts to; but one that shows only PART of it is moved, `overflow: hidden` included
// (Chrome 158 through ChromeDriver and CDP alike: a 100px-wide block 80px into a 100px `overflow: hidden` box scrolls
// it to 80 and clicks the block's centre).
fn if_needed_plan(arena: &mut RealmArena, id: NodeId, nearest: bool) -> Vec<(NodeId, [f64; 2])> {
    let root = arena.layout_root;
    if rendered_box(arena, id).is_none() {
        return Vec::new();
    }
    let margin = scroll_margin(arena, id);
    let mut plan = Plan::default();
    let mut at = Some((id, false));
    while let Some((p, scrolls_it)) = at {
        at = scrolled_by(arena, p);
        let is_root = Some(p) == root;
        let scrolls = arena.get(p).and_then(|n| laid(arena, n)).is_some_and(|b| b.clip & CLIP_SCROLLS != 0);
        if !is_root && !(scrolls_it && scrolls) {
            continue;
        }
        let visible = if is_root { scrollport(arena, p, true) } else { laid_out_box(arena, p) };
        let (Some(visible), Some(rect)) = (visible, box_in(arena, id, p)) else { continue };
        let [vx, vy, vw, vh] = inset(visible, scroll_padding(arena, p, [visible[2], visible[3]]));
        let [x, y, w, h] = grown(rect, margin);
        // (…already fully showing in THIS box: left alone, the one case Blink's `IfNeeded` does nothing for)
        if fits_within(x - vx, w, vw) && fits_within(y - vy, h, vh) {
            continue;
        }
        // (…out of view where the box itself is, whatever its margin reaches: Chrome)
        let [bx, by, bw, bh] = rect;
        let partly_shown = [bx < vx + vw && bx + bw > vx, by < vy + vh && by + bh > vy];
        let dx = delta_if_needed(x - vx, w, vw, nearest || partly_shown[0]);
        let dy = delta_if_needed(y - vy, h, vh, nearest || partly_shown[1]);
        if dx != 0.0 || dy != 0.0 {
            plan.step(arena, p, [dx, dy]);
        }
    }
    plan.done(arena)
}

// The scrollport `p` aligns against, `[x, y, w, h]` in viewport coordinates: the viewport for the root, else its PADDING
// box — borders neither scroll nor count toward the span (Chrome aligns `end` against `top + clientHeight`) — where the
// page's scrolling put it, untransformed, as the clip is and as its client box is.
pub(crate) fn scrollport(arena: &RealmArena, p: NodeId, is_root: bool) -> Option<[f64; 4]> {
    if is_root {
        let [w, h] = arena.viewport;
        return Some([0.0, 0.0, w, h]);
    }
    let [x, y, w, h] = laid_out_box(arena, p)?;
    let e = scrollport_edges(arena, p, edges(arena, p));
    // (…the CLIENT box: a table's is its border box, its borders sitting in its grid)
    let table = box_style(arena, p).is_some_and(|s| is_table_box(arena, p, &s));
    let [cw, ch] = if table { [w, h] } else { [(w - e[5] - e[7]).max(0.0), (h - e[4] - e[6]).max(0.0)] };
    Some([x + e[7], y + e[4], cw, ch])
}

// …less its `scroll-padding`, which is where a box scrolled to is to be seen.
pub(crate) fn viewing_region(arena: &RealmArena, p: NodeId, is_root: bool) -> Option<[f64; 4]> {
    let port = scrollport(arena, p, is_root)?;
    Some(inset(port, scroll_padding(arena, p, [port[2], port[3]])))
}
pub(crate) fn grown(rect: [f64; 4], margin: [f64; 4]) -> [f64; 4] {
    let [top, right, bottom, left] = margin;
    let [x, y, w, h] = rect;
    [x - left, y - top, w + left + right, h + top + bottom]
}

// A plan as it is made: where each box it moved goes, and where each was — held only until it is put back.
#[derive(Default)]
struct Plan {
    moves: Vec<(NodeId, [f64; 2])>,
    was: Vec<(NodeId, [f64; 2])>,
}
impl Plan {
    // Move `p` by `delta`, clamped to its range, and to where it snaps from there — applied now, so the boxes outside
    // it see it.
    fn step(&mut self, arena: &mut RealmArena, p: NodeId, delta: [f64; 2]) {
        let Some(was) = arena.get(p).map(|n| n.scroll) else { return };
        let to = match scroll_range(arena, p) {
            Some(range) => [0, 1].map(|a| (was[a] + delta[a]).clamp(range[a][0], range[a][1])),
            None => [was[0] + delta[0], was[1] + delta[1]],
        };
        let to = snapped(arena, p, to.map(Some), Aim::Place);
        let to = [0, 1].map(|a| to[a].unwrap_or(was[a]));
        // (…a box its range holds where it is — one that clips without scrolling, `overflow: hidden` on content that
        // fits — is no move: nothing of the page's is touched, not even the generation a scroll moves)
        if to == was {
            return;
        }
        self.was.push((p, was));
        self.moves.push((p, to));
        set_scroll(arena, p, to);
    }
    // …and answered with every offset it moved put back as it was: the moves are then made (`make`), which compares
    // against what a box has now and queues the events.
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
pub(crate) fn box_in(arena: &RealmArena, id: NodeId, p: NodeId) -> Option<[f64; 4]> {
    rect_in(arena, rendered_box(arena, id)?, p)
}
// …a rect of the viewport's so.
pub(crate) fn rect_in(arena: &RealmArena, r: [f64; 4], p: NodeId) -> Option<[f64; 4]> {
    match transform_chain(arena, p) {
        Some(m) => Some(transformed_rect(&inverse_homography(&m)?, r)),
        None => Some(r),
    }
}

// `block` and `inline` as the alignments on the physical axes, `[x, y]`, of every box scrolled to show `id` — read in
// `id`'s own writing mode, as Chrome and Firefox read them (csswg-drafts#11796 resolved it so), where CSSOM View §6.1's
// text has them in the scrolling box's: a vertical mode's block axis is the horizontal one, and an axis whose start is its right or
// bottom edge — an rtl inline axis, a `vertical-rl` block axis — has its start and end the other way about.
fn physical(arena: &RealmArena, id: NodeId, block: Align, inline: Align) -> [Align; 2] {
    let Some(style) = box_style(arena, id) else { return [inline, block] };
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
        Align::CenterUnlessShown if fits_within(pos, size, visible) => 0.0,
        Align::Center | Align::CenterUnlessShown => pos - (visible - size) / 2.0,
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
// offset, half up (1549 for the 1548.5 the centre works out to, from above and from below alike). `least` takes the
// least move in every case, as one partly shown does, and Selenium's element-click.
fn delta_if_needed(pos: f64, size: f64, visible: f64, least: bool) -> f64 {
    if fits_within(pos, size, visible) {
        return 0.0;
    }
    if least {
        let end = (pos + size) - visible;
        return if pos.abs() <= end.abs() { pos } else { end };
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
enum DriverScroll {
    To([f64; 2]),
    By([f64; 2]),
    Top,
    Bottom,
    Center,
}

// The move a driver's scroll of `id` makes: of the box that keeps its offset (scroll_boxes.rs `scroll_holder`) — the
// VIEWPORT's, kept on the root, for the document's scrolling element; none for the root in quirks mode, where a real
// driver's `scrollTo` on `<html>` moves nothing (which is why Capybara's `scroll_to` takes `quirks: true` to aim at the
// body); `id`'s own for any other element, as a real driver's `body.scrollTo()` in standards mode moves the body alone —
// the bottom the far end of its range, where `scroll_to(:bottom)` goes.
fn driver_scroll(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, how: DriverScroll) {
    if lay_out_scroller(scope, cid, id).is_err() {
        return;
    }
    let doc = crate::dom::node_document(scope, id);
    let planned = crate::rendered::with_engine_in(scope, cid, |engine, arena, now| {
        let p = scroll_holder(engine, arena, id, arena.document_mode(doc).0, now)?;
        let at = arena.get(p)?.scroll;
        let end = scroll_range(arena, p).map_or(0.0, |r| r[1][1]);
        let (to, aim) = match how {
            DriverScroll::To(to) => (to, Aim::Place),
            DriverScroll::By(by) => ([at[0] + by[0], at[1] + by[1]], Aim::Way),
            DriverScroll::Top => ([at[0], 0.0], Aim::Place),
            DriverScroll::Bottom => ([at[0], end], Aim::Place),
            DriverScroll::Center => ([at[0], end / 2.0], Aim::Place),
        };
        Some((p, snapped(arena, p, to.map(Some), aim), aim))
    });
    if let Some((p, to, aim)) = planned.flatten() {
        match aim {
            Aim::Place => scroll_move(scope, cid, p, to),
            Aim::Way => relative_move(scope, cid, p, to),
        };
        crate::observations::show_post_layout(scope, cid);
    }
}

// What `plan` answers over realm `cid`'s boxes, the engine lent to it for what a `<use>` shows, which nothing else styles
// (svg_geometry.rs `with_instance_styles`).
fn planned<R>(scope: &mut v8::PinScope<'_, '_>, cid: i32, plan: impl FnOnce(&mut RealmArena) -> R) -> R {
    let d = dom(scope);
    let arena = d.arena.enter(cid);
    match d.styles.get(&cid) {
        Some(engine) => crate::svg_geometry::with_instance_styles(engine, || plan(arena)),
        None => plan(arena),
    }
}
// …the box of `id` in the viewport so.
fn box_of(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) -> Option<[f64; 4]> {
    planned(scope, cid, |arena| rendered_box(arena, id))
}

// The moves of a plan made, innermost first, each queuing its box's scroll events: whether any box moved.
fn make(scope: &mut v8::PinScope<'_, '_>, cid: i32, moves: Vec<(NodeId, [f64; 2])>) -> bool {
    moves.into_iter().fold(false, |moved, (p, to)| scroll_move(scope, cid, p, to.map(Some)) || moved)
}

// CSSOM View §12.4: `id`, of realm `cid`'s document, scrolled into view. The alignment runs for EVERY ancestor scrolling
// box, innermost outwards — the document's scroller is only the outermost of them. The chain is what makes a row inside a
// modal's `overflow: auto` body reachable at all: aligning only the document moved the PAGE under the modal and left the
// row exactly as clipped as before (Discourse's edit-categories modal pages in more rows only once its last row is fully
// visible to an IntersectionObserver). Capybara's `scroll_to(element, align:)` is the same — the real drivers it stands in
// for run literally `element.scrollIntoView(...)`.
// …And on out through the documents of the navigables this one's is in, to the first not of its origin ("If the Document
// associated with the element is not same origin with the Document associated with the scrolling box, terminate these
// steps"): each with the box where it then is in the last one's viewport (`frame_plan`).
// …And nothing scrolled for an element in contents its page hides — a `hidden=until-found`'s, a closed `<details>`' — which
// are measured but not shown (Chrome, Firefox), where those an `auto` box skips are shown first (content_visibility.rs
// `open_around`): a fragment navigation reveals its target first (document_scroll.rs). What
// waited in them to be moved is, as by a read there (`lay_out_for`; Chrome 159, and Firefox 162 in contents far away alone,
// which snaps a closed `<details>`' as it opens).
pub(crate) fn scroll_into_view(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, block: Align, inline: Align) {
    if lay_out_for(scope, cid, id).is_err() {
        return;
    }
    open_around(scope, cid, id);
    let arena = realm(scope, cid);
    if Skipped::default().node(arena, id) {
        return;
    }
    let aligns = physical(arena, id, block, inline);
    let plan = planned(scope, cid, |arena| cssom_plan(arena, id, aligns));
    make(scope, cid, plan);
    let landed = box_of(scope, cid, id);
    scroll_frames(scope, cid, landed, aligns, By::Page);
}
// The element `id` a `focus()` focused shown: centred along an axis it isn't shown on — a `<textarea>` with no text selected
// scrolled to its caret first, and that centred in the boxes around it where it still isn't shown, the textarea longer
// than they are (Chrome 159 centres the caret itself, whatever of the textarea is shown; Firefox 162 the textarea, and
// shows the caret by the least move after; HTML's focus() scrolls the element alone).
pub(crate) fn scroll_focused(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) {
    let aligns = [Align::CenterUnlessShown; 2];
    let caret = textarea_caret(scope, cid, id);
    if let Some(caret) = &caret {
        scroll_alone(scope, cid, id, caret, aligns);
    }
    scroll_into_view(scope, cid, id, aligns[0], aligns[1]);
    if let Some(caret) = &caret {
        let arena = realm(scope, cid);
        let around = scrolled_by(arena, id);
        let (plan, landed) = align_through(arena, around, caret, [0.0; 4], aligns);
        make(scope, cid, plan);
        scroll_frames(scope, cid, landed, aligns, By::Page);
    }
}
// The box `p` scrolled, and none around it, to align what is at `target` in it.
fn scroll_alone(scope: &mut v8::PinScope<'_, '_>, cid: i32, p: NodeId, target: impl Fn(&RealmArena) -> Option<[f64; 4]>, aligns: [Align; 2]) {
    let (mut plan, _) = align_through(realm(scope, cid), Some((p, true)), target, [0.0; 4], aligns);
    plan.retain(|&(of, _)| of == p);
    make(scope, cid, plan);
}
// Where the caret of the `<textarea>` `id` is, no text of it selected (`caret_in`). None where it isn't shown.
fn textarea_caret(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) -> Option<impl Fn(&RealmArena) -> Option<[f64; 4]> + use<>> {
    let arena = realm(scope, cid);
    arena.get(id).filter(|n| n.is_html_named("textarea"))?;
    let (selection, _) = arena.text_selection(id);
    let offset = (selection.start == selection.end).then_some(selection.end)?;
    if lay_out_for(scope, cid, id).is_err() || Skipped::default().node(realm(scope, cid), id) {
        return None;
    }
    caret_in(scope, cid, id, id, offset)
}
// The rectangle of the caret at (`node`, `offset`) in the viewport as `id`, which holds it, and what is around that now
// scroll: carried by `id` and by its own scrolling from where it was as it was measured — the box of what is there where the
// text has none (text_geometry.rs `caret_rect_of`).
fn caret_in(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, node: NodeId, offset: u32) -> Option<impl Fn(&RealmArena) -> Option<[f64; 4]> + use<>> {
    let [cx, cy, w, h] = crate::text_geometry::caret_rect_of(scope, cid, node, offset, false, true)?;
    let arena = realm(scope, cid);
    let [x, y, ..] = rendered_box(arena, id)?;
    let scrolled = arena.get(id)?.scroll;
    Some(move |arena: &RealmArena| {
        let [bx, by, ..] = rendered_box(arena, id)?;
        let now = arena.get(id)?.scroll;
        Some([cx + (bx - x) - (now[0] - scrolled[0]), cy + (by - y) - (now[1] - scrolled[1]), w, h])
    })
}
// Whose scrolling goes on through the frames: a page's own, to the first of another origin, or its user's, to the top one.
#[derive(Clone, Copy, PartialEq)]
enum By {
    Page,
    User,
}
// A box realm `cid`'s document scrolled into view, now `target` in its viewport, shown by the documents of its ancestor
// navigables: whether any of their boxes moved.
fn scroll_frames(scope: &mut v8::PinScope<'_, '_>, cid: i32, mut target: Option<[f64; 4]>, aligns: [Align; 2], by: By) -> bool {
    let mut inner = cid;
    let mut any = false;
    while let Some(rect) = target {
        let arena = &dom(scope).arena;
        let Some(container) = arena.live_container(inner) else { break };
        let Some(outer) = arena.get(container).map(|n| n.realm).filter(|&outer| outer != inner) else { break };
        if by == By::Page && !crate::realm_location::same_origin(scope, cid, outer) || lay_out_around(scope, outer, container).is_err() {
            break;
        }
        open_around(scope, outer, container);
        // (…none for a frame in contents its page hides, nor what waited in them moved: Chrome 159, Firefox 162)
        if Skipped::default().node(realm(scope, outer), container) {
            break;
        }
        settle_waiting(scope, outer, Some(container));
        let plan;
        (plan, target) = planned(scope, outer, |arena| frame_plan(arena, container, rect, aligns));
        if make(scope, outer, plan) {
            any = true;
            // (…and what goes with it, as the user is then to find it)
            if by == By::User {
                crate::observations::show_post_layout(scope, outer);
            }
        }
        inner = outer;
    }
    any
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "scrollIntoView", scroll_into_view_op);
    crate::dom::register(scope, ns, "scrollIntoViewIfNeeded", scroll_if_needed_op);
    crate::dom::register(scope, ns, "driverScrollBy", driver_scroll_by_op);
    crate::dom::register(scope, ns, "driverScrollTo", driver_scroll_to_op);
    crate::dom::register(scope, ns, "revealCaret", reveal_caret_op);
    crate::dom::register(scope, ns, "revealFocus", reveal_focus_op);
    crate::dom::register(scope, ns, "showCarets", show_carets_op);
    crate::dom::register(scope, ns, "keyScroll", key_scroll_op);
    crate::dom::register(scope, ns, "wheelScroll", wheel_scroll_op);
    crate::dom::register(scope, ns, "revealOption", reveal_option_op);
}

// __dom.scrollIntoView(nid, block, inline) — `scroll_into_view`, aligned by the `ScrollLogicalPosition`s named.
fn scroll_into_view_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let [block, inline] = [1, 2].map(|i| Align::named(&args.get(i).to_rust_string_lossy(scope)));
    let cid = realm_id(scope);
    scroll_into_view(scope, cid, id, block, inline);
}

// __dom.scrollIntoViewIfNeeded(nid, nearest) -> whether it scrolled: `nid` brought into view if it isn't (`if_needed_plan`)
// — what every driver does before interacting with an element, centring one entirely out of view (Avo's `tabs_spec` needs
// the 921 that centring gives: the least move left a lazy `<turbo-frame>` 24px below the fold), or (`nearest`) by the
// least move — and so in each document its frame is in, a click in a frame scrolled out of view bringing the frame to the
// user (ChromeDriver; geckodriver does it for an element its frame doesn't show). Only when needed: a gratuitous scroll would move the page out from under the rest of the test, and fire
// `scroll` at every ancestor an editor reacts to (it hung Avo's ACE-backed code field).
fn scroll_if_needed_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let cid = realm_id(scope);
    rv.set_bool(scroll_if_needed(scope, cid, id, args.get(1).is_true()));
}
pub(crate) fn scroll_if_needed(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, nearest: bool) -> bool {
    if lay_out_for(scope, cid, id).is_err() {
        return false;
    }
    open_around(scope, cid, id);
    let plan = planned(scope, cid, |arena| if_needed_plan(arena, id, nearest));
    let moved = make(scope, cid, plan);
    // (…and what goes with it, as the user is then to find it)
    if moved {
        crate::observations::show_post_layout(scope, cid);
    }
    // (…the top document's in no frame)
    if dom(scope).arena.live_container(cid).is_none() {
        return moved;
    }
    let shown = box_of(scope, cid, id);
    let align = if nearest { Align::Nearest } else { Align::CenterUnlessShown };
    scroll_frames(scope, cid, shown, [align; 2], By::User) || moved
}

// The move that shows the option at `rect` (in the viewport) in its list box `root`: the least along the block axis that holds
// it in the scrollport; none where `root` is no scroll container or its scrollport has no height. The rect mapped into
// `root`'s own frame, as `box_in` maps a target's.
fn reveal_plan(arena: &mut RealmArena, root: NodeId, rect: [f64; 4]) -> Vec<(NodeId, [f64; 2])> {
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
// __dom.revealCaret(rootNid, nid, offset, paged): the caret at (`nid`, `offset`) shown in `rootNid`, a textarea or an editing
// host, and in what is around it, as an editor follows its caret: by the least move of each (Chrome: a 16px font's caret on
// 20px lines, 21 and then 41) — a host paged through (`paged`) with it at the top of the box that scrolled (Chrome; Firefox
// moves the box as far as the caret went).
fn reveal_caret_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let (Some(root), Some(node)) = (nid_arg(scope, &args, 0), nid_arg(scope, &args, 1)) else { return };
    let offset = args.get(2).uint32_value(scope).unwrap_or(0);
    // (…once the page is next laid out, where no layout found that place: a character's step, the text's edge)
    let arena = realm(scope, cid);
    if !crate::walk_ops::laid_out(arena) {
        return arena.reveal_later(CaretReveal::Place { root, node, offset, edited: false });
    }
    // (…after those that wait: an edit's that changed nothing, which would bring it back)
    reveal_carets(scope, cid);
    reveal_caret(scope, cid, (root, node, offset), args.get(3).is_true());
}
fn reveal_caret(scope: &mut v8::PinScope<'_, '_>, cid: i32, (root, node, offset): (NodeId, NodeId, u32), paged: bool) {
    // (…nothing to measure where all of the element it is in shows: the everyday key's)
    let arena = realm(scope, cid);
    let element = if arena.is_element(node) { Some(node) } else { arena.parent_of(node) };
    let still = element.filter(|&e| !scrolls(arena, e));
    if !paged && (element.is_none() || still.is_some_and(|e| in_view(scope, cid, e))) {
        return;
    }
    let Some(caret) = caret_in(scope, cid, root, node, offset) else { return };
    if paged {
        let (pager, _) = page_box(realm(scope, cid), root);
        scroll_alone(scope, cid, pager, &caret, [Align::Nearest, Align::Start]);
    }
    let aligns = [Align::Nearest; 2];
    let (plan, landed) = align_through(realm(scope, cid), Some((root, true)), &caret, [0.0; 4], aligns);
    make(scope, cid, plan);
    scroll_frames(scope, cid, landed, aligns, By::Page);
}
// Whether all of the box of `id` is in view, in its document and, as that is a frame's, in those around it, as last laid out…
fn in_view(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) -> bool {
    let arena = realm(scope, cid);
    let Some(rect) = rendered_box(arena, id).filter(|_| Some(id) != arena.layout_root) else { return false };
    let Some(around) = scrolled_by(arena, id) else { return true };
    rect_in_view(scope, cid, around, rect)
}
// …all of `rect`, which `around` holds, and scrolls where it says so.
fn rect_in_view(scope: &mut v8::PinScope<'_, '_>, cid: i32, around: (NodeId, bool), rect: [f64; 4]) -> bool {
    if !shows(realm(scope, cid), around, rect) {
        return false;
    }
    let arena = &dom(scope).arena;
    let Some(container) = arena.live_container(cid) else { return true };
    arena.get(container).map(|n| n.realm).filter(|&outer| outer != cid).is_none_or(|outer| in_view(scope, outer, container))
}
fn shows(arena: &mut RealmArena, around: (NodeId, bool), [x, y, w, h]: [f64; 4]) -> bool {
    let shown = |arena: &mut RealmArena, corner: [f64; 2]| align_through(arena, Some(around), |_| Some([corner[0], corner[1], 0.0, 0.0]), [0.0; 4], [Align::Nearest; 2]).0.is_empty();
    shown(arena, [x, y]) && shown(arena, [x + w, y + h])
}
// …and whether it has somewhere to scroll itself.
fn scrolls(arena: &RealmArena, id: NodeId) -> bool {
    scroll_range(arena, id).is_some_and(|range| range.iter().any(|[from, to]| from != to))
}
// A caret to show once the page is laid out: a text control's, in that alone, or one at a place (`reveal_caret`).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum CaretReveal {
    Control(NodeId),
    // (…a control's a key has edited, through every box around it)
    Field(NodeId),
    // (…`edited` at, or moved to)
    Place { root: NodeId, node: NodeId, offset: u32, edited: bool },
}
impl CaretReveal {
    // The control or the editing host it is in.
    pub(crate) fn root(&self) -> NodeId {
        match *self {
            CaretReveal::Control(root) | CaretReveal::Field(root) | CaretReveal::Place { root, .. } => root,
        }
    }
    // Whether showing it may scroll `id`: a control alone, or any box round a place's.
    pub(crate) fn may_scroll(&self, id: NodeId) -> bool {
        !matches!(self, CaretReveal::Control(control) if *control != id)
    }
}
impl RealmArena {
    pub(crate) fn reveal_later(&mut self, reveal: CaretReveal) {
        if self.caret_reveals.last() != Some(&reveal) {
            self.caret_reveals.push(reveal);
        }
    }
}
// …and those asked for since the last layout.
pub(crate) fn reveal_carets(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    let arena = realm(scope, cid);
    if arena.caret_reveals.is_empty() {
        return;
    }
    // (…another realm's document's waiting for that one's layout)
    let asked = std::mem::take(&mut arena.caret_reveals);
    let (own, others): (Vec<_>, Vec<_>) = asked.into_iter().filter_map(|r| Some((r, arena.get(r.root())?.realm))).partition(|&(_, realm)| realm == cid);
    arena.caret_reveals = others.into_iter().map(|(r, _)| r).collect();
    for (reveal, _) in own {
        let id = match reveal {
            CaretReveal::Control(id) => id,
            CaretReveal::Field(id) => {
                let focus = focus_of(realm(scope, cid), id);
                reveal_caret(scope, cid, (id, id, focus), false);
                continue;
            }
            CaretReveal::Place { root, node, offset, .. } => {
                reveal_caret(scope, cid, (root, node, offset), false);
                continue;
            }
        };
        let arena = realm(scope, cid);
        // (…one that shows its whole value has nowhere to scroll)
        if !scrolls(arena, id) {
            continue;
        }
        let focus = focus_of(arena, id);
        if let Some(caret) = caret_in(scope, cid, id, id, focus) {
            scroll_alone(scope, cid, id, caret, [Align::Nearest; 2]);
        }
    }
}
// __dom.revealFocus(selectionState, moved): the caret of the focused element shown as the page is next laid out, what a user's key
// has edited, through every box around it (Chrome, Firefox): a text control's, or the document's selection's in an editing
// host. (None in what isn't typed in: a file input given its files stays where it is — nor, a caret only `moved`, in a
// control all in view as last laid out: a move in one reads no line.)
fn reveal_focus_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let focus = crate::keys::focus_of(arena, cid);
    let typed = focus.filter(|&f| arena.get(f).is_some_and(|n| n.is_html_named("textarea") || n.is_html_named("input") && n.input_has(crate::input_types::TYPED)));
    if let Some(control) = typed {
        let shown = arena.caret_shown == Some(control) || in_view(scope, cid, control);
        if !shown || !args.get(1).is_true() {
            show_later(scope, cid, CaretReveal::Field(control), shown);
        }
        return;
    }
    // (…a date or time control whole, its field the keys go to at one place in it: Chrome, Firefox)
    if let Some(control) = focus.filter(|&f| arena.get(f).is_some_and(|n| n.is_html_named("input") && crate::temporal_fields::is_temporal(n.input_type()))) {
        scroll_if_needed(scope, cid, control, false);
        return;
    }
    if focus.is_some_and(|f| arena.editing_host(f).is_none()) {
        return;
    }
    let (Some((node, offset)), _) = crate::selection::caret_points(scope, cid, args.get(0)) else { return };
    let arena = realm(scope, cid);
    let element = if arena.is_element(node) { Some(node) } else { arena.parent_of(node) };
    if let Some(root) = element.and_then(|e| arena.editing_host(e)) {
        let shown = arena.caret_shown == Some(root) || caret_was_in_view(scope, cid, root, (node, offset));
        show_later(scope, cid, CaretReveal::Place { root, node, offset, edited: true }, shown);
    }
}
// …at once where it was not in view as last laid out (not `shown`), once for all the keys of a gesture: a listener of a
// later one, or of this one's `keyup`, may take away the page it is in.
fn show_later(scope: &mut v8::PinScope<'_, '_>, cid: i32, reveal: CaretReveal, shown: bool) {
    let arena = realm(scope, cid);
    arena.caret_shown = Some(reveal.root());
    arena.reveal_later(reveal);
    if !shown {
        let _ = lay_out_shown(scope, cid);
    }
}
// Whether the caret now at (`node`, `offset`) in the editing host `root` was in view as last laid out, before the key that
// brought it there: all of the element it is in — or, of one that isn't, or is new, its line there: the place's, the one
// before the character typed, or the end of what comes before it.
fn caret_was_in_view(scope: &mut v8::PinScope<'_, '_>, cid: i32, root: NodeId, (node, offset): (NodeId, u32)) -> bool {
    let arena = realm(scope, cid);
    let element = if arena.is_element(node) { Some(node) } else { arena.parent_of(node) };
    if element.is_some_and(|e| in_view(scope, cid, e)) {
        return true;
    }
    let arena = realm(scope, cid);
    let end = |id: NodeId| arena.get(id).map(|_| (id, crate::range_contents::node_length(arena, id)));
    let before = |id: NodeId| {
        let siblings = &arena.get(arena.parent_of(id)?)?.children;
        siblings.iter().position(|&c| c == id)?.checked_sub(1).and_then(|i| end(siblings[i]))
    };
    let within = |&id: &NodeId| id != root;
    let ahead = if arena.is_element(node) { offset.checked_sub(1).and_then(|i| end(*arena.get(node)?.children.get(i as usize)?)) } else { None };
    let ahead = ahead.or_else(|| std::iter::successors(Some(node).filter(within), |&id| arena.parent_of(id).filter(within)).find_map(before));
    let typed = offset.checked_sub(1).filter(|_| !arena.is_element(node)).map(|offset| (node, offset));
    let places = [Some((node, offset)).filter(|_| !arena.is_element(node)), typed, ahead, Some((node, offset))];
    let Some((at, rect)) = places.into_iter().flatten().find_map(|(node, offset)| {
        Some((node, crate::text_geometry::caret_rect_of(scope, cid, node, offset, false, true)?))
    }) else { return false };
    rect_in_view(scope, cid, (at, true), rect)
}
// __dom.showCarets(): a gesture of keys over, the carets its keys edited at shown (`reveal_focus_op`), before a script or
// another gesture moves what is around them: their pages laid out, once for all of its keys. (…not for a caret only moved
// in an editing host all in view as last laid out, which the next layout shows)
fn show_carets_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let asked: Vec<(CaretReveal, i32)> = arena.caret_reveals.iter().filter_map(|&r| Some((r, arena.get(r.root())?.realm))).collect();
    let mut realms = Vec::new();
    for (reveal, realm) in asked {
        let waits = match reveal {
            CaretReveal::Control(_) => true,
            CaretReveal::Field(_) => false,
            CaretReveal::Place { root, edited, .. } => !edited && in_view(scope, realm, root),
        };
        if !waits {
            realms.push(realm);
        }
    }
    realms.sort_unstable();
    realms.dedup();
    for cid in realms {
        if lay_out_shown(scope, cid).is_err() {
            return;
        }
    }
}
// The end of the selection of the text control `id` a key moves.
fn focus_of(arena: &mut RealmArena, id: NodeId) -> u32 {
    let (selection, _) = arena.text_selection(id);
    if selection.direction == crate::text_selection::Direction::Backward { selection.start } else { selection.end }
}

// The boxes a user's keys scroll from `id` out: itself and those whose scrolling carries it, the viewport the last.
fn scrolled_from(arena: &RealmArena, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    std::iter::successors(Some((id, true)), |&(p, _)| scrolled_by(arena, p)).filter(|&(_, scrolls_it)| scrolls_it).map(|(p, _)| p)
}
// The one PageUp / PageDown in the editing host `root` pages through, and how far a page of it is: the nearest a user scrolls
// down, seven eighths of its scrollport (Chrome; Firefox a line less than all of it).
pub(crate) fn page_box(arena: &RealmArena, root: NodeId) -> (NodeId, [f64; 2]) {
    let scrolls = |&p: &NodeId| Some(p) == arena.layout_root || user_scrolls(arena, p)[1] && scroll_range(arena, p).is_some_and(|range| range[1][0] < range[1][1]);
    let pager = scrolled_from(arena, root).find(scrolls).unwrap_or(root);
    (pager, page_of(arena, pager))
}
fn page_of(arena: &RealmArena, p: NodeId) -> [f64; 2] {
    scrollport(arena, p, Some(p) == arena.layout_root).map_or([0.0; 2], |[.., w, h]| [w, h].map(|side| (side * PAGE).floor()))
}
// (…Chrome's `kMinFractionToStepWhenPaging`, and its `kPixelsPerLineStep`, the arrows' — Firefox's is a few lines of the
// box's own font)
const PAGE: f64 = 0.875;
const LINE: f64 = 40.0;
// __dom.keyScroll(nid, scroll): the scroll the key `scroll` (keys.rs `scroll_key`) makes with the focus on `nid`, as its
// default action: of the nearest box out from it a user scrolls that way, and which has a way to go.
fn key_scroll_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let how = args.get(1).uint32_value(scope).unwrap_or(0);
    let cid = realm_id(scope);
    if lay_out_scroller(scope, cid, id).is_err() {
        return;
    }
    let arena = realm(scope, cid);
    let axis = usize::from(how & SCROLL_ACROSS == 0);
    let sign = if how & SCROLL_FORWARD != 0 { 1.0 } else { -1.0 };
    let goes = |p: NodeId| {
        let (at, [from, to]) = (arena.get(p)?.scroll[axis], scroll_range(arena, p)?[axis]);
        let way = match how & 3 {
            SCROLL_LINE => LINE,
            SCROLL_PAGE => page_of(arena, p)[axis],
            _ => f64::INFINITY,
        };
        let end = (at + sign * way).clamp(from, to);
        (end != at && user_scrolls(arena, p)[axis]).then_some((p, end))
    };
    let Some((p, end)) = scrolled_from(arena, id).find_map(goes) else { return };
    let mut to = [None; 2];
    to[axis] = Some(end);
    let to = snapped(arena, p, to, Aim::Way);
    // (…to an end, a place, and no scroll by some way: css-conditional-5's `scrolled`)
    match how & 3 {
        SCROLL_LINE | SCROLL_PAGE => relative_move(scope, cid, p, to),
        _ => scroll_move(scope, cid, p, to),
    };
}
// __dom.wheelScroll(nid, dx, dy, x, y) -> whether anything scrolled: the scroll a wheel turned by (dx, dy) at the viewport point
// (x, y) over `nid` makes, as its `wheel` event's default action: of the nearest box out from it — from the box it generates
// there, a `::before` that scrolls — a user scrolls along an axis it is turned in, and which has a way to go there.
fn wheel_scroll_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let (by, [x, y]) = (point_arg(scope, &args, 1), point_arg(scope, &args, 3));
    let cid = realm_id(scope);
    if lay_out_scroller(scope, cid, id).is_err() {
        return;
    }
    let arena = realm(scope, cid);
    let goes = |p: NodeId| {
        let (at, range, scrolls) = (arena.get(p)?.scroll, scroll_range(arena, p)?, user_scrolls(arena, p));
        let to = std::array::from_fn(|axis| {
            let end = (at[axis] + by[axis]).clamp(range[axis][0], range[axis][1]);
            (scrolls[axis] && end != at[axis]).then_some(end)
        });
        (to != [None; 2]).then_some((p, to))
    };
    let generated = arena.get(id).and_then(|n| n.generated_boxes().find(|&g| rendered_box(arena, g).is_some_and(|[left, top, w, h]| x >= left && x < left + w && y >= top && y < top + h)));
    let Some((p, to)) = scrolled_from(arena, generated.unwrap_or(id)).find_map(goes) else { return rv.set_bool(false) };
    let to = snapped(arena, p, to, Aim::Way);
    relative_move(scope, cid, p, to);
    rv.set_bool(true);
}
// __dom.revealOption(selectNid, optionNid): the option shown in its list box, as the keyboard moves to it (`reveal_plan`)
// — the select's scroll alone, no ancestor's (Chrome, Firefox).
fn reveal_option_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let (Some(select), Some(option)) = (nid_arg(scope, &args, 0), nid_arg(scope, &args, 1)) else { return };
    if lay_out_around(scope, cid, select).is_err() {
        return;
    }
    reveal_option(scope, cid, select, option);
}
// …the document laid out, where the option has a box.
fn reveal_option(scope: &mut v8::PinScope<'_, '_>, cid: i32, select: NodeId, option: NodeId) {
    let Some(rect) = rendered_box(realm(scope, cid), option) else { return };
    let plan = reveal_plan(realm(scope, cid), select, rect);
    make(scope, cid, plan);
}
// …and the options selected since the last layout, each in its list box (list_box.rs `options_to_reveal`).
pub(crate) fn reveal_selected(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    if realm(scope, cid).option_reveals.is_empty() {
        return;
    }
    for (select, option) in realm(scope, cid).options_to_reveal() {
        reveal_option(scope, cid, select, option);
    }
}

// __dom.driverScrollBy(nid, dx, dy): Capybara's `scroll_to(:current, offset: [dx, dy])`.
fn driver_scroll_by_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let by = point_arg(scope, &args, 1);
    let cid = realm_id(scope);
    driver_scroll(scope, cid, id, DriverScroll::By(by));
}
// __dom.driverScrollTo(nid, position, x, y): Capybara's `scroll_to` of an element to a point, or (`x` and `y` null) to the
// place named — `top`, `bottom`, `center`: none for another.
fn driver_scroll_to_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let how = if args.get(2).is_null_or_undefined() && args.get(3).is_null_or_undefined() {
        match args.get(1).to_rust_string_lossy(scope).as_str() {
            "top" => DriverScroll::Top,
            "bottom" => DriverScroll::Bottom,
            "center" => DriverScroll::Center,
            _ => return,
        }
    } else {
        DriverScroll::To(point_arg(scope, &args, 2))
    };
    let cid = realm_id(scope);
    driver_scroll(scope, cid, id, how);
}
fn point_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, at: i32) -> [f64; 2] {
    [at, at + 1].map(|i| args.get(i).number_value(scope).filter(|v| !v.is_nan()).unwrap_or(0.0))
}

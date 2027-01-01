// Which boxes keep a SCROLL OFFSET (CSSOM View): the document's scrolling element, and every rendered scroll container
// — asked of the style as the document is styled now, not of the clip flags the last layout left on the boxes
// (walk.rs `clip_flags`), which move only when a pass runs: a panel that gains a class and restores its saved offset in
// the same tick asks before any pass has. And the box a mouse event's offset is measured from.

use style::computed_values::overflow_x::T as Overflow;
use style::properties::ComputedValues;
use style::values::computed::{Display, ScrollSnapType};

use crate::dom::{nid_arg, NodeId, NodeKind, RealmArena};
use crate::rendered::{rendered, with_engine, with_engine_in};
use crate::scroll_snap::Aim;
use crate::style::{primary_style, StyleEngine};
use crate::walk::{replaced_or_control, scrolls, used_overflow, WalkDisplay};

// The document element of `doc`.
pub(crate) fn document_element(arena: &RealmArena, doc: NodeId) -> Option<NodeId> {
    arena.get(doc)?.children.iter().copied().find(|&c| arena.get(c).is_some_and(|n| n.kind == NodeKind::Element))
}

pub(crate) fn overflows(style: &ComputedValues) -> [Overflow; 2] {
    let b = style.get_box();
    [b.overflow_x, b.overflow_y]
}

// CSSOM View `scrollingElement`: the document element in standards mode; in quirks mode the body element where it is not
// POTENTIALLY SCROLLABLE in either axis — a box whose own overflow and its parent's in that axis are each neither
// `visible` nor `clip`, the parent's `clip` taken for `hidden` (Chrome and Firefox: none under `html { overflow: clip }`)
// — else none.
pub(crate) fn scrolling_element(engine: &mut StyleEngine, arena: &RealmArena, doc: NodeId, quirks: bool, now: f64) -> Option<NodeId> {
    if !quirks {
        return document_element(arena, doc);
    }
    let body = arena.body_element(doc)?;
    engine.flush(arena, now);
    let style = |id: Option<NodeId>| id.and_then(|id| primary_style(arena, id)).map(|s| overflows(&s));
    let (Some(own), Some(parent)) = (style(Some(body)), style(arena.get(body).and_then(|n| n.parent))) else { return Some(body) };
    let scrollable = |o: Overflow| !matches!(o, Overflow::Visible | Overflow::Clip);
    // (…"has an associated box": rendered, and not `display: contents`, which generates none)
    let has_box = primary_style(arena, body).is_some_and(|s| s.get_box().clone_display() != Display::Contents);
    let potentially_scrollable = has_box
        && rendered(engine, arena, body, true, false, None, now)
        && (0..2).any(|axis| scrollable(own[axis]) && (parent[axis] == Overflow::Clip || scrollable(parent[axis])));
    (!potentially_scrollable).then_some(body)
}

// Whether `id` keeps a scroll offset: its document's scrolling element (in quirks mode or not), whatever the root's own
// overflow says — that PROPAGATES to the viewport, whose offset the root keeps — and any rendered scroll container: a text input,
// or a box that is no non-replaced inline (Chrome refuses the write on a `<span>` whose overflow computes to `auto`, and
// on an `<img>`) and scrolls in an axis by its overflow as propagated. Everything else refuses the write and reads 0:
// `overflow: visible` or `clip`, the body whose overflow went to the viewport, a box `display: none` or `contents` left out.
pub(crate) fn holds_scroll_offset(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, quirks: bool, now: f64) -> bool {
    let doc = arena.root_of(id);
    if arena.get(doc).is_some_and(|d| d.kind == NodeKind::Document) && scrolling_element(engine, arena, doc, quirks, now) == Some(id) {
        return true;
    }
    let Some(node) = arena.get(id).filter(|n| n.kind == NodeKind::Element) else { return false };
    let text_input = node.is_html_named("input") && node.input_has(crate::input_types::TEXTUAL);
    if !text_input {
        engine.flush(arena, now);
        let Some(style) = primary_style(arena, id) else { return false };
        if !propagated_overflow(arena, id, &style).into_iter().any(scrolls)
            || matches!(style.get_box().walk_display(node.rendering_tag()), Display::Inline | Display::Contents)
        {
            return false;
        }
    }
    rendered(engine, arena, id, true, false, None, now)
}

// Where `id`'s scroll offset is KEPT, the box a scroll of it moves: the VIEWPORT's — kept on the document element — for
// its document's scrolling element (the root in standards mode, the body in quirks mode, whose `scrollTop` is the
// viewport's there: Chrome reads 1350 on both `scrollY` and `body.scrollTop` after a `scrollIntoView`), none for the
// root in quirks mode (CSSOM View: its scroll members read 0 and move nothing there, however the body stands), and
// `id`'s own for every other element.
pub(crate) fn scroll_holder(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, quirks: bool, now: f64) -> Option<NodeId> {
    let doc = arena.root_of(id);
    if arena.get(doc).is_none_or(|d| d.kind != NodeKind::Document) {
        return Some(id);
    }
    let root = document_element(arena, doc);
    if scrolling_element(engine, arena, doc, quirks, now) == Some(id) {
        return root;
    }
    (!(quirks && root == Some(id))).then_some(id)
}

// The overflow a box uses once VIEWPORT PROPAGATION is applied (CSS Overflow 3 §3.3): the root's goes to the viewport,
// and the body's too where the root's is `visible` in both axes — each then `visible` on the box itself (Chrome: `body
// { overflow: auto }` neither clips nor keeps an offset, while under `html { overflow: hidden }` the body scrolls).
fn propagated_overflow(arena: &RealmArena, id: NodeId, style: &ComputedValues) -> [Overflow; 2] {
    const VISIBLE: [Overflow; 2] = [Overflow::Visible, Overflow::Visible];
    let Some(node) = arena.get(id) else { return VISIBLE };
    let doc = arena.root_of(id);
    if arena.get(doc).is_some_and(|d| d.kind == NodeKind::Document) {
        let root = document_element(arena, doc);
        if root == Some(id) {
            return VISIBLE;
        }
        if arena.body_element(doc) == Some(id) && root.and_then(|r| primary_style(arena, r)).is_some_and(|s| overflows(&s) == VISIBLE) {
            return VISIBLE;
        }
    }
    used_overflow(node, style)
}

// Whether a user scrolls the box `id` along each axis, as its keys do: `overflow: auto` or `scroll`, and the viewport, the
// root's, but where the overflow propagated to it hides or clips.
pub(crate) fn user_scrolls(arena: &RealmArena, id: NodeId) -> [bool; 2] {
    let Some(style) = crate::geometry::box_style(arena, id) else { return [false; 2] };
    if arena.layout_root != Some(id) {
        return propagated_overflow(arena, id, &style).map(|o| matches!(o, Overflow::Auto | Overflow::Scroll));
    }
    let body = || arena.body_element(arena.root_of(id)).and_then(|b| primary_style(arena, b)).map(|s| overflows(&s));
    let own = overflows(&style);
    let viewport = if own == [Overflow::Visible; 2] { body().unwrap_or(own) } else { own };
    viewport.map(|o| !matches!(o, Overflow::Hidden | Overflow::Clip))
}

// The box whose padding edge a mouse event's offset is measured from: `id`'s own, or — a non-replaced inline box having
// none — that of the nearest box up the flat tree that is not one (Chrome and Firefox, MouseEvent-prototype-offsetX-
// offsetY: a span's offset is from its container's, an `<img>`'s from its own); an element that generates no box at
// all — `display: contents`, a `<slot>` — passed over on the way, as the layout passes it. A target with no box keeps
// itself, its origin the empty rect's (Chrome: a `display: contents` div's offset is the point's from the viewport's).
pub(crate) fn padding_edge_box(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, now: f64) -> NodeId {
    engine.flush(arena, now);
    let mut at = id;
    loop {
        let Some(node) = arena.get(at) else { return at };
        let display = primary_style(arena, at).map(|s| s.get_box().walk_display(node.rendering_tag()));
        let boxless = matches!(display, None | Some(Display::Contents | Display::None));
        if (at == id && boxless) || (!boxless && (display != Some(Display::Inline) || replaced_or_control(arena, at, node))) {
            return at;
        }
        match crate::geometry::flat_parent(arena, at).filter(|&p| arena.get(p).is_some_and(|n| n.kind == NodeKind::Element)) {
            Some(parent) => at = parent,
            None => return at,
        }
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "scrollingElement", scrolling_element_op);
    crate::dom::register(scope, ns, "scrollElement", scroll_element_op);
    crate::dom::register(scope, ns, "scrollViewport", scroll_viewport_op);
    crate::dom::register(scope, ns, "scrollOffset", scroll_offset_op);
    crate::dom::register(scope, ns, "viewportScroll", viewport_scroll_op);
    crate::dom::register(scope, ns, "paddingEdgeBox", padding_edge_box_op);
}

// A box of realm `cid`'s document that keeps a scroll offset — the root for the viewport — moved to (x, y), an axis given
// as None staying, each clamped to its scroll range as the scrollTop / scrollLeft setters clamp (one with no range — no
// box laid out — to 0): `scrollTo(0, scrollHeight)` lands at `scrollHeight - clientHeight`, which puts a list's sentinel
// INSIDE the viewport where an IntersectionObserver sees it. Where it moved, its document's pending scroll and scrollend
// event targets have it — the DOCUMENT for its viewport, whose three names (`document`, `documentElement`,
// `scrollingElement`) are one scrolling box — and the rendering update whose scroll steps fire them is asked for
// (timers.rs `RENDER_SCROLL`): a document with pending scroll events owes one, so the loop is woken for a page that just
// scrolled, and the observations a scroll owes noted (walk_ops.rs `note_scrolled`). Whether it moved. The realm laid out
// first, by the caller.
pub(crate) fn scroll_move(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, to: [Option<f64>; 2]) -> bool {
    let moved = move_offset(scope, cid, id, to, false);
    // (…by something other than anchoring: the anchor it kept is selected again, scroll_anchoring.rs — and where its load
    // scrolled the viewport to, it is no more: document_scroll.rs)
    if moved {
        let arena = crate::dom::realm(scope, cid);
        arena.scroll_anchors.forget(id);
        if viewport_box(arena, cid) == Some(id) {
            arena.load_scrolled = None;
        }
    }
    moved
}
// …and the move a RELATIVE scroll makes (`scrollBy`, a key), which a container's `scrolled` state goes by (scroll_state.rs).
pub(crate) fn relative_move(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, to: [Option<f64>; 2]) -> bool {
    let at = |scope: &mut v8::PinScope<'_, '_>| crate::dom::realm(scope, cid).get(id).map_or([0.0; 2], |n| n.scroll);
    let was = at(scope);
    let moved = scroll_move(scope, cid, id, to);
    if moved {
        let now = at(scope);
        crate::dom::realm(scope, cid).scroll_states.scrolled_by(id, [now[0] - was[0], now[1] - was[1]]);
    }
    moved
}
// …and the move a LAYOUT makes of it, to the range its box has now (geometry.rs `clamped_scrolls`) or by a SCROLL ANCHORING
// adjustment (scroll_anchoring.rs `adjust`): a scroll as any other, its `scroll` event fired (CSS Scroll Anchoring 1 §2.2)
// and its `scrollend` (Chrome 159, Firefox 162, of either), but its anchor kept.
pub(crate) fn layout_move(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, to: [f64; 2]) {
    move_offset(scope, cid, id, to.map(Some), true);
}
// (…to the fraction it is given: `scrollTop` is an `unrestricted double` to CSSOM View, and Firefox 162 keeps 10.4, where
// Chrome 159 scrolls to whole pixels)
fn move_offset(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, to: [Option<f64>; 2], by_layout: bool) -> bool {
    // (…a document in a `display: none` frame has no scrolling box: Chrome, Firefox)
    if !crate::rendered::frames_rendered(scope, cid, false) {
        return false;
    }
    let arena = crate::dom::realm(scope, cid);
    let range = crate::geometry::scroll_range(arena, id);
    let Some(from) = arena.get(id).map(|n| n.scroll) else { return false };
    let to = [0, 1].map(|axis| to[axis].map_or(from[axis], |v| range.map_or(0.0, |r| v.max(r[axis][0]).min(r[axis][1]))));
    if to == from {
        return false;
    }
    // (…a pseudo-element's box told of as its element's: Chrome and Firefox)
    let element = crate::geometry::originating_element(arena, id);
    let Some(doc) = crate::dom::node_document(scope, element) else { return false };
    let arena = crate::dom::realm(scope, cid);
    let viewport = document_element(arena, doc) == Some(id)
        || (arena.document_mode(Some(doc)).0
            && with_engine_in(scope, cid, |engine, arena, now| scrolling_element(engine, arena, doc, true, now) == Some(id)).unwrap_or(false));
    let arena = crate::dom::realm(scope, cid);
    arena.scrolled();
    if let Some(node) = arena.get_mut_quietly(id) {
        node.scroll = to;
        arena.note_scrolled_node(id, to != [0.0; 2]);
    }
    let target = if viewport { doc } else { element };
    if by_layout {
        arena.queue_layout_scroll_events(doc, target, from, to);
    } else {
        arena.queue_scroll_events(doc, target);
    }
    crate::timers::wake(scope);
    crate::walk_ops::note_scrolled(scope, cid);
    true
}
// CSSOM View's scroll of element `id` to a position, or `by` an offset (`scroll` / `scrollTo` / `scrollBy`, `scrollTop` /
// `scrollLeft`), each axis given: only where it keeps a scroll offset (`holds_scroll_offset`) — every other element
// refuses the write and reads back 0, as Chrome's `overflow: visible` / `clip`, a body whose overflow propagated, a
// `display: none` box — and of the box it is kept on (`scroll_holder`).
fn scroll_element(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, to: [Option<f64>; 2], by: bool) {
    let quirks = quirks_of(scope, id);
    let kept = with_engine_in(scope, cid, |engine, arena, now| {
        holds_scroll_offset(engine, arena, id, quirks, now).then(|| scroll_holder(engine, arena, id, quirks, now)).flatten()
    });
    if let Some(kept) = kept.flatten() {
        scroll_box(scope, cid, kept, to, by);
    }
}
// …and of the box that keeps an offset itself — the root for the VIEWPORT, which is what the window's scrolls and a
// driver's move whatever element is the document's scrolling element: one there is none of (a quirks page whose body
// scrolls itself) scrolls all the same (Chrome: `scrollY` 500 after `scrollTo(0, 500)`).
pub(crate) fn scroll_box(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, to: [Option<f64>; 2], by: bool) {
    if crate::walk_ops::lay_out_scroller(scope, cid, id).is_err() {
        return;
    }
    let arena = crate::dom::realm(scope, cid);
    let scale = offset_scale(arena, cid, id);
    let to = to.map(|v| v.map(|v| v * scale));
    // (…by 0 the axis stays)
    let to = if by { [0, 1].map(|axis| to[axis].filter(|&d| d != 0.0).map(|d| shown_offset(arena, id, axis) + d)) } else { to };
    let to = if arena.scroll_snaps.any() {
        crate::scroll_snap::snapped(arena, id, to, if by { Aim::Way } else { Aim::Place })
    } else {
        to
    };
    if by {
        relative_move(scope, cid, id, to);
    } else {
        scroll_move(scope, cid, id, to);
    }
}
// The scale box `id`'s scroll offsets are given and read in: none for the root, whose are the viewport's in its pixels,
// as the window's are; any other box's its effective zoom (geometry.rs `zoom_of`), its offsets in its own coordinate space
// as its scrolling area is (CSS Viewport 1 §5 — Chrome and Firefox: a `zoom: 2` scroller of 200px of content in 50
// scrolls to 150, not 300).
fn offset_scale(arena: &RealmArena, cid: i32, id: NodeId) -> f64 {
    if viewport_box(arena, cid) == Some(id) { 1.0 } else { crate::geometry::zoom_of(arena, id) }
}
// The scroll offset box `id` shows in `axis` as laid out: what it keeps, or 0 while it has none to show (CSSOM View:
// `scrollTop` of an element with no associated box is zero — Chrome and Firefox read 0 under `display: none` or `overflow:
// visible`, and the kept offset again once it is a scroller again).
pub(crate) fn shown_offset(arena: &RealmArena, id: NodeId, axis: usize) -> f64 {
    arena.get(id).filter(|_| crate::geometry::has_offset(arena, id)).map_or(0.0, |node| node.scroll[axis])
}
// …read once its realm is laid out, as a browser's is, so an offset whose content has shrunk since reads at its new end
// (geometry.rs `clamped_scrolls`), in the scale it is given in (`offset_scale`). One that keeps 0, which is in
// every range, is moved by no layout but one that snaps the box (`may_snap`) or shows an option selected in it
// (list_box.rs `options_to_reveal`) or a caret (`caret_reveals`): the everyday read pays for none.
fn settled_offset(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, axis: usize) -> f64 {
    let arena = crate::dom::realm(scope, cid);
    let still = arena.get(id).is_none_or(|node| node.scroll[axis] == 0.0) && (arena.option_reveals.is_empty() || !arena.is_list_box(id)) && !arena.caret_reveals.iter().any(|r| r.may_scroll(id));
    if still && !may_snap(scope, cid, id) || crate::walk_ops::lay_out_scroller(scope, cid, id).is_err() {
        return 0.0;
    }
    let arena = crate::dom::realm(scope, cid);
    shown_offset(arena, id, axis) / offset_scale(arena, cid, id)
}
// Whether a layout may snap box `id` (scroll_snap.rs), as its style asks — which no style of a page that never named the
// property does.
fn may_snap(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) -> bool {
    if !crate::dom::realm(scope, cid).snaps_named() {
        return false;
    }
    with_engine_in(scope, cid, |engine, arena, now| {
        engine.flush(arena, now);
        primary_style(arena, id).is_some_and(|s| s.get_box().scroll_snap_type != ScrollSnapType::none())
    })
    .unwrap_or(false)
}
// Whether `id`'s node document is in quirks mode.
fn quirks_of(scope: &mut v8::PinScope<'_, '_>, id: NodeId) -> bool {
    let doc = crate::dom::node_document(scope, id);
    crate::dom::dom(scope).arena.document_mode(doc).0
}
// A scroll's `x, y, by` from argument `at` on: an axis not given (undefined) None, one not finite 0 (CSSOM View "normalize
// non-finite values").
fn scroll_args(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, at: i32) -> ([Option<f64>; 2], bool) {
    let to = [at, at + 1].map(|i| args.get(i).is_number().then(|| args.get(i).number_value(scope).filter(|v| v.is_finite()).unwrap_or(0.0)));
    (to, args.get(at + 2).is_true())
}
// __dom.scrollElement(nid, x, y, by) — `scroll_element`.
fn scroll_element_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let (to, by) = scroll_args(scope, &args, 1);
    let cid = crate::dom::realm_id(scope);
    scroll_element(scope, cid, id, to, by);
}
// __dom.scrollViewport(x, y, by) — the window's scrolls (`scroll_box` of the root): none of a document with no root.
fn scroll_viewport_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let (to, by) = scroll_args(scope, &args, 0);
    let cid = crate::dom::realm_id(scope);
    if let Some(root) = viewport_box(crate::dom::realm(scope, cid), cid) {
        scroll_box(scope, cid, root, to, by);
    }
}
pub(crate) fn viewport_box(arena: &RealmArena, cid: i32) -> Option<NodeId> {
    document_element(arena, arena.realm_document(cid)?)
}
impl RealmArena {
    // Where the viewport of realm `cid`'s document is scrolled to, as it stands.
    pub(crate) fn viewport_offset(&self, cid: i32) -> [f64; 2] {
        viewport_box(self, cid).and_then(|root| self.get(root)).map_or([0.0; 2], |root| root.scroll)
    }
}
// The node the scroll offset of `id` is kept on (`scroll_holder`), as its own realm has it.
pub(crate) fn kept_on(scope: &mut v8::PinScope<'_, '_>, id: NodeId) -> Option<NodeId> {
    let realm = crate::dom::dom(scope).arena.get(id)?.realm;
    kept_in(scope, realm, id)
}
fn kept_in(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) -> Option<NodeId> {
    let quirks = quirks_of(scope, id);
    with_engine_in(scope, cid, |engine, arena, now| scroll_holder(engine, arena, id, quirks, now)).unwrap_or(Some(id))
}
// __dom.scrollOffset(nid, axis) -> the element's `scrollLeft` (`axis` 0) or `scrollTop` (1): the offset of the box it is
// kept on (`scroll_holder`, `settled_offset`), 0 where a browser keeps none.
fn scroll_offset_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_double(0.0) };
    let axis = axis_arg(scope, &args, 1);
    let cid = crate::dom::realm_id(scope);
    let kept = kept_in(scope, cid, id);
    rv.set_double(kept.map_or(0.0, |kept| settled_offset(scope, cid, kept, axis)));
}
// __dom.viewportScroll(axis) -> the viewport's own offset, whatever element is the scrolling element: `window.scrollX` /
// `scrollY`.
fn viewport_scroll_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let axis = axis_arg(scope, &args, 0);
    let cid = crate::dom::realm_id(scope);
    let root = viewport_box(crate::dom::realm(scope, cid), cid);
    rv.set_double(root.map_or(0.0, |root| settled_offset(scope, cid, root, axis)));
}
fn axis_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, at: i32) -> usize {
    (args.get(at).int32_value(scope).unwrap_or(0) as usize).min(1)
}

// __dom.scrollingElement(docNid) -> [the document's scrolling element] or [] (`scrolling_element`), as
// `nodes_value` answers — in the document's mode (`document_mode`).
fn scrolling_element_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let found = with_engine(scope, |engine, arena, now| {
        let quirks = arena.document_mode(Some(doc)).0;
        scrolling_element(engine, arena, doc, quirks, now)
    })
    .flatten();
    let cid = crate::dom::realm_id(scope);
    rv.set(crate::dom::nodes_value(scope, cid, found.as_slice()));
}

// __dom.paddingEdgeBox(nid) -> [the box a mouse event's offset is measured from] (`padding_edge_box`), as
// `nodes_value` answers.
fn padding_edge_box_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let found = with_engine(scope, |engine, arena, now| padding_edge_box(engine, arena, id, now)).unwrap_or(id);
    let cid = crate::dom::realm_id(scope);
    rv.set(crate::dom::nodes_value(scope, cid, &[found]));
}

// Where a document is scrolled to as it is navigated to: HTML "scroll to the fragment" — a fragment navigation's, and a
// load's once its parser stops — and the scroll position data a session history entry keeps of its document
// (session_history.rs `KeptScroll`), which a traversal and a reload restore. The VIEWPORT's alone: a document made again
// restores no scroller of its own, which Firefox does not either (measured 2026-12-24; Chrome shows the document it kept,
// its scrollers where they were), nor does a traversal within a document (Chrome and Firefox). Each of its frames comes back
// to the entry it was left at (session_history.rs `Traversable::adopt`), and so to where that was scrolled.

use crate::dom::{dom, realm, realm_id, NodeId, RealmArena};
use crate::scroll_boxes::{scroll_box, viewport_box};
use crate::scroll_into_view::{scroll_into_view, Align};
use crate::session_history::{keep_scroll_of, kept_scroll_of, KeptScroll};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "keepScroll", keep_scroll_op);
    crate::dom::register(scope, ns, "keptScroll", kept_scroll_op);
    crate::dom::register(scope, ns, "restoreScroll", restore_scroll_op);
}

// HTML "scroll to the fragment" for realm `cid`'s document, its target element set: the element's hidden ancestors revealed
// ("ancestor revealing algorithm"), then it scrolled into view — "block" "start", "inline" "nearest" — and focused with the
// viewport as the fallback (focus_update.rs `fragment_focus`); or, `top`, a fragment that names the top of the document,
// the document scrolled to its beginning. None: a script was terminated.
pub(crate) fn scroll_to_fragment(scope: &mut v8::PinScope<'_, '_>, cid: i32, top: bool) -> Option<()> {
    let arena = realm(scope, cid);
    match fragment_target(arena, cid) {
        Some(target) => {
            reveal(scope, target)?;
            crate::content_visibility::open_target(scope, cid, target);
            scroll_into_view(scope, cid, target, Align::Start, Align::Nearest);
            crate::focus_update::fragment_focus(scope, cid)
        }
        None => {
            if top {
                scroll_viewport_to(scope, cid, [0.0; 2]);
            }
            Some(())
        }
    }
}
fn scroll_viewport_to(scope: &mut v8::PinScope<'_, '_>, cid: i32, to: [f64; 2]) {
    if let Some(root) = viewport_box(realm(scope, cid), cid) {
        scroll_box(scope, cid, root, to.map(Some), false);
    }
}

// HTML "ancestor revealing algorithm" for `target`: what hides it in the flat tree — a `hidden=until-found`, a closed
// `<details>` whose content it is in, `[element, whether a details, …]` from it outwards — revealed by the bindings, whose
// `beforematch` may change any of it (dom-nodes.js `revealAncestors`).
fn reveal(scope: &mut v8::PinScope<'_, '_>, target: NodeId) -> Option<()> {
    let hiding = hiding_ancestors(&dom(scope).arena, target);
    if hiding.is_empty() {
        return Some(());
    }
    let mut items = Vec::with_capacity(hiding.len() * 2);
    for (id, details) in hiding {
        items.push(crate::dom::node_value(scope, Some(id)));
        items.push(v8::Boolean::new(scope, details).into());
    }
    let list = v8::Array::new_with_elements(scope, &items).into();
    crate::dom::call_host_step(scope, "revealAncestors", &[list]).map(drop)
}
fn hiding_ancestors(arena: &RealmArena, target: NodeId) -> Vec<(NodeId, bool)> {
    let mut hiding = Vec::new();
    let mut at = Some(target);
    while let Some(id) = at {
        let Some(node) = arena.get(id) else { break };
        if node.is_html() && node.plain_attr("hidden").is_some_and(|v| v.eq_ignore_ascii_case("until-found")) {
            hiding.push((id, false));
        }
        let parent = crate::geometry::flat_parent(arena, id);
        let closed = |p: &NodeId| arena.get(*p).is_some_and(|p| p.is_html_named("details") && p.plain_attr("open").is_none());
        if let Some(details) = parent.filter(closed).filter(|_| !arena.is_details_summary(id)) {
            hiding.push((details, true));
        }
        at = parent;
    }
    hiding
}

// What a document's load scrolls it to: where its entry was left, or its fragment's target.
#[derive(Clone, Copy)]
pub(crate) enum LoadScroll {
    Entry([f64; 2]),
    Fragment,
}

// Realm `cid`'s document `doc` scrolled as its parser stops, before its `DOMContentLoaded` (HTML "update document for
// history step application" of a new document): to where the entry it is made of was left, a traversal's or a reload's
// ("restore persisted state") — left alone where that entry's scroll restoration mode is "manual" (Firefox, and WPT
// scroll-restoration-fragment-scrolling-*: no fragment scrolled to either) — else to its fragment ("try to scroll to the
// fragment"). A document with neither is laid out for none of it. One a script opened comes to its entry no second time:
// its fragment alone, whatever that indicates in what was written (Chrome, Firefox).
pub(crate) fn scroll_parsed(scope: &mut v8::PinScope<'_, '_>, cid: i32, doc: NodeId) {
    let arena = realm(scope, cid);
    let kept = if arena.document_states.lifecycle(doc).is_opened() {
        arena.retarget_to_url(doc);
        None
    } else {
        kept_scroll_of(arena, cid, None)
    };
    let to = match kept {
        Some(KeptScroll { manual: true, .. } | KeptScroll { at: [0.0, 0.0], .. }) => return,
        Some(KeptScroll { at, .. }) => LoadScroll::Entry(at),
        None if fragment_target(arena, cid).is_none() => return,
        None => LoadScroll::Fragment,
    };
    match to {
        LoadScroll::Entry(to) => scroll_viewport_to(scope, cid, to),
        LoadScroll::Fragment => {
            scroll_to_fragment(scope, cid, false);
        }
    }
    realm(scope, cid).load_scrolled = Some(to);
}
// …and, its `DOMContentLoaded` fired, to its fragment where that indicated nothing as its parser stopped and indicates an
// element now: one a deferred or module script, or a `DOMContentLoaded` listener, inserted. HTML gives up as the parser
// stops ("If … document's parser … has stopped parsing …, then abort these steps"); Chrome 159 scrolls there as the event is
// done, Firefox 162 as the load is, whatever scrolled the page meanwhile (whatwg/html#10914) — an element inserted later, or
// in a document a script opened, by one of the two alone, and the text not. One come to the position its entry was left at
// has its target element, and stays there.
pub(crate) fn scroll_content_loaded(scope: &mut v8::PinScope<'_, '_>, cid: i32, doc: NodeId) {
    let arena = realm(scope, cid);
    if arena.document_states.lifecycle(doc).is_opened() || !arena.location.is_at_target() || !arena.retry_target(doc) {
        return;
    }
    if kept_scroll_of(arena, cid, None).is_none() {
        scroll_to_fragment(scope, cid, false);
        realm(scope, cid).load_scrolled = Some(LoadScroll::Fragment);
    }
}
// …and again as its `load` is about to fire, whose images and sheets may have moved what it scrolled to since, or made room
// to scroll — where nothing else has scrolled it (`load_scrolled`, `scroll_move`): Chrome and Firefox both end there. (HTML
// has the restoration "continue to attempt to do so periodically", and the fragment tried until it is found.)
pub(crate) fn scroll_loaded(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    let arena = realm(scope, cid);
    match arena.load_scrolled.take() {
        Some(LoadScroll::Entry(to)) => scroll_viewport_to(scope, cid, to),
        Some(LoadScroll::Fragment) => {
            if let Some(target) = fragment_target(arena, cid) {
                scroll_into_view(scope, cid, target, Align::Start, Align::Nearest);
            }
        }
        None => {}
    }
}

// The element the fragment of realm `cid`'s document's URL indicates: its target element, until a script's `pushState` moved
// the URL off it.
fn fragment_target(arena: &RealmArena, cid: i32) -> Option<NodeId> {
    let target = arena.target_element_of(cid, arena.realm_document(cid)?)?;
    arena.location.is_at_target().then_some(target)
}

// __dom.keepScroll(entry): session history entry `entry` of the calling realm's traversable, which its document leaves,
// keeping where its viewport is (HTML "save persisted state").
fn keep_scroll_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(0).number_value(scope).unwrap_or(0.0) as u64;
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    keep_scroll_of(arena, cid, id, arena.viewport_offset(cid));
}
// __dom.keptScroll(entry) -> `[x, y, manual, atX, atY]`, where entry `entry` was left, for a document about to move within to it,
// whether its scroll restoration mode leaves that to the page, and where the document is scrolled to now; null for none kept.
fn kept_scroll_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(0).number_value(scope).unwrap_or(0.0) as u64;
    let cid = realm_id(scope);
    let Some(KeptScroll { at: [x, y], manual }) = kept_scroll_of(realm(scope, cid), cid, Some(id)) else { return rv.set_null() };
    let now = realm(scope, cid).viewport_offset(cid);
    let number = |v: f64| v8::Number::new(scope, v).into();
    let [x, y, at_x, at_y] = [x, y, now[0], now[1]].map(number);
    let kept = [x, y, v8::Boolean::new(scope, manual).into(), at_x, at_y];
    rv.set(v8::Array::new_with_elements(scope, &kept).into());
}
// __dom.restoreScroll(x, y, atX, atY): …the document scrolled there — `atX` and `atY` given, where it is scrolled to those still.
fn restore_scroll_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let at = [0, 1].map(|i| args.get(i).number_value(scope).unwrap_or(0.0));
    let cid = realm_id(scope);
    let was = [2, 3].map(|i| args.get(i).number_value(scope).filter(|v| !v.is_nan()));
    let now = realm(scope, cid).viewport_offset(cid);
    if [0, 1].iter().all(|&axis| was[axis].is_none_or(|v| v == now[axis])) {
        scroll_viewport_to(scope, cid, at);
    }
}

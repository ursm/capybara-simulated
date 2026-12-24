// The Fullscreen API: an element's fullscreen flag (`STATE_FULLSCREEN`, which puts it in its document's top layer), a
// document's fullscreen element — the topmost of them — `requestFullscreen()` and "exit fullscreen", over every document
// from the element's up to its top-level one, and the `fullscreenchange` and `fullscreenerror` events each document owes,
// which the rendering update fires. The promises are the bindings' (dom-nodes.js). (…the driver's window has no chrome to
// hide, and fills its display unless the test resized it: its viewport keeps its size, and no keyboard is there to lock.)

use web_atoms::ns;

use crate::dom::{dom, nid_arg, node_document, NodeId, RealmArena, STATE_FULLSCREEN, STATE_POPOVER_OPEN};

impl RealmArena {
    // The fullscreen element of realm `realm`'s document.
    pub(crate) fn fullscreen_element(&self, realm: i32) -> Option<NodeId> {
        self.realm_state(realm)?.top_layer.iter().rev().copied().find(|&e| self.has_state(e, STATE_FULLSCREEN))
    }
    fn fullscreen_elements(&self, realm: i32) -> Vec<NodeId> {
        self.realm_state(realm).map_or_else(Vec::new, |s| s.top_layer.iter().copied().filter(|&e| self.has_state(e, STATE_FULLSCREEN)).collect())
    }
    fn set_fullscreen_flag(&mut self, el: NodeId, on: bool) {
        let Some((realm, bits)) = self.get(el).map(|n| (n.realm, n.state)) else { return };
        // (…removed from the top layer and added to it again, on top, where it was in it)
        let arena = self.enter(realm);
        arena.set_state(el, bits & !STATE_FULLSCREEN);
        if on {
            arena.set_state(el, bits | STATE_FULLSCREEN);
        } else {
            arena.iframe_fullscreen.remove(&el);
        }
    }
    fn unfullscreen_document(&mut self, realm: i32) {
        for el in self.fullscreen_elements(realm) {
            self.set_fullscreen_flag(el, false);
        }
    }
    // An event realm `realm`'s document owes `el`: a `fullscreenchange`, or a `fullscreenerror`. (An ordered set's.)
    fn owe_fullscreen_event(&mut self, realm: i32, change: bool, el: NodeId) {
        if let Some(state) = self.realm_state_mut(realm)
            && !state.fullscreen_events.contains(&(change, el))
        {
            state.fullscreen_events.push((change, el));
        }
    }
    pub(crate) fn owes_fullscreen_events(&self, realm: i32) -> bool {
        self.realm_state(realm).is_some_and(|s| !s.fullscreen_events.is_empty())
    }
    // "Collect documents to unfullscreen" from realm `realm`'s: it, and each up the frame tree whose fullscreen element
    // is there for the one below it alone — a simple fullscreen document's container, not made fullscreen itself.
    fn documents_to_unfullscreen(&self, realm: i32) -> Vec<i32> {
        let mut docs = vec![realm];
        let mut last = realm;
        while self.fullscreen_elements(last).len() == 1
            && let Some(container) = self.live_container(last).filter(|c| !self.iframe_fullscreen.contains(c))
            && let Some(parent) = self.get(container).map(|n| n.realm)
        {
            docs.push(parent);
            last = parent;
        }
        docs
    }
    // "Exit fullscreen" realm `realm`'s document, which has a fullscreen element — `removed`, the one its removing
    // steps run for, or none.
    fn exit_fullscreen(&mut self, realm: i32, removed: Option<NodeId>) {
        let top = self.ancestor_realms(realm).last().copied().unwrap_or(realm);
        let whole = self.documents_to_unfullscreen(realm).contains(&top) && self.fullscreen_elements(top).len() == 1;
        let realm = if whole { top } else { realm };
        if let Some(el) = self.fullscreen_element(realm).filter(|&el| Some(el) == removed) {
            self.owe_fullscreen_event(realm, true, el);
            self.set_fullscreen_flag(el, false);
        }
        let descendants: Vec<i32> = self.descendant_realms(realm).into_iter().filter(|&r| self.fullscreen_element(r).is_some()).collect();
        if self.fullscreen_element(realm).is_none() {
            return;
        }
        for doc in self.documents_to_unfullscreen(realm) {
            let Some(el) = self.fullscreen_element(doc) else { continue };
            self.owe_fullscreen_event(doc, true, el);
            if whole {
                self.unfullscreen_document(doc);
            } else {
                self.set_fullscreen_flag(el, false);
            }
        }
        for doc in descendants {
            let Some(el) = self.fullscreen_element(doc) else { continue };
            self.owe_fullscreen_event(doc, true, el);
            self.unfullscreen_document(doc);
        }
    }
    // "Fully exit fullscreen" realm `realm`'s document: each of its elements down to its fullscreen element out of it,
    // then it exits.
    pub(crate) fn fully_exit_fullscreen(&mut self, realm: i32) {
        let mut elements = self.fullscreen_elements(realm);
        if elements.pop().is_none() {
            return;
        }
        for el in elements {
            self.set_fullscreen_flag(el, false);
        }
        self.exit_fullscreen(realm, None);
    }
    // Realm `realm`'s Document object is renewed for the next document (document_lifecycle.rs `renew_op`): the one it was
    // has exited, and what it owed is none of the next one's.
    pub(crate) fn renew_fullscreen(&mut self, realm: i32) {
        self.fully_exit_fullscreen(realm);
        if let Some(state) = self.realm_state_mut(realm) {
            state.fullscreen_events.clear();
        }
    }
    // The removing steps of `el`, which has its fullscreen flag set.
    pub(crate) fn fullscreen_removed(&mut self, el: NodeId) {
        let Some(realm) = self.get(el).map(|n| n.realm) else { return };
        if self.fullscreen_element(realm) == Some(el) {
            self.exit_fullscreen(realm, Some(el));
        }
        self.set_fullscreen_flag(el, false);
    }
}

// "Fullscreen element ready check".
fn ready(arena: &mut RealmArena, el: NodeId) -> bool {
    let Some(realm) = arena.document_realm_of(el) else { return false };
    let showing = arena.get(el).is_some_and(|n| n.is_html() && n.state & STATE_POPOVER_OPEN != 0);
    !showing && crate::permissions_policy::allowed_to_use(arena, realm, "fullscreen")
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "fullscreenElement", element_op);
    crate::dom::register(scope, ns, "fullscreenEnabled", enabled_op);
    crate::dom::register(scope, ns, "fullscreenRequest", request_op);
    crate::dom::register(scope, ns, "fullscreenEnter", enter_op);
    crate::dom::register(scope, ns, "fullscreenCanExit", can_exit_op);
    crate::dom::register(scope, ns, "fullscreenExit", exit_op);
    crate::dom::register(scope, ns, "takeFullscreenEvents", take_events_op);
}

// The realm of the document an op's argument `i` is, where it is fully active.
fn active_realm(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, i: i32) -> Option<i32> {
    let doc = nid_arg(scope, args, i)?;
    let arena = &dom(scope).arena;
    arena.get(doc).map(|d| d.realm).filter(|_| arena.document_fully_active(doc))
}

// __dom.fullscreenElement(rootNid, docNid) -> DocumentOrShadowRoot's `fullscreenElement` of `root`, a document or a
// shadow root whose node document is `doc`: the document's fullscreen element retargeted against it, where that is in
// its tree.
fn element_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(root), Some(doc)) = (nid_arg(scope, &args, 0), nid_arg(scope, &args, 1)) else { return rv.set_null() };
    let arena = &dom(scope).arena;
    let found = arena
        .get(doc)
        .and_then(|d| arena.fullscreen_element(d.realm))
        .filter(|&el| arena.shadow_including_root(el) == doc)
        .map(|el| crate::event_path::retarget_node(arena, el, root))
        .filter(|&candidate| arena.root_of(candidate) == root);
    rv.set(crate::dom::node_value(scope, found));
}

// __dom.fullscreenEnabled(docNid) -> whether the document is allowed to use fullscreen.
fn enabled_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let allowed = active_realm(scope, &args, 0).is_some_and(|realm| crate::permissions_policy::allowed_to_use(&mut dom(scope).arena, realm, "fullscreen"));
    rv.set_bool(allowed);
}

// What `requestFullscreen()` finds as it is called: its document not fully active, whose promise is rejected with no more
// said; a request refused, whose `fullscreenerror` comes with the rejection; or one to go on with.
const REQUEST_INACTIVE: u32 = 0;
const REQUEST_REFUSED: u32 = 1;
const REQUEST_ALLOWED: u32 = 2;
// __dom.fullscreenRequest(nid) -> what the synchronous steps of `requestFullscreen()` of the element find
// (`REQUEST_*`), its window's activation consumed where they allow it.
fn request_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(el) = nid_arg(scope, &args, 0) else { return };
    let doc = node_document(scope, el);
    let arena = &mut dom(scope).arena;
    let Some(realm) = doc.filter(|&d| arena.document_fully_active(d)).and_then(|d| arena.get(d)).map(|d| d.realm) else {
        return rv.set_uint32(REQUEST_INACTIVE);
    };
    let displayable = arena.get(el).is_some_and(|n| match &*n.local_name {
        "svg" => n.is_html() || n.ns == ns!(svg),
        "math" => n.is_html() || n.ns == ns!(mathml),
        name => n.is_html() && name != "dialog",
    });
    let allowed = displayable && ready(arena, el) && arena.consume_activation(realm);
    rv.set_uint32(if allowed { REQUEST_ALLOWED } else { REQUEST_REFUSED });
}

// __dom.fullscreenEnter(nid, docNid, allowed) -> whether the element, asked for in the document `doc`, is fullscreen now:
// it in its document, and the container of each document from there up in its own, each document's popovers it is not in
// hidden — refused, by its request or as it is no longer ready, a `fullscreenerror` owed.
fn enter_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(el), Some(pending)) = (nid_arg(scope, &args, 0), nid_arg(scope, &args, 1)) else { return };
    let moved = node_document(scope, el) != Some(pending);
    let arena = &mut dom(scope).arena;
    if !args.get(2).is_true() || moved || !ready(arena, el) {
        if let Some(realm) = arena.get(pending).map(|d| d.realm) {
            arena.owe_fullscreen_event(realm, false, el);
        }
        return rv.set_bool(false);
    }
    let mut next = Some(el);
    while let Some(at) = next {
        let arena = &mut dom(scope).arena;
        let Some(realm) = arena.document_realm_of(at) else { break };
        if arena.fullscreen_element(realm) == Some(at) {
            next = arena.live_container(realm);
            continue;
        }
        if let Some(doc) = arena.realm_document(realm) {
            let hide_until = arena.topmost_popover_ancestor(doc, at, None);
            if let Err(crate::close_watchers::Stop::Terminated) = crate::popovers::hide_popovers_until(scope, doc, hide_until, false, true) {
                return;
            }
        }
        let arena = &mut dom(scope).arena;
        arena.owe_fullscreen_event(realm, true, at);
        // (…one a popover's `beforetoggle` took out of its document fullscreen no more: its removing steps have run)
        if arena.document_realm_of(at) != Some(realm) {
            break;
        }
        if at == el && arena.get(at).is_some_and(|n| n.is_html_named("iframe")) {
            arena.iframe_fullscreen.insert(at);
        }
        arena.set_fullscreen_flag(at, true);
        next = arena.live_container(realm);
        // (…the focus it blocks now is let go of after the event: Chrome, Firefox)
        crate::timers::owe_focus_fixup(scope, realm);
    }
    rv.set_bool(true);
}

// __dom.fullscreenCanExit(docNid) -> whether "exit fullscreen" goes on for the document: fully active, with a fullscreen
// element.
fn can_exit_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let exits = active_realm(scope, &args, 0).is_some_and(|realm| dom(scope).arena.fullscreen_element(realm).is_some());
    rv.set_bool(exits);
}
// __dom.fullscreenExit(docNid) — the document exits fullscreen, where it still has a fullscreen element.
fn exit_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(realm) = active_realm(scope, &args, 0) else { return };
    let arena = &mut dom(scope).arena;
    if arena.fullscreen_element(realm).is_some() {
        arena.exit_fullscreen(realm, None);
    }
}

// __dom.takeFullscreenEvents() -> `[change, element, …]`: the events the calling realm's document owes, a
// `fullscreenchange` or else a `fullscreenerror` each, owed no more.
fn take_events_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let events = dom(scope).arena.realm_state_mut(cid).map(|s| std::mem::take(&mut s.fullscreen_events)).unwrap_or_default();
    let mut items: Vec<v8::Local<v8::Value>> = Vec::with_capacity(events.len() * 2);
    for (change, el) in events {
        items.push(v8::Boolean::new(scope, change).into());
        items.push(crate::dom::node_value(scope, Some(el)));
    }
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

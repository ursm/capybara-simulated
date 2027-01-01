// A `javascript:` URL's navigation (HTML "navigate to a javascript: URL", "evaluate a javascript: URL"): its script run in the
// document it navigates on a queued task — a top-level Script, its declarations the global's — and a STRING completion
// value the markup of the document that replaces it, at its URL (the response's URL is the active document's); any other
// replaces none, the document staying. A top-level document's is replaced by the host, as the task has ended
// (navigation_plan.rs `plan_javascript_document`, browser.rb `commit_javascript_document`); a frame's through its container,
// on a task of that one's realm. What runs the script, and the tasks, are the bindings' (url-parse.js `queueJavascriptURL`).

use crate::dom::{call_host_step, dom, node_value, realm, realm_id, register, NodeId};
use crate::session_history::{begin_javascript_document_of, begin_javascript_of, javascript_due_of, take_javascript_document_of, traversing_of};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "runJavascriptURL", run_op);
    register(scope, ns, "frameJavascriptURL", frame_url_op);
    register(scope, ns, "javascriptURLSource", source_op);
    register(scope, ns, "javascriptURLDone", done_op);
    register(scope, ns, "javascriptMarkup", markup_op);
    register(scope, ns, "javascriptDocument", document_op);
    register(scope, ns, "javascriptFrameDocument", frame_document_op);
}

// A `javascript:` URL whose script a task is to run: its navigation's number, the realm of the document that began it, whether a
// frame's `src` did, and where the script that did was, for the violations it is found to be.
pub(crate) struct Queued {
    navigation: u64,
    url: String,
    source: i32,
    framed: bool,
    place: Option<crate::csp::Place>,
}

// Realm `cid`'s navigable's navigation to the `javascript:` URL `url` begun, a top-level document's and a frame's alike: the
// one under way goes on, and none run where one is planned after it (session_history.rs `begin_javascript`), nor
// where another's form plans to navigate its frame, which begins before this task and ends it (HTML "plan to navigate";
// Chrome and Firefox run no script: whatwg/html#12120), nor of a navigable traversing, which HTML "navigate" ignores it
// for. What may keep it from running is asked as its task runs, `source_op` — but of one a frame whose document is to be
// built still holds (`hold_javascript`), asked now. `source` the realm of the document that began it, `framed` whether its
// container's `src` did.
// None where the bindings' steps were terminated.
pub(crate) fn run(scope: &mut v8::PinScope<'_, '_>, cid: i32, url: &str, source: i32, framed: bool) -> Option<()> {
    let arena = realm(scope, cid);
    let container = arena.live_container(cid);
    if container.is_some_and(|c| arena.frame_navigations.submission_planned(c)) || arena.navigation_plan.traversal_planned() || traversing_of(arena, cid) {
        return Some(());
    }
    if let Some(c) = container.filter(|&c| arena.holds_javascript(c)) {
        if let Some(url) = runs(scope, cid, url, source, container.filter(|_| framed)) {
            realm(scope, cid).hold_javascript(c, &url);
        }
        return Some(());
    }
    arena.let_lazy_frame_go(cid);
    let navigation = begin_javascript_of(arena, cid);
    if let Some(state) = container.and_then(|_| arena.realm_state_mut(cid)) {
        state.javascript_due += 1;
    }
    let policed = [cid, source].into_iter().any(|r| arena.realm_state(r).is_some_and(|s| !s.csp.is_empty()));
    let place = if policed { crate::csp::running_place(scope, source) } else { None };
    if let Some(state) = realm(scope, cid).realm_state_mut(cid) {
        state.javascript_queued.push(Queued { navigation, url: url.to_owned(), source, framed, place });
    }
    let args = [v8::Number::new(scope, navigation as f64).into(), v8::Boolean::new(scope, container.is_some()).into()];
    call_host_step(scope, "queueJavascriptURL", &args).map(drop)
}
// The `javascript:` URL realm `cid`'s document runs of the one, `url`, that realm `source`'s navigated it to: none where the
// Content Security Policy of that document blocks it (`allowed`), its container `container`'s where a frame's `src` began it,
// nor where that of the document it is run in does, asked after — over the text, which asks the first alone
// (whatwg/html#4651), Chrome 159 and Firefox 162 — nor, all of it asked, in a document sandboxed against scripts, where
// scripting is disabled. (…a source document gone since asks nothing)
fn runs(scope: &mut v8::PinScope<'_, '_>, cid: i32, url: &str, source: i32, container: Option<NodeId>) -> Option<String> {
    let url = if realm(scope, cid).is_dropped(source) { url.to_owned() } else { allowed(scope, source, url, container, false)? };
    if source != cid && inline_blocked(scope, cid, &url, None) {
        return None;
    }
    (!realm(scope, cid).sandboxed(cid, crate::sandbox::SCRIPTS)).then_some(url)
}
// The `javascript:` URL a navigation realm `source` begins to `url` goes to, past its CSP list ("should navigation request
// of type be blocked", CSP §4.2.4): `url`, or what its default Trusted Types policy makes of it (trusted_types.rs
// `navigation_url`, `parsed` whether it is a frame's its parser made) — none where that blocks it, or its inline behavior's
// check does.
pub(crate) fn allowed(scope: &mut v8::PinScope<'_, '_>, source: i32, url: &str, container: Option<NodeId>, parsed: bool) -> Option<String> {
    let url = crate::trusted_types::navigation_url(scope, source, url, parsed)?;
    (!inline_blocked(scope, source, &url, container)).then_some(url)
}
// Whether realm `source`'s CSP list blocks the `javascript:` URL `url`'s script: its inline behavior's
// check, a navigation's (step 3), its violation reported — at the navigable's container `container`, where it
// is a frame's (Chrome; WPT `securitypolicyviolation/script-sample.html`), else at the document.
fn inline_blocked(scope: &mut v8::PinScope<'_, '_>, source: i32, url: &str, container: Option<NodeId>) -> bool {
    let arena = realm(scope, source);
    if arena.csp.is_empty() {
        return false;
    }
    let blocked = arena.csp.inline_blocked(container, crate::csp::InlineType::Navigation, None, false, url);
    crate::csp::flush(scope, source);
    blocked
}
// …the navigation container `container`'s navigable was under let go of, its document's own load asked about again.
fn cancel(scope: &mut v8::PinScope<'_, '_>, container: NodeId) -> Option<()> {
    crate::frame_navigation::cancel_location(&mut dom(scope).arena, container);
    let container = node_value(scope, Some(container));
    call_host_step(scope, "frameNavigationFinalized", &[container]).map(drop)
}
// __dom.runJavascriptURL(url, source, framed): the calling realm's navigable navigated to it by realm `source`'s document — a
// `window.open`'s opener's — or, `framed`, by its container's `src` (`run`).
fn run_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let url = args.get(0).to_rust_string_lossy(scope);
    let cid = realm_id(scope);
    let source = args.get(1).int32_value(scope).unwrap_or(cid);
    let framed = args.get(2).is_true();
    run(scope, cid, &url, source, framed);
}
// __dom.frameJavascriptURL(containerNid, realm, src) -> HTML "navigate" of container `containerNid`'s navigable, whose document
// is realm `realm`'s, to `src` where that is a `javascript:` URL — no new document, the URL evaluated in that one: the URL
// for that realm to run (`runJavascriptURL`), or null where it is not of this document's origin, the navigation ignored;
// undefined for any other URL. (A
// frame with no document yet, `realm` null, answers whether it is one, `true`: its initial about:blank document is built to
// run it in, dom-nodes.js `renavigateFrame`.)
fn frame_url_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let src = args.get(2).to_rust_string_lossy(scope);
    let Some(doc) = crate::dom::node_document(scope, container) else { return };
    let Some(url) = dom(scope).arena.parse_document_url(doc, &src).filter(|url| url.protocol() == "javascript:") else { return };
    let Some(target) = args.get(1).int32_value(scope).filter(|_| args.get(1).is_number()) else { return rv.set_bool(true) };
    let cid = realm_id(scope);
    rv.set_null();
    if realm(scope, cid).navigation_verdict(cid, target, url.href(), false) == "navigate" {
        rv.set(crate::subresource_obtain::text(scope, url.href()));
    }
}

// __dom.javascriptURLSource(navigation) -> the script its task runs (`javascript_url_source`), or undefined for none: the
// navigation ended (HTML: "if targetNavigable's ongoing navigation is no longer navigationId, then return"; session_history.rs
// `begin_javascript`), or its document kept from running it — asked now, of the policies as they are
// by then (HTML "navigate to a javascript: URL" step 5: `runs`).
fn source_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let navigation = args.get(0).number_value(scope).map_or(0, |n| n as u64);
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let Some(queued) = arena.realm_state_mut(cid).and_then(|s| {
        let at = s.javascript_queued.iter().position(|q| q.navigation == navigation)?;
        Some(s.javascript_queued.remove(at))
    }) else {
        return;
    };
    if !javascript_due_of(arena, cid, navigation) {
        return;
    }
    let frame = arena.live_container(cid);
    let container = frame.filter(|_| queued.framed);
    let asking = |scope: &mut v8::PinScope<'_, '_>, place: Option<crate::csp::Place>| {
        for r in [cid, queued.source] {
            if !realm(scope, cid).is_dropped(r) {
                crate::csp::asked_from(realm(scope, r), place.clone());
            }
        }
    };
    asking(scope, queued.place.clone());
    let url = runs(scope, cid, &queued.url, queued.source, container);
    asking(scope, None);
    if let Some(url) = url {
        rv.set(crate::subresource_obtain::text(scope, &crate::url_ops::javascript_url_source(&url)));
    }
}
// __dom.javascriptURLDone(realm) -> the container of the frame whose document is realm `realm`'s, its document's load delayed
// no more by one `javascript:` URL the frame was navigated to — run, and the document it made navigated to, if any
// (`frameNavigationFinalized`) — or null where it has none by now.
fn done_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(cid) = args.get(0).int32_value(scope) else { return };
    let arena = &mut dom(scope).arena;
    if let Some(state) = arena.realm_state_mut(cid) {
        state.javascript_due = state.javascript_due.saturating_sub(1);
    }
    // (…but by the document its script opened, till that is loaded: Chrome, Firefox)
    if let Some(doc) = arena.realm_document(cid) {
        crate::document_lifecycle::hold_opened_load(arena, cid, doc);
    }
    let container = arena.live_container(cid);
    rv.set(node_value(scope, container));
}
// __dom.javascriptMarkup(result, navigation) -> the markup the completion value of the script of the navigation `navigation`
// (0: one a frame was made at) makes a document of, or null: for anything but a string, and where the script planned a
// navigation of its own, which outranks it (navigation_plan.rs `navigation_planned`): a form it submitted, Chrome and
// Firefox navigating to the form's response (jsurl-form-submit). A submission of a frame's it routed to another navigable
// is taken out of its document's plan first, which the document made in its place does not have (frame_navigation.rs
// `hold_planned_of`).
fn markup_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let navigation = args.get(1).number_value(scope).map_or(0, |n| n as u64);
    let cid = realm_id(scope);
    let arena = &mut dom(scope).arena;
    if !args.get(0).is_string() || crate::navigation_plan::navigation_planned(arena, cid, navigation) {
        return;
    }
    if arena.top_level_realm(cid) != cid {
        crate::frame_navigation::FrameNavigations::hold_planned_of(arena, cid);
    }
    rv.set(args.get(0));
}
// __dom.javascriptDocument(markup, navigation) -> a top-level document's replacement planned for the host, undefined — or a
// frame's the container to replace it through and the number of the navigation it is from now on, ending the one under way
// (`cancel`); null where it has none now, its frame removed by the script, its script began another, or the document of one
// before it is to come still.
fn document_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let navigation = args.get(1).number_value(scope).map_or(0, |n| n as u64);
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    if arena.top_level_realm(cid) == cid {
        let markup = args.get(0).to_rust_string_lossy(scope);
        return crate::navigation_plan::plan_javascript_document(realm(scope, cid), cid, navigation, markup);
    }
    rv.set_null();
    let Some(container) = arena.live_container(cid).filter(|&c| arena.frame_realm(c) == Some(cid)) else { return };
    if !javascript_due_of(arena, cid, navigation) || crate::frame_navigation::carries_document(arena, container) {
        return;
    }
    let Some(navigation) = begin_javascript_document_of(arena, cid) else { return };
    if cancel(scope, container).is_none() {
        take_javascript_document_of(realm(scope, cid), cid, navigation);
        return;
    }
    let items = [node_value(scope, Some(container)), v8::Number::new(scope, navigation as f64).into()];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.javascriptFrameDocument(realm, navigation, markup) -> the container whose navigable's document, realm `realm`'s, is
// replaced now by one of that markup at its URL, carried as its navigation's content — unless a navigation of it began since
// that one, `navigation`, or its frame went: null. It keeps the policy container of the document the URL was evaluated in —
// its referrer policy, its CSP list (HTML "evaluate a javascript: URL").
fn frame_document_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(target) = args.get(0).int32_value(scope) else { return };
    let navigation = args.get(1).number_value(scope).map_or(0, |n| n as u64);
    let markup = args.get(2).to_rust_string_lossy(scope);
    let arena = &mut dom(scope).arena;
    let Some(container) = arena.live_container(target).filter(|&c| arena.frame_realm(c) == Some(target)) else { return };
    if !take_javascript_document_of(arena, target, navigation) {
        return;
    }
    crate::session_history::navigation_api::document_replaced(arena, target);
    let policies = crate::referrer::policy_container(arena, target);
    let url = arena.enter(target).location.href().to_owned();
    crate::frame_navigation::carry_document(arena, container, &url, markup, policies);
    rv.set(node_value(scope, Some(container)));
}

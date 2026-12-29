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

// Realm `cid`'s navigable's navigation to the `javascript:` URL `url` begun, a top-level document's and a frame's alike: the
// one under way goes on, and none run where one is planned after it (session_history.rs `begin_javascript`), nor
// where another's form plans to navigate its frame, which begins before this task and ends it (HTML "plan to navigate";
// Chrome and Firefox run no script: whatwg/html#12120), nor of a navigable traversing, which HTML "navigate" ignores it
// for. Nothing in a document sandboxed against scripts, where scripting is disabled — nor where the Content Security
// Policy of the document that began it, realm `source`'s, blocks it (§4.2.4 "should navigation request of type be
// blocked", its violation reported; None for one a frame's `src` began, whose container's document `frame_url_op` asked), nor
// where that of the document it is run in does, asked after: over the text, which asks the first alone (whatwg/html#4651),
// Chrome 159 and Firefox 162.
// None where the bindings' steps were terminated.
pub(crate) fn run(scope: &mut v8::PinScope<'_, '_>, cid: i32, url: &str, source: Option<i32>) -> Option<()> {
    // (…the policy asked first: HTML "navigate to a javascript: URL" step 4, before the evaluation finds scripting
    // disabled)
    if source.is_some_and(|source| blocked(scope, source, url, None)) || realm(scope, cid).sandboxed(cid, crate::sandbox::SCRIPTS) {
        return Some(());
    }
    let arena = realm(scope, cid);
    let container = arena.live_container(cid);
    if container.is_some_and(|c| arena.frame_navigations.submission_planned(c)) || arena.navigation_plan.traversal_planned() || traversing_of(arena, cid) {
        return Some(());
    }
    if container.is_some_and(|c| arena.hold_javascript(c, url)) {
        return Some(());
    }
    if source != Some(cid) && blocked(scope, cid, url, None) {
        return Some(());
    }
    let arena = realm(scope, cid);
    arena.let_lazy_frame_go(cid);
    let navigation = begin_javascript_of(arena, cid);
    if let Some(state) = container.and_then(|_| arena.realm_state_mut(cid)) {
        state.javascript_due += 1;
    }
    let args = [v8::String::new(scope, url)?.into(), v8::Number::new(scope, navigation as f64).into(), v8::Boolean::new(scope, container.is_some()).into()];
    call_host_step(scope, "queueJavascriptURL", &args).map(drop)
}
// Whether realm `source`'s CSP list blocks a navigation it begins to the `javascript:` URL `url`: its inline behavior's
// check, a navigation's (CSP §4.2.4 step 3), its violation reported — at the navigable's container `container`, where it
// is a frame's (Chrome; WPT `securitypolicyviolation/script-sample.html`), else at the document.
pub(crate) fn blocked(scope: &mut v8::PinScope<'_, '_>, source: i32, url: &str, container: Option<NodeId>) -> bool {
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
// __dom.runJavascriptURL(url[, source]): the calling realm's navigable navigated to it by realm `source`'s document — a
// `window.open`'s opener's — or by its container's, which `frameJavascriptURL` asked about (`run`).
fn run_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let url = args.get(0).to_rust_string_lossy(scope);
    let cid = realm_id(scope);
    let source = if args.get(1).is_int32() { args.get(1).int32_value(scope) } else { None };
    run(scope, cid, &url, source);
}
// __dom.frameJavascriptURL(containerNid, realm, src) -> HTML "navigate" of container `containerNid`'s navigable, whose document
// is realm `realm`'s, to `src` where that is a `javascript:` URL — no new document, the URL evaluated in that one: the URL
// for that realm to run (`runJavascriptURL`), or null where it is not of this document's origin, or the Content Security
// Policy of the container's document blocks it (`blocked`), the navigation ignored; undefined for any other URL. (A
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
    // (…its policy asked of a navigation of a same-origin target alone: HTML "navigate to a javascript: URL" steps 3-4)
    let source = dom(scope).arena.get(doc).map_or(cid, |n| n.realm);
    if realm(scope, cid).navigation_verdict(cid, target, url.href(), false) == "navigate" && !blocked(scope, source, url.href(), Some(container)) {
        rv.set(crate::subresource_obtain::text(scope, url.href()));
    }
}

// __dom.javascriptURLSource(url, navigation) -> the script its task runs (`javascript_url_source`), or undefined for none: the
// document sandboxed against scripts since, or its navigation, `navigation`, ended (HTML: "if targetNavigable's ongoing
// navigation is no longer navigationId, then return"; session_history.rs `begin_javascript`).
fn source_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let url = args.get(0).to_rust_string_lossy(scope);
    let navigation = args.get(1).number_value(scope).map_or(0, |n| n as u64);
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    if javascript_due_of(arena, cid, navigation) && !arena.sandboxed(cid, crate::sandbox::SCRIPTS) {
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

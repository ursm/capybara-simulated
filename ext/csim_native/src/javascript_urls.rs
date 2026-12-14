// A `javascript:` URL's navigation (HTML "navigate to a javascript: URL", "evaluate a javascript: URL"): its script run in the
// document it navigates on a queued task — a top-level Script, its declarations the global's — and a STRING completion
// value the markup of the document that replaces it, at its URL (the response's URL is the active document's); any other
// replaces none, the document staying. A top-level document's is replaced by the host, as the task has ended
// (navigation_plan.rs `plan_javascript_document`, browser.rb `commit_javascript_document`); a frame's through its container,
// on a task of that one's realm. What runs the script, and the tasks, are the bindings' (url-parse.js `queueJavascriptURL`).

use crate::dom::{call_host_step, dom, node_value, realm, realm_id, register, NodeId};
use crate::session_history::navigation_ongoing_of;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    register(scope, ns, "runJavascriptURL", run_op, context_id);
    register(scope, ns, "frameJavascriptURL", frame_url_op, context_id);
    register(scope, ns, "javascriptURLSource", source_op, context_id);
    register(scope, ns, "javascriptMarkup", markup_op, context_id);
    register(scope, ns, "javascriptDocument", document_op, context_id);
    register(scope, ns, "javascriptFrameDocument", frame_document_op, context_id);
}

// Realm `cid`'s navigable's navigation to the `javascript:` URL `url` begun — its ongoing one from now on, a top-level
// document's and a frame's alike: the one planned before it ended (a frame's, its container's to plan, let go there:
// frame_navigation.rs `cancel_location`), none run where one is planned after it (navigation_plan.rs `plan_javascript`), nor
// where another's form plans to navigate its frame, which begins before this task and ends it (HTML "plan to navigate";
// Chrome and Firefox run no script: whatwg/html#12120). Nothing in a document sandboxed against scripts, where scripting is
// disabled. None where the bindings' steps were terminated.
pub(crate) fn run(scope: &mut v8::PinScope<'_, '_>, cid: i32, url: &str) -> Option<()> {
    let arena = realm(scope, cid);
    if arena.sandboxed(cid, crate::sandbox::SCRIPTS) {
        return Some(());
    }
    let container = arena.live_container(cid);
    if let Some(container) = container {
        if arena.frame_navigations.submission_planned(container) {
            return Some(());
        }
        cancel(scope, container)?;
    }
    let Some(navigation) = crate::navigation_plan::plan_javascript(realm(scope, cid), cid) else { return Some(()) };
    let args = [v8::String::new(scope, url)?.into(), v8::Number::new(scope, navigation as f64).into(), v8::Boolean::new(scope, container.is_some()).into()];
    call_host_step(scope, "queueJavascriptURL", &args).map(drop)
}
// …the navigation container `container`'s navigable was under let go of, its document's own load asked about again.
fn cancel(scope: &mut v8::PinScope<'_, '_>, container: NodeId) -> Option<()> {
    crate::frame_navigation::cancel_location(&mut dom(scope).arena, container);
    let container = node_value(scope, Some(container));
    call_host_step(scope, "frameNavigationFinalized", &[container]).map(drop)
}
// __dom.runJavascriptURL(url): the calling realm's navigable navigated to it (`run`).
fn run_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let url = args.get(0).to_rust_string_lossy(scope);
    let cid = realm_id(scope, &args);
    run(scope, cid, &url);
}
// __dom.frameJavascriptURL(containerNid, realm, src) -> HTML "navigate" of container `containerNid`'s navigable, whose document
// is realm `realm`'s, to `src` where that is a `javascript:` URL — no new document, the URL evaluated in that one: the URL
// for that realm to run (`runJavascriptURL`), or null where it is not of this document's origin, the navigation ignored;
// undefined for any other URL. It is the ongoing one from here, whatever comes of its URL: the one under way ended. (A
// frame with no document yet builds its initial about:blank one to run it in: bridge.entry.js `frameWindow`.)
fn frame_url_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(container), Some(target)) = (crate::dom::nid_arg(scope, &args, 0), args.get(1).int32_value(scope)) else { return };
    let src = args.get(2).to_rust_string_lossy(scope);
    let Some(doc) = crate::dom::node_document(scope, container) else { return };
    let Some(url) = dom(scope).arena.parse_document_url(doc, &src).filter(|url| url.protocol() == "javascript:") else { return };
    if cancel(scope, container).is_none() {
        return;
    }
    let cid = realm_id(scope, &args);
    rv.set_null();
    if realm(scope, cid).navigation_verdict(cid, target, url.href(), false) == "navigate" {
        rv.set(crate::subresource_obtain::text(scope, url.href()));
    }
}

// __dom.javascriptURLSource(url, navigation) -> the script its task runs (`javascript_url_source`), or undefined for none: the
// document sandboxed against scripts since, or its navigation, `navigation`, the navigable's ongoing one no more ("if
// targetNavigable's ongoing navigation is no longer navigationId, then return").
fn source_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let url = args.get(0).to_rust_string_lossy(scope);
    let navigation = args.get(1).number_value(scope).map_or(0, |n| n as u64);
    let cid = realm_id(scope, &args);
    let arena = realm(scope, cid);
    if navigation_ongoing_of(arena, cid, navigation) && !arena.sandboxed(cid, crate::sandbox::SCRIPTS) {
        rv.set(crate::subresource_obtain::text(scope, &crate::url_ops::javascript_url_source(&url)));
    }
}
// __dom.javascriptMarkup(result) -> the markup the script's completion value makes a document of, or null: for anything but a
// string, and where the script planned a navigation of its own, which outranks it (navigation_plan.rs `navigation_planned`):
// a form it submitted, Chrome and Firefox navigating to the form's response (jsurl-form-submit). A submission of a frame's
// it routed to another navigable is taken out of its document's plan first, which the document made in its place does not
// have (frame_navigation.rs `hold_planned_of`).
fn markup_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let cid = realm_id(scope, &args);
    let arena = &mut dom(scope).arena;
    if !args.get(0).is_string() || crate::navigation_plan::navigation_planned(arena, cid) {
        return;
    }
    if arena.top_level_realm(cid) != cid {
        crate::frame_navigation::FrameNavigations::hold_planned_of(arena, cid);
    }
    rv.set(args.get(0));
}
// __dom.javascriptDocument(markup) -> a top-level document's replacement planned for the host, undefined — or a frame's the
// container to replace it through, null where it has none now: its frame removed by the script.
fn document_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope, &args);
    let arena = realm(scope, cid);
    if arena.top_level_realm(cid) == cid {
        let markup = args.get(0).to_rust_string_lossy(scope);
        return crate::navigation_plan::plan_javascript_document(realm(scope, cid), cid, markup);
    }
    let container = arena.live_container(cid).filter(|&c| arena.frame_realm(c) == Some(cid));
    rv.set(node_value(scope, container));
}
// __dom.javascriptFrameDocument(realm, navigation, markup) -> the container whose navigable's document, realm `realm`'s, is
// replaced now by one of that markup at its URL, carried as its navigation's content — unless a navigation of it began since the
// URL's, `navigation`, or its frame went: null. It keeps the policy container of the document the URL was evaluated in —
// its referrer policy, its CSP list (HTML "evaluate a javascript: URL").
fn frame_document_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(target) = args.get(0).int32_value(scope) else { return };
    let navigation = args.get(1).number_value(scope).map_or(0, |n| n as u64);
    let markup = args.get(2).to_rust_string_lossy(scope);
    let arena = &mut dom(scope).arena;
    let Some(container) = arena.live_container(target).filter(|&c| arena.frame_realm(c) == Some(target)) else { return };
    if !navigation_ongoing_of(arena, target, navigation) {
        return;
    }
    let policies = crate::referrer::policy_container(arena, target);
    let url = arena.enter(target).location.href().to_owned();
    crate::frame_navigation::carry_document(arena, container, &url, markup, policies);
    rv.set(node_value(scope, Some(container)));
}

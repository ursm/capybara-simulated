// A document's navigation by a Location, `window.open`, a hyperlink or a declarative refresh (HTML "Location-object
// navigate", "navigate"): the URL it goes to, whether the document that begins it may make it, and what it comes to — a
// `javascript:` URL's script (javascript_urls.rs), a fragment navigated to at once, or a navigation planned for the host (navigation_plan.rs a
// top-level document's, frame_navigation.rs a frame's), which takes it at the event loop's navigation turn.
//
// Each op runs in the realm whose document is navigated, and goes on there by the bindings' steps of it (`call_host_step`:
// the document updated for its history step, the turn queued) — but `locationNavigation`, which runs in
// the realm whose Location a script used, whose exceptions are that realm's.

use crate::clone::throw_named;
use crate::dom::{call_host_step, dom, node_value, realm, realm_id, register, NodeId};
use crate::frame_navigation::Content;
use crate::navigables::realm_arg;
use crate::session_history::navigation_api::{fire, Firing};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "locationNavigation", location_navigation_op);
    register(scope, ns, "locationPartNavigation", location_part_navigation_op);
    register(scope, ns, "navigateLocation", navigate_location_op);
    register(scope, ns, "navigateFrom", navigate_from_op);
    register(scope, ns, "navigateByOpen", navigate_by_open_op);
    register(scope, ns, "navigateToFragment", navigate_to_fragment_op);
    register(scope, ns, "reloadDocument", reload_document_op);
    register(scope, ns, "replacesEntry", replaces_entry_op);
    register(scope, ns, "navigationNavigate", navigation_navigate_op);
    register(scope, ns, "askOfPlanned", ask_of_planned_op);
    register(scope, ns, "askOfPagePlan", ask_of_page_plan);
    register(scope, ns, "abortForNavigation", abort_for_navigation_op);
}

// The document of the entry settings object — that of the script that called a Location's member, whichever window's it
// is (navigables.rs `entry_realm`): an event listener's, a script's the host runs — an opener's `w.location.href = 'x'`
// resolved against the opener — a timer's callback's — else, where none is known or it is gone, realm `cid`'s.
fn entry_document(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Option<crate::dom::NodeId> {
    let entry = crate::navigables::entry_realm(scope, cid);
    let arena = &dom(scope).arena;
    entry.filter(|&r| !arena.is_dropped(r)).and_then(|r| arena.realm_document(r)).or_else(|| arena.realm_document(cid))
}

// The navigation of realm `target`'s document to `url` by the script whose incumbent realm is `initiator` ("Location-object
// navigate"'s source document), as `[url, initiatorRealm]`: none for a script whose document is no longer fully active — its
// frame removed, its realm navigated away and dropped (Chrome, whose `Location::SetLocation` returns where the incumbent
// window has no frame, and Firefox for a removed frame; HTML is silent) — nor for a `javascript:` URL across origins, and a
// SecurityError where it may not navigate that window (`navigation_verdict`: its sandboxing, or its origin, of a frame
// or of the page above it). `words` the member's.
fn allowed_navigation<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    target: i32,
    url: &str,
    words: &str,
    initiator: Option<i32>,
) -> Option<v8::Local<'s, v8::Array>> {
    let initiator = initiator?;
    match realm(scope, target).navigation_verdict(initiator, target, url, true) {
        "refused" => {
            let message = format!("Failed to {words} on 'Location': The current window does not have permission to navigate the target frame to '{url}'.");
            throw_named(scope, "SecurityError", &message);
            None
        }
        "navigate" => {
            let items = [v8::String::new(scope, url)?.into(), v8::Integer::new(scope, initiator).into()];
            Some(v8::Array::new_with_elements(scope, &items))
        }
        _ => None,
    }
}

// Whether a Location of realm `cid` has a relevant Document (HTML §7.2.4): its window's browsing context's active document,
// none where that context is gone (navigables.rs `browsing_context_gone`: a removed frame's window held on to, a closed
// pop-up's) — whose every navigation is a no-op, before its URL is parsed (the `href` setter's, `assign()`'s and
// `replace()`'s step 1).
fn has_relevant_document(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> bool {
    let arena = &dom(scope).arena;
    !arena.is_dropped(cid) && !arena.browsing_context_gone(cid)
}

// __dom.locationNavigation(targetRealm, input, words, incumbentRealm) -> `[url, initiatorRealm]` of the navigation a write of
// `href`, `assign()` or `replace()` of realm `targetRealm`'s Location makes (`allowed_navigation`), or undefined for none:
// none at all where it has no relevant Document, else `input` encoding-parsed relative to the ENTRY settings object, a
// failure a SyntaxError, so a malformed URL never reaches the navigation.
fn location_navigation_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let Some(target) = realm_arg(scope, args.get(0)).filter(|&target| has_relevant_document(scope, target)) else { return };
    let input = crate::url_ops::usv(scope, args.get(1));
    let words = args.get(2).to_rust_string_lossy(scope);
    let doc = entry_document(scope, cid);
    let Some(url) = doc.and_then(|doc| dom(scope).arena.parse_document_url(doc, &input)) else {
        return throw_named(scope, "SyntaxError", &format!("Failed to {words} on 'Location': '{input}' is not a valid URL."));
    };
    let initiator = realm_arg(scope, args.get(3));
    if let Some(navigation) = allowed_navigation(scope, target, url.href(), &words, initiator) {
        rv.set(navigation.into());
    }
}
// __dom.locationPartNavigation(part, value, incumbentRealm) -> the same of a write of the calling realm's Location's other
// members: none where it has no relevant Document, else the URL the part's setter makes of its document's (url_ops.rs
// `location_set`), in the document's encoding — none where it navigates nowhere, a SyntaxError for a protocol that is none.
fn location_part_navigation_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    if !has_relevant_document(scope, cid) {
        return;
    }
    let part = args.get(0).to_rust_string_lossy(scope);
    let value = crate::url_ops::usv(scope, args.get(1));
    let words = format!("set the '{part}' property");
    let arena = realm(scope, cid);
    let here = arena.location.href().to_owned();
    let encoding = arena.realm_document(cid).map(|doc| arena.document_encoding(doc).to_owned());
    let url = match crate::url_ops::location_set(&here, &part, &value, encoding.as_deref()) {
        Ok(Some(url)) => url,
        Ok(None) => return,
        Err(()) => return throw_named(scope, "SyntaxError", &format!("Failed to {words} on 'Location': '{value}' is an invalid {part}.")),
    };
    let initiator = realm_arg(scope, args.get(2));
    if let Some(navigation) = allowed_navigation(scope, cid, &url, &words, initiator) {
        rv.set(navigation.into());
    }
}

// A navigation's history handling (HTML "navigate", `historyHandling`): `Auto` replaces the entry of a document at that URL
// already (navigables.rs `replaces_entry`) and pushes one after any other, `Push` a script's asked for by name
// (`navigation.navigate(url, {history: 'push'})`).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Handling {
    Auto,
    Push,
    Replace,
}
impl Handling {
    fn replacing(replace: bool) -> Self {
        if replace { Handling::Replace } else { Handling::Auto }
    }
}

// A navigation as it begins: to `url`, an absolute one, its history handling; the realm of
// the document that begins it; the referrer policy a link's `rel` / `referrerpolicy` sets, '' its document's; and whether
// that document's window had transient activation as it began — HTML's source snapshot params', which its request's
// user-activation (`Sec-Fetch-User`) is of.
struct Begun {
    url: String,
    handling: Handling,
    // (…none for the document's own declarative refresh: its Referer the document's as the request is made)
    initiator: Option<i32>,
    policy: String,
    activated: bool,
    // (…whether its document is asked if it may be unloaded as it begins, a script's member called — not a hyperlink's nor a
    // declarative refresh's, which the host asks as it takes them: `may_unload`)
    asks: bool,
}

// HTML "check if unloading is canceled" of realm `cid`'s document and its descendants', as a script navigates it: before
// the setter or the method returns, in Chrome 159 and Firefox 162 alike, where HTML "navigate" has it in parallel. (…a
// form's submission, a refresh and a traversal both ask later, in tasks of their own; a hyperlink's Chrome at once and
// Firefox later, so the text's way: measured 2026-12-27.) Whether the navigation goes on: not where the user declined to
// unload the document — nothing of it told the Navigation API, the text's way and Firefox's (Chrome rejects the navigation's
// promises), and the navigation under way going on — nor where a handler removed its frame. None where the bindings' steps
// were terminated.
fn may_unload(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Option<bool> {
    let document = v8::Integer::new(scope, cid).into();
    let goes_on = call_host_step(scope, "askToUnload", &[document])?.is_true();
    Some(goes_on && realm(scope, cid).navigables.fully_active(cid))
}
// …asked for a navigation its navigable is on to that it is yet to be asked of, a hyperlink's or a refresh's, before another
// begins, or `stop()` ends it: each asks, and the first ahead of what the next does (Chrome 159 and Firefox 162, 2026-12-28) — let
// go where the user declined.
pub(crate) fn ask_of_planned(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Option<()> {
    if let Some(planned) = crate::navigation_plan::asks_now(&mut dom(scope).arena, cid) {
        if !may_unload(scope, cid)? {
            crate::navigation_plan::declined(&mut dom(scope).arena, cid, planned);
        }
    }
    Some(())
}
// __dom.askOfPlanned(realm): `ask_of_planned` of realm `realm`'s document.
fn ask_of_planned_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if let Some(cid) = args.get(0).int32_value(scope) {
        ask_of_planned(scope, cid);
    }
}
// __dom.askOfPagePlan(): `ask_of_planned` of the calling realm's document, the page's, where a hyperlink or a form's submission
// is to navigate it, after the frames whose navigations were planned before that.
fn ask_of_page_plan(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let page = realm_id(scope);
    let arena = realm(scope, page);
    let Some(planned) = arena.navigation_plan.unasked_plan() else { return };
    let frames: Vec<i32> = arena.frame_navigations.unasked_before(planned).into_iter().filter_map(|c| arena.frame_realm(c)).collect();
    for cid in frames {
        if ask_of_planned(scope, cid).is_none() {
            return;
        }
    }
    if realm(scope, page).unloading(page) {
        return;
    }
    match realm(scope, page).navigation_plan.asks_submission_now() {
        Some(planned) if may_unload(scope, page) == Some(false) => crate::navigation_plan::declined(&mut dom(scope).arena, page, planned),
        Some(_) => {}
        None => drop(ask_of_planned(scope, page)),
    }
}

// The document of realm `cid`, which a navigation planned of its navigable aborted (frame_navigation.rs `abort_document`), left
// `complete`, firing its `readystatechange`, before the setter or the method that navigates it returns: Chrome 159 and
// Firefox 162. None where the bindings' steps were terminated.
pub(crate) fn finish_aborted(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Option<()> {
    let arena = realm(scope, cid);
    let aborted = arena.realm_document(cid).is_some_and(|doc| {
        let lc = arena.document_states.lifecycle(doc);
        lc.is_load_aborted() && lc.ready != crate::document_lifecycle::READY_COMPLETE
    });
    if aborted {
        call_host_step(scope, "documentAborted", &[])?;
    }
    Some(())
}
// __dom.abortForNavigation() — the calling realm's document, which a navigation its container's attributes began replaces,
// aborted before the write of the attribute returns, as one a script of its own begins aborts it (Chrome 159 and
// Firefox 162) -> whether its container's document's load is to come now, ahead of the navigation (`let_container_load`).
fn abort_for_navigation_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    crate::frame_navigation::abort_document(arena, cid);
    rv.set_bool(arena.let_container_load(cid));
    // (…that navigation going on, though a `readystatechange` listener stops the document or opens it, but where it began
    // another: Chrome 159 and Firefox 162)
    let ongoing = crate::session_history::ongoing_navigation_of(arena, cid);
    let _ = finish_aborted(scope, cid);
    let arena = realm(scope, cid);
    if let Some(id) = ongoing.filter(|_| !arena.navigation_planned(cid)) {
        crate::session_history::resume_navigation_of(arena, cid, id);
    }
}

// HTML "navigate" for realm `cid`'s document: none of one not fully active — its frame navigated away or removed, a script
// of its still running: its Location's relevant Document is null, which navigates nothing — nor of one being unloaded, or
// asked whether it may be: ignored while its unload counter is above 0, the one unloading it the one that wins — but the
// page's as it hides (navigation_plan.rs `plan_hidden`).
// None where the bindings' steps were terminated.
fn navigate(scope: &mut v8::PinScope<'_, '_>, cid: i32, begun: Begun) -> Option<()> {
    let arena = realm(scope, cid);
    if !arena.navigables.fully_active(cid) {
        return Some(());
    }
    if arena.unloading(cid) {
        crate::navigation_plan::plan_hidden(scope, cid, begun.initiator.unwrap_or(cid), begun.url, begun.handling == Handling::Replace, &begun.policy, begun.activated);
        return Some(());
    }
    if begun.url.starts_with("javascript:") {
        return crate::javascript_urls::run(scope, cid, &begun.url, begun.initiator.unwrap_or(cid), false);
    }
    let initiator = begun.initiator.unwrap_or(cid);
    if realm(scope, cid).local_file_refused(initiator, &begun.url) {
        return Some(());
    }
    if fragment(scope, cid, &begun.url, begun.handling, initiator)? {
        return Some(());
    }
    // (…which may take the document it navigates, or the one that navigates it, away)
    ask_of_planned(scope, cid)?;
    if [cid, initiator].iter().any(|&r| !realm(scope, cid).navigables.fully_active(r)) {
        return Some(());
    }
    let arena = realm(scope, cid);
    let (in_place, replace) = match begun.handling {
        Handling::Auto => (arena.navigates_in_place(Some(initiator), cid, &begun.url), arena.replaces_entry(Some(initiator), cid, &begun.url)),
        handling => (handling == Handling::Replace, handling == Handling::Replace),
    };
    // (…a declarative refresh to the document's own URL a reload to it: Chrome 159 and Firefox 162, HTML's a `replace`)
    let refreshed = begun.initiator.is_none() && replace && realm(scope, cid).location.href() == begun.url;
    let kind = if refreshed { "reload" } else if in_place { "replace" } else { "push" };
    // (…what the navigation takes of the document that begins it — the Referer it sends, its policy container, a `blob:` URL's
    // blob — taken ahead of the listeners it is told to and asked by, which may change its policy and revoke the blob: Chrome
    // 159, Firefox 162. A frame's blob its container's to carry: `carry_blob`)
    let arena = realm(scope, cid);
    let framed = arena.top_level_realm(cid) != cid;
    let (source, policy) = crate::referrer::navigation_referrer(arena, initiator, &begun.policy);
    let policies = crate::referrer::policy_container(arena, initiator);
    let blob = if framed { None } else { crate::blob_urls::navigation_blob(scope, &begun.url) };
    let carried = if framed { carry_blob(scope, cid, &begun.url, initiator)? } else { None };
    // (…its `navigation` told, and its document asked, but by a navigable traversing, which ignores it — or, the traversal
    // coming to nothing, takes it then: the host asks as it does)
    let traversing = crate::navigation_plan::traversal_begun(realm(scope, cid), cid);
    let prompted = begun.asks && !traversing;
    let goes_on = (traversing || fire(scope, cid, Firing { kind, url: &begun.url, same_document: false, initiator, download: None })?)
        && (!prompted || may_unload(scope, cid)?);
    if !goes_on {
        if let Some((container, before)) = carried {
            realm(scope, cid).set_pending_blob(container, before);
        }
        return Some(());
    }
    // (…in place of the document's declarative refresh — but one handed to external software: Firefox 162, Chrome 159 letting
    // go of the refresh all the same)
    if begun.initiator.is_some() && !crate::navigation_fetch::hands_off(&begun.url) {
        realm(scope, cid).cancel_refresh(cid);
    }
    // A frame's is its container's to plan, so the child realm is never disposed while its own Location's setter is on the
    // stack…
    if framed {
        let Some(container) = realm(scope, cid).live_container(cid) else { return Some(()) };
        if crate::frame_navigation::plan_location(scope, cid, container, begun.url, replace, initiator, (source, policy), policies, begun.activated, prompted) {
            call_host_step(scope, "queueNavigationTurn", &[])?;
        }
        return finish_aborted(scope, cid);
    }
    // …and a top-level document's — the page's, or a window's `window.open` made in this isolate, its own top — its own,
    // which the host takes as the task ends: a window's at the event loop's navigation turn, as a frame's is — behind what is
    // due at this instant, ahead of what falls due later: left to the end of the driver's step, a pop-up's document came after
    // every timer its opener had due in that step, 30 ms on and more (Chrome and Firefox: `t0, t4, popup-script`, rvw
    // `L01`, `R13`) — and one of the page's at that turn too, begun by a task of the event loop's or with another under way,
    // the page then going on to it ahead of a later task or of that one's response (browser.rb `take_frame_navigations_due`)
    let initiator = begun.initiator.map(|r| (r, source, policy));
    let under_way = crate::session_history::ongoing_navigation_of(realm(scope, cid), cid).is_some();
    crate::navigation_plan::plan_location(scope, cid, begun.url, replace, initiator, policies, begun.activated, blob, prompted);
    let arena = &dom(scope).arena;
    if under_way || arena.event_loop.stepping() || arena.is_stepped_window(cid) {
        call_host_step(scope, "queueNavigationTurn", &[])?;
    }
    finish_aborted(scope, cid)
}

// The blob a navigation of realm `cid`'s frame to `url` begins with, where it is a `blob:` URL, taken by the realm that
// navigates it, `navigator`, and carried by its container — one this window knows none of the host's to ask for, which
// another window of the session may have made. The container, and what it carried before: put back where the navigation goes
// no further; none for another URL.
fn carry_blob(scope: &mut v8::PinScope<'_, '_>, cid: i32, url: &str, navigator: i32) -> Option<Option<(NodeId, Option<Content>)>> {
    let arena = realm(scope, cid);
    let Some(container) = arena.live_container(cid).filter(|_| url.starts_with("blob:")) else { return Some(None) };
    let before = arena.pending_blob(container);
    if !crate::blob_urls::carry_navigation_blob(scope, container, url, navigator) {
        let node = node_value(scope, Some(container));
        let (url, navigator) = (v8::String::new(scope, url)?.into(), v8::Integer::new(scope, navigator).into());
        call_host_step(scope, "carryPartitionedBlob", &[node, url, navigator])?;
    }
    Some(Some((container, before)))
}

// Realm `cid`'s document navigated to the fragment `url` is of its own (session_history.rs `navigate_to_fragment`) and updated
// for the entry that made, by its bindings (location.js `navigatedToFragment`) — whether it is one.
// (…by the document of realm `initiator`, once its `navigate` event let it)
fn fragment(scope: &mut v8::PinScope<'_, '_>, cid: i32, url: &str, handling: Handling, initiator: i32) -> Option<bool> {
    // (…the URL it is at already an entry of its own where the initiator is of another origin: HTML "navigate")
    let handling = if handling == Handling::Auto && !realm(scope, cid).same_origin(initiator, cid) { Handling::Push } else { handling };
    let Some((old, new, push)) = crate::session_history::fragment_navigation(realm(scope, cid), url, handling) else { return Some(false) };
    let kind = if push { "push" } else { "replace" };
    if !fire(scope, cid, Firing { kind, url: &new, same_document: true, initiator, download: None })? {
        return Some(true);
    }
    realm(scope, cid).let_lazy_frame_go(cid);
    crate::session_history::navigate_to_fragment(realm(scope, cid), cid, &new, push);
    let (old, new) = (v8::String::new(scope, &old)?.into(), v8::String::new(scope, &new)?.into());
    let kind = v8::String::new(scope, kind)?.into();
    call_host_step(scope, "navigatedToFragment", &[old, new, kind])?;
    Some(true)
}

// __dom.navigateLocation(url, replace, initiatorRealm): HTML "Location-object navigate" of the calling realm's document to
// `url`, by the document of realm `initiatorRealm`: one its document plans before it is completely loaded — its parse, a
// `load` handler — with no transient activation of the document navigating it replaces its session history entry (Chrome:
// `location.href` as a page loads leaves no entry of it to go back to); `replace()`'s always does.
fn navigate_location_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let url = args.get(0).to_rust_string_lossy(scope);
    let initiator = args.get(2).int32_value(scope).unwrap_or(cid);
    let arena = realm(scope, cid);
    let activated = arena.transiently_activated(initiator);
    let loaded = arena.realm_document(cid).is_some_and(|doc| arena.document_states.lifecycle(doc).completely_loaded);
    let handling = Handling::replacing(args.get(1).is_true() || !loaded && !activated);
    navigate(scope, cid, Begun { url, handling, initiator: Some(initiator), policy: String::new(), activated, asks: true });
}
// __dom.navigateFrom(url, initiatorRealm, policy, activated, replace): the calling realm's document navigated to `url` with
// history handling "auto" — a new entry, even as it loads, but to the URL it is at — by the document of realm `initiatorRealm`:
// a hyperlink's (`policy` the referrer policy its `rel` / `referrerpolicy` sets) — the document's own
// one's too, a link in a pop-up to its own window — or, `initiatorRealm` null, by the document itself: a declarative
// refresh's (`replace`, with no activation: no user involved). None of a `javascript:` URL across origins (`navigation_verdict`).
// `activated` the source snapshot's activation where the host took it before a new window consumed it (Driver
// `open_realm_window`), else the initiator's as it is now.
// __dom.navigateByOpen(url, initiatorRealm): …to `url` by a script's `open()`, which chose its navigable: asked as it begins
// (`may_unload`).
fn navigate_from_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    navigate_from(scope, args, false);
}
fn navigate_by_open_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    navigate_from(scope, args, true);
}
fn navigate_from(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, asks: bool) {
    let cid = realm_id(scope);
    let url = args.get(0).to_rust_string_lossy(scope);
    let initiator = if args.get(1).is_null() { None } else { Some(args.get(1).int32_value(scope).unwrap_or(cid)) };
    let policy = if args.get(2).is_string() { args.get(2).to_rust_string_lossy(scope) } else { String::new() };
    let arena = realm(scope, cid);
    if arena.navigation_verdict(initiator.unwrap_or(cid), cid, &url, false) != "navigate" {
        return;
    }
    let activated = if args.get(3).is_boolean() { args.get(3).is_true() } else { arena.transiently_activated(initiator.unwrap_or(cid)) };
    navigate(scope, cid, Begun { url, handling: Handling::replacing(args.get(4).is_true()), initiator, policy, activated, asks });
}
// __dom.navigationNavigate(url, history): the calling realm's document navigated by its own `navigation.navigate()`, its history
// handling `history`: "auto", "push" or "replace".
fn navigation_navigate_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let url = args.get(0).to_rust_string_lossy(scope);
    let handling = match args.get(1).to_rust_string_lossy(scope).as_str() {
        "push" => Handling::Push,
        "replace" => Handling::Replace,
        _ => Handling::Auto,
    };
    let activated = realm(scope, cid).transiently_activated(cid);
    navigate(scope, cid, Begun { url, handling, initiator: Some(cid), policy: String::new(), activated, asks: true });
}
// __dom.navigateToFragment(url, replace, initiatorRealm) -> whether `url` is a fragment of the calling realm's document's own,
// navigated to at once (`fragment`): an anchor's or an area's click, a frame's attributes', the host's — by the document of
// realm `initiatorRealm`, its own where that is undefined.
fn navigate_to_fragment_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let url = args.get(0).to_rust_string_lossy(scope);
    let initiator = if args.get(2).is_undefined() { cid } else { args.get(2).int32_value(scope).unwrap_or(cid) };
    rv.set_bool(fragment(scope, cid, &url, Handling::replacing(args.get(1).is_true()), initiator).unwrap_or(false));
}

// __dom.replacesEntry(source, target, url) -> navigables.rs `replaces_entry`, of a navigation the host makes: a form's,
// by realm `source`'s document, or — null — the user's.
fn replaces_entry_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let source = if args.get(0).is_null() { None } else { args.get(0).int32_value(scope) };
    let target = args.get(1).int32_value(scope).unwrap_or(0);
    let url = args.get(2).to_rust_string_lossy(scope);
    rv.set_bool(dom(scope).arena.replaces_entry(source, target, &url));
}

// __dom.reloadDocument(): HTML's Location `reload()` — a frame's planned for the host as its navigation is — and a top-level
// document's: a navigation planned as any other, which replaces the one planned before it (Chrome: `location.href = '/b';
// location.reload()` reloads the document it is at) — with this window's transient activation as it begins, the source
// snapshot of the document it reloads. None of a window still at its initial about:blank with the navigation it was
// opened for planned, nor of a frame at its own with one under way: that one goes on (Chrome and Firefox measured:
// `w = open(url); w.location.reload()` loads `url`, once; an iframe with a `src` likewise),
// where one `open()` made at no URL reloads as a new about:blank. None of a document being unloaded, or asked whether it
// may be, nor told its `navigation` (both again) — which it is asked here (`may_unload`), the host asking it no more.
fn reload_document_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    if realm(scope, cid).unloading(cid) {
        return;
    }
    if ask_of_planned(scope, cid).is_none() {
        return;
    }
    let here = realm(scope, cid).location.href().to_owned();
    if fire(scope, cid, Firing { kind: "reload", url: &here, same_document: false, initiator: cid, download: None }) != Some(true) {
        return;
    }
    let arena = realm(scope, cid);
    let initial = arena.realm_document(cid).and_then(|doc| arena.get(doc)).is_some_and(|n| n.state & crate::dom::STATE_INITIAL_ABOUT_BLANK != 0);
    if arena.top_level_realm(cid) != cid {
        if !(initial && arena.frame_navigates(cid)) && may_unload(scope, cid) == Some(true) {
            crate::frame_navigation::plan_reload(realm(scope, cid), cid);
            call_host_step(scope, "queueNavigationTurn", &[]);
            finish_aborted(scope, cid);
        }
        return;
    }
    if initial && arena.navigation_plan.location_planned() {
        return;
    }
    if may_unload(scope, cid) != Some(true) {
        return;
    }
    let activated = realm(scope, cid).transiently_activated(cid);
    crate::navigation_plan::plan_reload(scope, cid, activated);
    if dom(scope).arena.event_loop.stepping() {
        call_host_step(scope, "queueNavigationTurn", &[]);
    }
    finish_aborted(scope, cid);
}

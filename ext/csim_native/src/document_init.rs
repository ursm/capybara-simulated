// HTML "create and initialize a Document object" — what the document a navigation commits is made of, decided once for
// every navigable the host makes one in: the page (its top-level traversable), a window `window.open` made in an isolate,
// a frame — in the isolate (`documentInit`), where the documents it is decided by are: the one that initiated its
// navigation, the one it replaces, its container's. The host (browser.rb / v8_runtime.rb) asks it as it commits, with
// the response it fetched; it keeps the realm it loads into — a new one, or the initial about:blank's whose Window it
// keeps (`keeps_window`) — and the parse. What the document is OF is this:
// - what its response says (response_headers.rs `ResponseFields`): its type, its Refresh, whether it asks for an
//   origin-keyed agent cluster, its opener policy — none of an inline content document's (a PDF's viewer's) nor an error
//   document's, which HTML makes of no response's policy;
// - its policy container (HTML "determine navigation params policy container"): its CSP list and referrer policy;
// - its referrer, the request's (HTML step 15);
// - its origin where its URL does not say it (an about:blank one's its initiator's, an error document's a new opaque
//   one), and the origin its response's opener policy is judged by (`response_origin`);
// - the service worker that controls it (Service Workers §2.5.1 "Window client").

use crate::dom::{member, realm, register};

use crate::response_headers::ResponseFields;

// A policy container as the host has one (HTML §7.1.7): its CSP list as script reads it (every Content-Security-Policy
// header's value, joined) and its referrer policy ("" the default one).
#[derive(Clone, Default, Debug, PartialEq)]
pub(crate) struct PolicyContainer {
    pub(crate) csp: Option<String>,
    pub(crate) referrer_policy: String,
}

// Whether `url` is local (Fetch: its scheme "about", "blob" or "data").
fn is_local(url: &str) -> bool {
    let scheme = url.split_once(':').map_or("", |(s, _)| s);
    ["about", "blob", "data"].iter().any(|l| scheme.eq_ignore_ascii_case(l))
}

// HTML "determine navigation params policy container" (§7.1.7): the one its session history entry kept (`history`, a
// reload's or a traversal's: `stores_policy_container`); about:srcdoc its parent's, cloned; a local URL its initiator's,
// cloned, where it has one; else its response's — a new one where none is given (an error document's, an inline content
// document's: `response` None).
pub(crate) fn policy_container(url: &str, history: Option<&PolicyContainer>, initiator: Option<&PolicyContainer>, parent: Option<&PolicyContainer>, response: Option<PolicyContainer>) -> PolicyContainer {
    if let Some(history) = history {
        return history.clone();
    }
    if crate::url_ops::url_matches_about_srcdoc(url) {
        if let Some(parent) = parent {
            return parent.clone();
        }
    }
    if is_local(url) {
        if let Some(initiator) = initiator {
            return initiator.clone();
        }
    }
    response.unwrap_or_default()
}

// HTML: "A URL requires storing the policy container in history" — a local one, whose entry keeps its document's policy
// container for a traversal or a reload to make the document with again. (…a `blob:` URL's too, where HTML goes by the
// policies of the document that made the blob: Chrome 159 and Firefox 162 make its document with its initiator's in the
// first place, 2026-12-30)
pub(crate) fn stores_policy_container(url: &str) -> bool {
    is_local(url)
}

// The origin of `url` serialized — a `blob:` URL's its inner URL's — None where it is opaque.
pub(crate) fn url_origin(url: &str) -> Option<String> {
    let u = ada_url::Url::parse(url, None).ok()?;
    let origin = u.origin();
    (origin != "null").then_some(origin)
}

// Service Workers §2.5.1 "Window client", created on navigation: "If the fetch is routed through HTTP fetch" the
// registration matching's active worker (the reserved client's, Handle Fetch step 9.1.8: an activating one too) —
// "Otherwise, if the created document's origin is an opaque origin or not the same as its creator document's origin"
// none, else its creator document's client's. A sandboxed document's, of an opaque origin, none either ("Sandboxed
// iframes … result in having the active service worker value of null as their origin is an opaque origin"), whose
// navigation the worker answered all the same: its sandbox is its response's to say (WPT sandboxed-iframe-fetch-event).
// A worker still activating that handles fetches, the navigation having given up waiting for it and gone to the
// network (browser.rb `sw_activation_awaited`, CLAUDE.md's accepted cost), controls none: Create Fetch Event and Dispatch
// step 15 would have waited for it. (The host asks `Created` of a frame's document alone: a top-level about:blank or
// `blob:` one is controlled by none, where §2.5 is "not fully specified yet" and Chrome 157 and Firefox 159 agree —
// browser.rb `page_document_init`.)
#[derive(Debug, PartialEq)]
pub(crate) enum Control<'a> {
    Fetched { site: &'a str },
    Created { creator: Option<(&'a str, &'a str)> },
}
fn controller(partition: u64, url: &str, origin: Option<&str>, control: Control<'_>) -> Option<u32> {
    let origin = origin?;
    match control {
        Control::Fetched { site } => {
            let found = crate::sw_registry::match_worker_for_ruby(partition, site.to_owned(), url.to_owned(), "client".to_owned())?;
            (!found.1 || crate::sw_registry::worker_activated_for_ruby(partition, found.0)).then_some(found.0)
        }
        // (…none of a worker gone)
        Control::Created { creator: Some((client, creator_origin)) } if creator_origin == origin => {
            crate::sw_registry::client_controller_of(partition, client).map(|c| c.0).filter(|&h| crate::sw_registry::worker_live_for_ruby(partition, h))
        }
        Control::Created { .. } => None,
    }
}

// The order a navigation's commit replaces the document its navigable is at, one for the page, a window and a frame
// (browser.rb `commit_steps`): the document it leaves unloaded with its descendants first (HTML "unload a document and
// its descendants", in the browsers' order, each before its frames' — unload_walks.rs), as `pagehide` and `unload` run
// in it while it is fully active still; then its controls' state saved to the entry it leaves, as its handlers left it
// (HTML "save persisted state", the active entry's, before the next is activated); then the traversable's document
// state the next document's (its target name — `window.name` — the next one's) and the traversals the leaving document
// queued let go; then the opener policy the response committed, the browsing context group left where it says (HTML
// "obtain a browsing context to use for a navigation response", decided before the unload — session_history.rs
// `opener_policy_verdict` — taken now, its pagehide judged by its own policy); then what the leaving document owned
// discarded — its workers, its service worker clients, its sockets, its realms — before the next is made of the realm
// its navigable has. A step a kind has none of (a frame's document state is its traversable's; a frame's controls' state
// is saved as its unload walk ends, the realm going with the walk) it skips.
pub(crate) const COMMIT_ORDER: [&str; 6] = ["unload", "save_state", "show", "clear_traversals", "commit_policy", "discard"];
// Native.document_commit_order -> `COMMIT_ORDER`.
pub(crate) fn commit_order_for_ruby() -> Vec<&'static str> {
    COMMIT_ORDER.to_vec()
}

// HTML "create and initialize a Document object" step 7: the document a navigation makes keeps the Window of the one it
// replaces where that is its navigable's initial about:blank with the navigation it was made for under way (`initial`) —
// not one a window was opened at, `open('about:blank')`'s or `open()`'s, which Chrome 159 and Firefox 162 both leave with
// its Window for a new one, as they do a frame's with no `src` — and its origin (`own`) "same origin-domain"
// with the new document's (`origin`) — a tuple origin of no domain set (`domain_set`: a `document.domain` write of its
// creator's, which it shares), the new one's a new record of none — none where the response's `csp` sandboxes it into a
// new opaque origin. (CLAUDE.md: the Document object is kept too, renewed — dom-nodes.js `renewDocument`.)
pub(crate) fn keeps_window(initial: bool, own: &str, domain_set: bool, origin: Option<&str>, csp: Option<&str>) -> bool {
    let sandboxed = crate::sandbox::sandboxing(csp, None) & crate::sandbox::ORIGIN != 0;
    initial && !sandboxed && !domain_set && own != "null" && origin == Some(own)
}

// What the document a navigation commits is made of (HTML "create and initialize a Document object"), keyed as the
// bindings read it (bridge.entry.js `initializeDocument`), each only where it has a value: its URL, its type, its policy
// container's CSP list and referrer policy (and the one its session history entry keeps, where its URL needs that),
// its referrer, its Refresh, its Link, whether it asks for an origin-keyed agent cluster, its origin where its URL does not say
// it ('null' a new opaque one), its location's, its about base URL, its controller (the handle of the worker that
// controls it), its Last-Modified time, its Content-Language, its Reporting-Endpoints, its response's status — and, for the
// host's commit of its opener policy (session_history.rs `opener_policy_verdict`), its opener policy and the origin that
// is judged by.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Init {
    pub(crate) url: String,
    pub(crate) content_type: Option<String>,
    pub(crate) history_policy_container: Option<(String, Option<String>)>,
    pub(crate) csp: Option<String>,
    pub(crate) referrer_policy: Option<String>,
    pub(crate) referrer: Option<String>,
    pub(crate) refresh: Option<String>,
    pub(crate) link: Option<String>,
    pub(crate) origin_agent_cluster: bool,
    pub(crate) last_modified: Option<f64>,
    pub(crate) language: Option<String>,
    pub(crate) reporting_endpoints: Option<String>,
    pub(crate) status: Option<u32>,
    pub(crate) origin: Option<String>,
    pub(crate) location_origin: Option<String>,
    pub(crate) about_base: Option<String>,
    pub(crate) controller: Option<u32>,
    pub(crate) opener_policy: String,
    pub(crate) response_origin: String,
    // A frame's: the realm of its container's document, whose origin it may inherit, and the sandboxing flags its
    // container and that document give it (realm_location.rs `frame_origins`), and its container's referrer policy — none a
    // top-level document's.
    pub(crate) frame: Option<(i32, u32, String)>,
    // A new window's initial about:blank's: the realm of the document that opened it, whose origin it shares — its domain
    // with it (realm_location.rs `inherit_origin`).
    pub(crate) opener: Option<i32>,
}

// What it is made of, as its navigation has it:
// - `url`; `response` the fields of its response (none: a document of no response), `inline` an inline content
//   document's (a PDF viewer's, an error document's), made of none of its response's policies; `content_type` the type
//   its body said or it is made as, over its response's; `loopback` the host's stand-in for a secure context;
// - `origin` its origin where its URL does not say it, with the origin its location reports (`location_origin`) and its
//   about base URL (`about_base`); `referrer` the Referer its request sent;
// - the policy containers it may be made of: `container` the one it is made with outright (a `javascript:` URL's
//   result's), `history` the one its session history entry kept, `initiator` / `parent` those of the document that
//   initiated it and of its container's; `coop` the opener policy a local scheme's inherits;
// - `sw` `(partition, site, creator client id, creator origin)`: a site where a fetch made it, the creator's client and
//   origin where none did; none where no worker may control it (a `javascript:` URL's document);
// - `frame` a frame's container's document's realm and the sandboxing it gives it, `opener` a new window's opener's
//   (`Init`'s).
#[derive(Debug, Default)]
pub(crate) struct Made {
    pub(crate) url: String,
    pub(crate) response: Option<ResponseFields>,
    pub(crate) inline: bool,
    pub(crate) content_type: Option<String>,
    pub(crate) loopback: bool,
    pub(crate) origin: Option<String>,
    pub(crate) location_origin: Option<String>,
    pub(crate) about_base: Option<String>,
    pub(crate) referrer: Option<String>,
    pub(crate) container: Option<PolicyContainer>,
    pub(crate) history: Option<PolicyContainer>,
    pub(crate) initiator: Option<PolicyContainer>,
    pub(crate) parent: Option<PolicyContainer>,
    pub(crate) coop: Option<String>,
    pub(crate) sw: Option<(u64, Option<String>, Option<String>, Option<String>)>,
    pub(crate) frame: Option<(i32, u32, String)>,
    pub(crate) opener: Option<i32>,
}

pub(crate) fn initialize(made: Made) -> Init {
    let Made { url, response, inline, loopback, .. } = made;
    let fields = response.clone().unwrap_or_default();
    let from_response = (!inline && response.is_some()).then(|| PolicyContainer { csp: fields.csp.clone(), referrer_policy: fields.referrer_policy.unwrap_or_default().to_owned() });
    // (…an inline content document's — a PDF viewer's, an error document's — a new one: HTML "create a document for
    // inline content that doesn't have a DOM", whose navigation params' request is null, so no referrer either)
    // (…or the one it is made with outright: a `javascript:` URL's result's, the active document's it replaces — HTML
    // "evaluate a javascript: URL", whatever its URL or its entry say)
    let policies = if let Some(given) = made.container {
        given
    } else if inline {
        PolicyContainer::default()
    } else {
        policy_container(&url, made.history.as_ref(), made.initiator.as_ref(), made.parent.as_ref(), from_response)
    };
    // (…the origin its response's opener policy is judged by: its own, but an inline content document's of a `blob:` URL,
    // whose policy is its blob's, its URL's though its viewer's document is opaque)
    let response_origin = match (&made.origin, inline && made.coop.is_some()) {
        (Some(o), false) => Some(o.clone()),
        _ => url_origin(&url),
    };
    // (…the origin it is of, as a worker controlling it is judged by — none an opaque one, its policy container's
    // `sandbox` making it so too: realm_location.rs `seed_top_level_document`, frame_response.rs)
    let sandboxed = crate::sandbox::sandboxing(policies.csp.as_deref(), None) & crate::sandbox::ORIGIN != 0;
    let origin = made.origin.clone().or_else(|| url_origin(&url)).filter(|o| o != "null" && !sandboxed);
    let controller = made.sw.as_ref().and_then(|(partition, site, client, creator_origin)| {
        let control = match site {
            Some(site) => Control::Fetched { site },
            None => Control::Created { creator: client.as_deref().zip(creator_origin.as_deref()) },
        };
        controller(*partition, &url, origin.as_deref(), control)
    });
    let opener_policy = made.coop.unwrap_or_else(|| if inline { "unsafe-none".to_owned() } else { fields.opener_policy(&url, loopback).name().to_owned() });
    let content_type = made.content_type.filter(|t| !t.is_empty()).or_else(|| if inline { Some("text/html".to_owned()) } else { fields.content_type.clone().filter(|t| !t.is_empty()) });
    Init {
        content_type,
        // (…kept with its session history entry where its URL requires it)
        history_policy_container: stores_policy_container(&url).then(|| (policies.referrer_policy.clone(), policies.csp.clone())),
        csp: policies.csp,
        referrer_policy: Some(policies.referrer_policy).filter(|p| !p.is_empty()),
        referrer: made.referrer.filter(|r| !r.is_empty() && !inline),
        refresh: if inline { None } else { fields.refresh },
        link: if inline { None } else { fields.link },
        origin_agent_cluster: !inline && fields.origin_agent_cluster,
        // (…its last modified time its response's — an inline content document's none of it: HTML "create a document for
        // inline content that doesn't have a DOM" makes it of no response)
        last_modified: if inline { None } else { fields.last_modified },
        // (…and its language from the higher-level protocol, its response's Content-Language — the same)
        language: if inline { None } else { fields.language },
        reporting_endpoints: if inline { None } else { fields.reporting_endpoints },
        status: if inline { None } else { fields.status },
        origin: made.origin,
        location_origin: made.location_origin,
        about_base: made.about_base.filter(|b| !b.is_empty()),
        controller,
        opener_policy,
        response_origin: response_origin.unwrap_or_else(|| "null".to_owned()),
        frame: made.frame,
        opener: made.opener,
        url,
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "documentInit", document_init_op);
    register(scope, ns, "documentCreate", document_create_op);
}

// A realm's document, where the realm is one the engine knows and has a document still (none of a realm gone): what
// the decisions below read of the document that initiated a navigation, of the one it replaces, of its container's.
fn realm_doc(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Option<crate::dom::NodeId> {
    let arena = crate::dom::dom(scope).arena.enter_known(cid)?;
    arena.realm_document(cid)
}
// …its policy container (its `<meta name=referrer>`'s referrer policy, its CSP list).
fn realm_policy_container(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Option<PolicyContainer> {
    let doc = realm_doc(scope, cid)?;
    let arena = realm(scope, cid);
    Some(PolicyContainer { csp: arena.csp_container_list(), referrer_policy: arena.document_referrer_policy(doc).to_owned() })
}
// The API base URL of realm `cid`'s settings object: its document's base URL — a worker's, of no document, its own URL.
pub(crate) fn api_base_url(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> String {
    realm_base_url(scope, cid).unwrap_or_else(|| realm(scope, cid).location.href().to_owned())
}
// …its base URL ("document base URL").
fn realm_base_url(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Option<String> {
    let doc = realm_doc(scope, cid)?;
    Some(realm(scope, cid).document_base_url(doc))
}

// __dom.documentInit(params) -> `Init` of the document a navigation commits (HTML "create and initialize a Document
// object"), the one decision of what it is of for every navigable the host makes one in — the page's top-level
// traversable, a window `window.open` made in this isolate, a frame — asked by the host as it commits, before the
// document it replaces is unloaded (browser.rb `document_init`). `params` (`Made`'s, by name):
// - `url`, `response` its response's fields (`[Content-Type, Content-Security-Policy, Referrer-Policy, Refresh,
//   origin-keyed, Cross-Origin-Opener-Policy, Cross-Origin-Embedder-Policy, Last-Modified time, Content-Language,
//   Reporting-Endpoints, status, Link]`, response_headers.rs `document_response`, frame_response.rs),
//   `inline`, `content_type`, `loopback`, `referrer`, `coop`, `sw`; `navigated` how its navigation came to it
//   (navigation_timing.rs `navigated_of`); `origin`, `location_origin`, `about_base`; the
//   policy containers `[referrer policy, csp]` `container`, `initiator`;
// and what the isolate has of it, read here:
// - `entry` `[traversable, entry]`, the session history entry it is made with (`frame_entry` a frame realm, its
//   navigable's active one), where its URL requires storing a policy container (`stores_policy_container`): the one it
//   kept (HTML "determine navigation params policy container") — kept by it as the document is made, where it has none
//   yet or where the document is made with one outright — and an about:blank one's about base URL, its document
//   state's, which `replay` (a reload's, a traversal's) makes it with again;
// - `parent_realm` the realm of its container's document (a frame's): its policy container the one an about:srcdoc
//   document clones, and the initiator's where none is given; `frame_sandbox` the sandboxing flags the frame's container
//   gives it (realm_location.rs `frame_origins`), which it is made with (`documentCreate`), `frame_policy` its container's
//   referrer policy, which masks its ancestors' origins;
// - an about:blank document's origin and base URL (HTML "determine the origin": a URL matching about:blank takes the
//   initiator's origin; its about base URL the initiator's base URL): `creator` `[initiator realm, navigable realm]`,
//   the initiator's origins (realm_location.rs `navigation_origins`, sandboxed as the navigable is) and its document's
//   base URL; or `about_origin` the initiator origin its navigation had (none, or an opaque one: a new opaque origin, no
//   about base URL), its base URL `base_realm`'s document's or `about_base`;
// - `javascript` the realm whose `javascript:` URL's string result it is (HTML "evaluate a javascript: URL"): made with
//   that document's policy container, its origin — a new opaque one of an opaque one's — an about:blank one's origins
//   and base URL too;
// - `reload_referrer` the realm whose about:blank document a reload makes again: its referrer that document's (HTML's
//   reload reusing its document state's referrer);
// - `opener` the realm of the document that opened a new window, whose initial about:blank it is (HTML "create a new
//   auxiliary browsing context and document", its creator that document): its origins (realm_location.rs
//   `popup_origins`, sandboxed as that document's sandbox propagates to the windows it opens), its base URL and a
//   clone of its policy container.
// `params`'s member `k` where it is an Array, and an Array's item `i` as text, none for null or undefined.
fn list<'s>(scope: &mut v8::PinScope<'s, '_>, params: v8::Local<'_, v8::Object>, k: &str) -> Option<v8::Local<'s, v8::Array>> {
    member(scope, params, k).and_then(|v| v8::Local::<v8::Array>::try_from(v).ok())
}
fn item_text(scope: &mut v8::PinScope<'_, '_>, a: v8::Local<'_, v8::Array>, i: u32) -> Option<String> {
    a.get_index(scope, i).filter(|v| !v.is_null_or_undefined()).map(|v| v.to_rust_string_lossy(scope))
}
fn document_init_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(params) = v8::Local::<v8::Object>::try_from(args.get(0)) else { return rv.set_null() };
    let has = |scope: &mut v8::PinScope<'_, '_>, k: &str| v8::String::new(scope, k).is_some_and(|k| params.has_own_property(scope, k.into()) == Some(true));
    let text = |scope: &mut v8::PinScope<'_, '_>, k: &str| member(scope, params, k).map(|v| v.to_rust_string_lossy(scope));
    let flag = |scope: &mut v8::PinScope<'_, '_>, k: &str| member(scope, params, k).is_some_and(|v| v.is_true());
    let int = |scope: &mut v8::PinScope<'_, '_>, k: &str| member(scope, params, k).filter(|v| v.is_number()).and_then(|v| v.int32_value(scope));
    let container = |scope: &mut v8::PinScope<'_, '_>, k: &str| {
        list(scope, params, k).map(|a| PolicyContainer { referrer_policy: item_text(scope, a, 0).unwrap_or_default(), csp: item_text(scope, a, 1).filter(|c| !c.is_empty()) })
    };

    let url = text(scope, "url").unwrap_or_default();
    let response = list(scope, params, "response").map(|a| {
        let field = |scope: &mut v8::PinScope<'_, '_>, i: u32| item_text(scope, a, i);
        ResponseFields {
            content_type: field(scope, 0).filter(|t| !t.is_empty()),
            csp: field(scope, 1).filter(|c| !c.is_empty()),
            referrer_policy: field(scope, 2).as_deref().and_then(crate::url_ops::policy_of_header),
            refresh: field(scope, 3),
            origin_agent_cluster: a.get_index(scope, 4).is_some_and(|v| v.is_true()),
            coop: field(scope, 5),
            coep: field(scope, 6),
            last_modified: a.get_index(scope, 7).filter(|v| v.is_number()).and_then(|v| v.number_value(scope)),
            language: field(scope, 8),
            reporting_endpoints: field(scope, 9),
            status: a.get_index(scope, 10).filter(|v| v.is_number()).and_then(|v| v.uint32_value(scope)),
            link: field(scope, 11),
            ..ResponseFields::default()
        }
    });
    let sw = list(scope, params, "sw").map(|a| {
        let partition = a.get_index(scope, 0).and_then(|v| v.number_value(scope)).unwrap_or(0.0) as u64;
        (partition, item_text(scope, a, 1), item_text(scope, a, 2), item_text(scope, a, 3))
    });
    let mut made = Made {
        response,
        inline: flag(scope, "inline"),
        content_type: text(scope, "content_type"),
        loopback: flag(scope, "loopback"),
        origin: text(scope, "origin"),
        location_origin: text(scope, "location_origin"),
        about_base: text(scope, "about_base"),
        referrer: text(scope, "referrer"),
        container: container(scope, "container"),
        initiator: container(scope, "initiator"),
        coop: text(scope, "coop"),
        sw,
        ..Made::default()
    };
    // (…the entry it is made with, and what that kept — of a URL that requires its storing any: HTML "determine navigation
    // params policy container" — a frame's its navigable's active one)
    let entry = if !stores_policy_container(&url) {
        None
    } else if let Some(frame) = int(scope, "frame_entry") {
        let cid = crate::dom::realm_id(scope);
        crate::session_history::frame_entry_of(realm(scope, cid), frame)
    } else {
        list(scope, params, "entry").and_then(|a| {
            let number = |scope: &mut v8::PinScope<'_, '_>, i: u32| a.get_index(scope, i).and_then(|v| v.number_value(scope)).filter(|n| *n >= 0.0).map(|n| n as u64);
            Some((crate::session_history::SessionHistory::of(number(scope, 0)?)?, number(scope, 1)?))
        })
    };
    let kept = |key: &str| entry.as_ref().and_then(|(history, id)| history.text_of(*id, key));
    made.history = kept("container_policy").map(|policy| PolicyContainer { referrer_policy: policy, csp: kept("container_csp").filter(|c| !c.is_empty()) });
    if let Some(parent) = int(scope, "parent_realm") {
        // (…an about:srcdoc document's the one its container's document had as the navigation began, where a `<meta>` changed
        // it since: frame_navigation.rs `keep_frame_sources`)
        let begun = made.initiator.clone().filter(|_| crate::url_ops::url_matches_about_srcdoc(&url));
        made.parent = begun.or_else(|| realm_policy_container(scope, parent));
        made.initiator = made.initiator.or_else(|| made.parent.clone());
        let sandbox = member(scope, params, "frame_sandbox").and_then(|v| v.uint32_value(scope)).unwrap_or(0);
        made.frame = Some((parent, sandbox, text(scope, "frame_policy").unwrap_or_default()));
    }
    // (…an about:blank document's origin and base URL, its initiator's)
    let replayed_base = flag(scope, "replay").then(|| kept("about_base")).flatten();
    if let Some(creator) = list(scope, params, "creator") {
        let realm_at = |scope: &mut v8::PinScope<'_, '_>, i: u32| creator.get_index(scope, i).and_then(|v| v.int32_value(scope));
        let initiator = realm_at(scope, 0).unwrap_or(0);
        let navigable = realm_at(scope, 1).unwrap_or(initiator);
        let created = crate::realm_location::navigation_origins(scope, initiator, navigable);
        (made.origin, made.location_origin) = (created.document, created.location.map(str::to_owned));
        made.about_base = realm_base_url(scope, initiator);
    }
    if has(scope, "about_origin") {
        match text(scope, "about_origin").filter(|o| !o.is_empty() && !o.starts_with("null")) {
            Some(origin) => {
                // (…a replay's its entry's document state's)
                made.about_base = match (replayed_base, int(scope, "base_realm")) {
                    (Some(base), _) => Some(base),
                    (None, Some(realm)) => realm_base_url(scope, realm),
                    (None, None) => made.about_base.take(),
                };
                (made.origin, made.location_origin) = (Some(origin.clone()), Some(origin));
            }
            None => (made.origin, made.location_origin, made.about_base) = (Some("null".to_owned()), None, None),
        }
    }
    if let Some(realm) = int(scope, "javascript") {
        made.container = realm_policy_container(scope, realm);
        let created = crate::realm_location::navigation_origins(scope, realm, realm);
        let origin = created.document.unwrap_or_else(|| "null".to_owned());
        if origin.starts_with("null") {
            made.origin = Some("null".to_owned());
        } else if crate::url_ops::url_matches_about_blank(&url) {
            made.about_base = realm_base_url(scope, realm);
            (made.origin, made.location_origin) = (Some(origin.clone()), Some(origin));
        }
    }
    if let Some(opener) = int(scope, "opener") {
        let created = crate::realm_location::popup_origins(realm(scope, opener), opener);
        (made.origin, made.location_origin) = (created.document, created.location.map(str::to_owned));
        made.about_base = realm_base_url(scope, opener);
        made.initiator = realm_policy_container(scope, opener);
        made.referrer = Some(crate::referrer::navigation_referrer(&mut crate::dom::dom(scope).arena, opener, "").0);
        made.opener = Some(opener);
    }
    if let Some(reloaded) = int(scope, "reload_referrer") {
        made.referrer = realm_doc(scope, reloaded).and_then(|doc| realm(scope, reloaded).document_states.referrer(doc).map(str::to_owned));
    }
    let outright = made.container.is_some();
    made.url = url;
    let init = initialize(made);
    if let Some((history, id)) = &entry {
        if let Some((policy, csp)) = init.history_policy_container.clone().filter(|_| outright || kept("container_policy").is_none()) {
            history.set_text_of(*id, "container_policy", policy);
            history.set_text_of(*id, "container_csp", csp.unwrap_or_default());
        }
        if let Some(base) = init.about_base.clone().filter(|_| kept("about_base").is_none()) {
            history.set_text_of(*id, "about_base", base);
        }
    }
    let out = init_value(scope, init);
    // (…and how its navigation came to it, which `documentCreate` reads: navigation_timing.rs)
    if let (Some(k), Some(navigated)) = (v8::String::new(scope, "navigated"), member(scope, params, "navigated")) {
        out.set(scope, k.into(), navigated);
    }
    rv.set(out.into());
}

// `Init` as the bindings read it — and the host: each key only where it has a value (a missing one is none, and the
// fewer the cheaper the hand-over, on every visit).
fn init_value<'s>(scope: &mut v8::PinScope<'s, '_>, init: Init) -> v8::Local<'s, v8::Object> {
    let out = v8::Object::new(scope);
    let put = |scope: &mut v8::PinScope<'s, '_>, key: &str, value: v8::Local<'s, v8::Value>| {
        if let Some(k) = v8::String::new(scope, key) {
            out.set(scope, k.into(), value);
        }
    };
    let string = |scope: &mut v8::PinScope<'s, '_>, s: &str| -> v8::Local<'s, v8::Value> { v8::String::new(scope, s).map_or_else(|| v8::null(scope).into(), Into::into) };
    let texts = [
        ("url", Some(init.url)),
        ("contentType", init.content_type),
        ("csp", init.csp),
        ("referrerPolicy", init.referrer_policy),
        ("referrer", init.referrer),
        ("refresh", init.refresh),
        ("link", init.link),
        ("language", init.language),
        ("reportingEndpoints", init.reporting_endpoints),
        ("origin", init.origin),
        ("locationOrigin", init.location_origin),
        ("aboutBase", init.about_base),
        ("openerPolicy", Some(init.opener_policy)),
        ("responseOrigin", Some(init.response_origin)),
    ];
    for (key, value) in texts {
        if let Some(value) = value {
            let value = string(scope, &value);
            put(scope, key, value);
        }
    }
    if let Some((policy, csp)) = init.history_policy_container {
        let policy = string(scope, &policy);
        let csp = match csp {
            Some(csp) => string(scope, &csp),
            None => v8::null(scope).into(),
        };
        let kept = v8::Array::new_with_elements(scope, &[policy, csp]);
        put(scope, "historyPolicyContainer", kept.into());
    }
    if init.origin_agent_cluster {
        let t = v8::Boolean::new(scope, true).into();
        put(scope, "originAgentCluster", t);
    }
    if let Some(time) = init.last_modified {
        let t = v8::Number::new(scope, time).into();
        put(scope, "lastModified", t);
    }
    if let Some(status) = init.status {
        let s = v8::Integer::new_from_unsigned(scope, status).into();
        put(scope, "status", s);
    }
    if let Some(controller) = init.controller {
        let c = v8::Integer::new_from_unsigned(scope, controller).into();
        put(scope, "controller", c);
    }
    if let Some(opener) = init.opener {
        let o = v8::Integer::new(scope, opener).into();
        put(scope, "opener", o);
    }
    if let Some((parent, sandbox, policy)) = init.frame {
        let items = [v8::Integer::new(scope, parent).into(), v8::Integer::new_from_unsigned(scope, sandbox).into(), string(scope, &policy)];
        let frame = v8::Array::new_with_elements(scope, &items).into();
        put(scope, "frame", frame);
    }
    out
}

// __dom.documentCreate(docNid, init) — the document `init` says (`documentInit`) created in the calling realm, the Document
// object `docNid` (a realm kept for it — an initial about:blank's, its Window kept — made anew of it), before it loads:
// HTML "create and initialize a Document object" — its origins and its sandboxing, a frame's (`frame`: its container's)
// or a top-level one's (realm_location.rs `seed_frame_document`, `seed_top_level_document`; a new window's initial
// about:blank's sandboxing its popup sandboxing flag set, its origin its opener's, shared: `opener`), its about base URL, its
// policy container's CSP list, its response's status and the endpoints it named for its reports, its agent — an
// origin-keyed one's where its response asked for it: realm_location.rs `origin_keyed_cluster` — and what it begins with as it loads: its referrer, its referrer policy, its Last-Modified
// time, its language (document_lifecycle.rs `pend_document`). Every part of it set — none kept of a document before it.
fn document_create_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let doc = crate::dom::nid_arg(scope, &args, 0);
    let Ok(init) = v8::Local::<v8::Object>::try_from(args.get(1)) else { return };
    let text = |scope: &mut v8::PinScope<'_, '_>, k: &str| member(scope, init, k).map(|v| v.to_rust_string_lossy(scope));
    let (url, csp) = (text(scope, "url").unwrap_or_default(), text(scope, "csp"));
    let (origin, location_origin) = (text(scope, "origin"), text(scope, "locationOrigin"));
    let cid = crate::dom::realm_id(scope);
    match list(scope, init, "frame") {
        Some(frame) => {
            let parent = frame.get_index(scope, 0).and_then(|v| v.int32_value(scope)).unwrap_or(0);
            let sandbox = frame.get_index(scope, 1).and_then(|v| v.uint32_value(scope)).unwrap_or(0);
            let policy = frame.get_index(scope, 2).map_or_else(String::new, |v| v.to_rust_string_lossy(scope));
            crate::realm_location::seed_frame_document(scope, cid, parent, sandbox, &policy, origin, location_origin, csp.as_deref());
        }
        None => {
            // (…a new window's initial about:blank's sandboxed by its popup sandboxing flag set alone: HTML "create a new
            // browsing context and document" clones its creator's CSP list but determines its flags without it. Neither
            // engine follows it for an opener sandboxed by its CSP — measured 2026-12-10, a form of `open()`'s document
            // firing `submit` or not, the opener's own firing none: Chrome 158 sandboxes the pop-up whether or not the
            // opener lets its pop-ups escape, Firefox 159 in neither case)
            let opener = member(scope, init, "opener").filter(|v| v.is_number()).and_then(|v| v.int32_value(scope));
            let sandboxing_csp = csp.as_deref().filter(|_| opener.is_none());
            crate::realm_location::seed_top_level_document(scope, cid, &url, sandboxing_csp, origin, location_origin);
            if let Some(opener) = opener {
                realm(scope, cid).inherit_origin(cid, opener);
            }
        }
    }
    let (referrer, policy, about_base) = (text(scope, "referrer"), text(scope, "referrerPolicy"), text(scope, "aboutBase"));
    let last_modified = member(scope, init, "lastModified").and_then(|v| v.number_value(scope));
    let language = text(scope, "language");
    let requests_origin_keyed = member(scope, init, "originAgentCluster").is_some_and(|v| v.is_true());
    let arena = realm(scope, cid);
    if let Some(doc) = doc {
        arena.document_states.set_text(doc, crate::document_state::TEXT_ABOUT_BASE, about_base);
    }
    crate::document_lifecycle::pend_document(arena, cid, referrer, policy, last_modified, language);
    arena.origin_keyed_cluster(cid, requests_origin_keyed);
    crate::csp::set_list(scope, cid, csp);
    let endpoints = text(scope, "reportingEndpoints");
    let status = member(scope, init, "status").and_then(|v| v.uint32_value(scope));
    let arena = realm(scope, cid);
    arena.reporting = crate::reporting::Reporting::of(endpoints, &url);
    arena.response_status = status;
    let (navigated, content_type) = (list(scope, init, "navigated"), text(scope, "contentType"));
    crate::navigation_timing::created(scope, cid, &url, navigated, content_type);
    let dom = crate::dom::dom(scope);
    dom.driver_script = dom.driver_script.filter(|running| *running != cid);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pc(policy: &str) -> PolicyContainer {
        PolicyContainer { csp: None, referrer_policy: policy.to_owned() }
    }

    #[test]
    fn a_local_url_takes_its_initiators_policy_container_and_srcdoc_its_parents() {
        let (initiator, parent, response) = (pc("no-referrer"), pc("origin"), pc("same-origin"));
        assert_eq!(policy_container("about:blank", None, Some(&initiator), Some(&parent), None), initiator);
        assert_eq!(policy_container("blob:https://a.test/x", None, Some(&initiator), None, Some(response.clone())), initiator);
        assert_eq!(policy_container("data:text/html,x", None, Some(&initiator), None, Some(response.clone())), initiator);
        assert_eq!(policy_container("about:srcdoc", None, Some(&initiator), Some(&parent), None), parent);
        assert_eq!(policy_container("https://a.test/", None, Some(&initiator), Some(&parent), Some(response.clone())), response);
        // (…a replay's the one its entry kept, whoever initiated it)
        let kept = pc("unsafe-url");
        assert_eq!(policy_container("about:blank", Some(&kept), Some(&initiator), None, None), kept);
        assert!(stores_policy_container("about:blank") && stores_policy_container("data:text/html,x"));
        assert!(stores_policy_container("blob:https://a.test/x") && !stores_policy_container("https://a.test/"));
        // (…a local URL no document initiated: its response's, else a new one)
        assert_eq!(policy_container("about:blank", None, None, None, None), PolicyContainer::default());
    }

    #[test]
    fn a_document_is_made_of_its_response_but_an_inline_ones_and_one_made_with_a_policy_container_outright() {
        let response = || Some(ResponseFields { csp: crate::csp::header_list(&["img-src 'none'".to_owned()], &[]), referrer_policy: Some("origin"), refresh: Some("5".to_owned()), origin_agent_cluster: true, ..ResponseFields::default() });
        let made = |url: &str| Made { url: url.to_owned(), response: response(), referrer: Some("https://a.test/from".to_owned()), ..Made::default() };
        let init = initialize(made("https://a.test/"));
        assert_eq!((init.csp.as_deref(), init.referrer_policy.as_deref(), init.refresh.as_deref()), (Some("EH img-src 'none'"), Some("origin"), Some("5")));
        assert!(init.origin_agent_cluster && init.history_policy_container.is_none());
        assert_eq!((init.referrer.as_deref(), init.response_origin.as_str()), (Some("https://a.test/from"), "https://a.test"));
        // (…an inline content document's none of its response's, nor a referrer)
        let init = initialize(Made { inline: true, ..made("https://a.test/x.pdf") });
        assert_eq!((init.csp, init.referrer_policy, init.refresh, init.referrer), (None, None, None, None));
        assert_eq!((init.content_type.as_deref(), init.opener_policy.as_str()), (Some("text/html"), "unsafe-none"));
        // (…a `javascript:` URL's result's the one it is given, kept with its entry where its URL needs it)
        let init = initialize(Made { container: Some(pc("no-referrer")), origin: Some("null".to_owned()), ..made("about:blank") });
        assert_eq!(init.referrer_policy.as_deref(), Some("no-referrer"));
        assert_eq!(init.history_policy_container, Some(("no-referrer".to_owned(), None)));
        assert_eq!((init.origin.as_deref(), init.response_origin.as_str()), (Some("null"), "null"));
    }

    #[test]
    fn an_initial_about_blanks_window_is_kept_for_a_document_of_its_origin_only() {
        assert!(keeps_window(true, "https://a.test", false, Some("https://a.test"), None));
        assert!(!keeps_window(false, "https://a.test", false, Some("https://a.test"), None));
        assert!(!keeps_window(true, "https://a.test", false, Some("https://b.test"), None));
        assert!(!keeps_window(true, "https://a.test", true, Some("https://a.test"), None));
        assert!(!keeps_window(true, "null", false, Some("null"), None));
        // (…a sandbox that keeps its origin keeps it; one that makes it opaque, not)
        assert!(keeps_window(true, "https://a.test", false, Some("https://a.test"), crate::csp::header_list(&["sandbox allow-same-origin allow-scripts".to_owned()], &[]).as_deref()));
        assert!(!keeps_window(true, "https://a.test", false, Some("https://a.test"), crate::csp::header_list(&["sandbox allow-scripts".to_owned()], &[]).as_deref()));
    }

    #[test]
    fn origins_are_their_urls_a_blobs_its_inner_ones() {
        assert_eq!(url_origin("https://a.test:443/x").as_deref(), Some("https://a.test"));
        assert_eq!(url_origin("blob:https://a.test/uuid").as_deref(), Some("https://a.test"));
        assert_eq!(url_origin("about:blank"), None);
        assert_eq!(url_origin("data:text/html,x"), None);
    }

    #[test]
    fn a_document_of_another_origin_than_its_creator_or_of_an_opaque_one_is_controlled_by_none() {
        let creator = Control::Created { creator: Some(("c1", "https://a.test")) };
        assert_eq!(controller(u64::MAX, "about:blank", None, creator), None);
        let creator = Control::Created { creator: Some(("c1", "https://a.test")) };
        assert_eq!(controller(u64::MAX, "blob:https://b.test/x", Some("https://b.test"), creator), None);
    }
}

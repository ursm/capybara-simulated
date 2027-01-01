// The response a frame's document is made of (HTML "process the iframe attributes" and "navigate", as far as "create and
// initialize a Document object" takes them): where its build loads it from — the document a navigation carries, its
// `srcdoc`, an about:, data:, javascript: or blob: URL's, or the network's, a service worker's on the way — what that
// response says of the document (its URL after redirects, its Content-Type, its Content-Security-Policy, Referrer-Policy
// and Refresh, the Referer its request sent, the client it reserved), its Resource Timing entry, and the origins and
// sandboxing flags the document is made with. The bindings (bridge.entry.js `realmHooks.frameWindow`) unload the frame's old
// document and make the realm of what this answers.

use crate::dom::{realm, realm_id, NodeId};
use crate::font_files::Terminated;
use crate::frame_navigation::{Content, FrameSource, COMMIT_PENDING, DEFERRED_SW, ERROR_LOADED, LOAD_FIRED, RESOURCE_NAV};
use crate::dom::member;
use crate::frame_navigation::ErrorDocument;
use crate::navigation_timing::{navigated_of, navigated_value, Fetched, NavigationType};
use crate::resource_timing::WorkerLeg;
use crate::subresource_obtain::{call, now, text, text_or_null, H_FILE, H_FRAME_NAVIGATION, H_LOAD_BLOCKER_SETTLED};

// What a build makes of the response (`frameResponse`'s first item): the document it answers; none yet, its navigation
// parked on a service worker still activating; none at all, a response that makes no document leaving the frame at the
// one it is at, still its own.
const FRAME_BUILD: u32 = 0;
const FRAME_DEFERRED: u32 = 1;
const FRAME_KEPT: u32 = 2;
// …or none yet, its response held until the event loop comes to the time its server took over it — `[FRAME_LATER, ms]`
// — as a script's fetch lands (script_fetch.rs): a commit's build alone (`defer`), whose task comes again then.
const FRAME_LATER: u32 = 3;
// …or, a commit's build whose navigation came to a network error, none yet: the frame's error document made as its
// window is first read (`FrameSource::ErrorDocument`) — a document no other origin reads anything of but its
// WindowProxy, whose realm every visit of a page with an embed the app does not serve would otherwise make for nothing.
// The bindings commit the navigation all the same, the document it leaves unloaded, and its container's `load` goes on as
// it would.
const FRAME_ERROR: u32 = 4;
// …or none ever, an `<object>`'s or an `<embed>`'s whose resource makes no document — `[FRAME_PLUGIN, done]`, `done` what
// the element shows of it instead (plugins.rs `PLUGIN_*`): the element has no content navigable, one it had destroyed.
const FRAME_PLUGIN: u32 = 5;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "frameResponse", frame_response_op);
}

// __dom.frameResponse(container, host, initial) -> what a build of the frame `container`'s document makes of its response
// — `host` the bindings' (subresource-host.js); `initial`, the build of its initial about:blank document, made as its
// window is read before the navigation under way has its response, which this leaves to that navigation's build —
// `[FRAME_DEFERRED]`, `[FRAME_KEPT]`, or `[FRAME_BUILD, done, {url, body, jsUrlSource, clientId, keepsWindow, init}]` — `done`
// what becoming an `<object>`'s or an `<embed>`'s content changes of it (plugins.rs `PLUGIN_*`), 0 for any other — the realm
// load the host takes (v8_runtime.rb `create_frame_realm`): the document's URL as its location reports it (about:srcdoc,
// about:blank), its body (its bytes, a srcdoc's text), the script a javascript: URL runs in it, the client id its
// navigation reserved, whether the document keeps the Window of the one the frame is at (`keeps_window_of`) — and what of
// it the engine makes the document of, as document_init.rs `documentInit` reads that: its type, its origins
// (`frame_origins`), the base URL an about: document inherits from its creator, its sandboxing flags, the Referer its
// request sent (null for none), the fields of its response (response_headers.rs `document_response`'s, its Content-Type
// the body's to say) and, a document of a local URL's, its `initiator`: the policy container `[referrer policy, csp]` of
// the document that began its navigation where another than its container's did (null: that one), which it clones.
fn frame_response_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    // (…a container of no node, or no host: no document made, as for a build parked)
    let deferred = |scope: &mut v8::PinScope<'_, '_>, mut rv: v8::ReturnValue<'_, v8::Value>| {
        let code = v8::Integer::new_from_unsigned(scope, FRAME_DEFERRED).into();
        rv.set(v8::Array::new_with_elements(scope, &[code]).into());
    };
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(1)) else { return deferred(scope, rv) };
    let Some(container) = crate::node_handle::nid_of(scope, args.get(0)) else { return deferred(scope, rv) };
    let doc = crate::node_handle::handle_of(scope, args.get(0))
        // SAFETY: the handle lives while the object, an argument, does.
        .and_then(|ptr| unsafe { ptr.as_ref() }.document(scope))
        .and_then(|d| crate::node_handle::nid_of(scope, d.into()));
    let initial = args.get(2).is_true();
    let defer = args.get(3).is_true() && !initial;
    let cid = realm_id(scope);
    // (…none past the nesting limit, nothing fetched for it: navigables.rs `MAX_FRAME_DEPTH`)
    if realm(scope, cid).realm_tree(cid).1 >= crate::navigables::MAX_FRAME_DEPTH {
        let code = v8::Integer::new_from_unsigned(scope, FRAME_KEPT).into();
        return rv.set(v8::Array::new_with_elements(scope, &[code]).into());
    }
    if let Ok(answer) = frame_response(scope, host, cid, container, doc, initial, defer) {
        rv.set(answer);
    }
}

// The response, as the build's source has it.
struct Response<'s> {
    url: String,
    body: v8::Local<'s, v8::Value>,
    content_type: String,
    // (…its Content-Type as it came, none where it has none: what an `<object>`'s resource type is determined by)
    supplied: Option<String>,
    javascript: Option<String>,
    client_id: Option<String>,
    referrer: Option<String>,
    policy: Option<String>,
    refresh: Option<String>,
    link: Option<String>,
    csp: Option<String>,
    origin_agent_cluster: bool,
    last_modified: Option<f64>,
    language: Option<String>,
    reporting_endpoints: Option<String>,
    status: Option<u32>,
    // How it came, as the document's timing has it (navigation_timing.rs) — none a document of no fetch.
    fetched: Option<Fetched>,
    // (…a network error's: no response, its document an error document of a new opaque origin — HTML "create a document
    // for inline content", as a top-level one's is — and a PDF's, its viewer's document made by those steps too)
    opaque: bool,
    came: Came,
    // (…how long after now the response is in, `FRAME_LATER`'s)
    later: f64,
}
// What the response comes to: a document of its body; a viewer's (a PDF's); none — a 204's, a download's — its navigable
// left at its initial about:blank one; or no response at all, a network error.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Came {
    Document,
    Viewer,
    NoDocument,
    NetworkError,
}

#[allow(clippy::too_many_arguments)]
fn frame_response<'s>(scope: &mut v8::PinScope<'s, '_>, host: v8::Local<'_, v8::Function>, cid: i32, container: NodeId, doc: Option<NodeId>, initial: bool, defer: bool) -> Result<v8::Local<'s, v8::Value>, Terminated> {
    let code = |scope: &mut v8::PinScope<'s, '_>, code: u32, detail: f64| {
        let first = v8::Integer::new_from_unsigned(scope, code).into();
        if matches!(code, FRAME_LATER | FRAME_PLUGIN) {
            let detail = v8::Number::new(scope, detail).into();
            return v8::Array::new_with_elements(scope, &[first, detail]).into();
        }
        v8::Array::new_with_elements(scope, &[first]).into()
    };
    // (…an `<object>`'s or an `<embed>`'s resource, not fetched yet, waits for one not rendered to be)
    let plugin = !initial && realm(scope, cid).frame_nav_has(container, RESOURCE_NAV);
    if plugin && !realm(scope, cid).frame_response_held(container) && crate::plugins::waits(scope, cid, container) {
        realm(scope, cid).set_frame_nav(container, RESOURCE_NAV, false);
        return Ok(code(scope, FRAME_PLUGIN, 0.0));
    }
    let (source, reload) = if initial { (FrameSource::None, false) } else { realm(scope, cid).frame_source(container, doc) };
    let empty = v8::String::empty(scope).into();
    let mut r = Response { url: String::new(), body: empty, content_type: "text/html".to_owned(), supplied: None, fetched: None, javascript: None, client_id: None, referrer: None, policy: None, refresh: None, link: None, csp: None, origin_agent_cluster: false, last_modified: None, language: None, reporting_endpoints: None, status: None, opaque: false, came: Came::Document, later: 0.0 };
    let (carried, srcdoc) = (matches!(source, FrameSource::Navigation(_)), matches!(source, FrameSource::Srcdoc(_)));
    let mut error_document: Option<ErrorDocument> = None;
    // (…a `data:` or `blob:` URL's this document's Content Security Policy blocks a network error, as one the host fetches
    // comes to: `navigate`)
    let source_blank = matches!(source, FrameSource::None | FrameSource::About(_));
    let blocked = local_url(&source).filter(|url| crate::csp::frame_blocked(scope, cid, url, container));
    realm(scope, cid).set_frame_nav(container, ERROR_LOADED, blocked.is_some());
    match source {
        _ if blocked.is_some() => {
            (r.opaque, r.came) = (true, Came::NetworkError);
            r.url = blocked.unwrap_or_default();
        }
        // (…a scripted navigation's: its response's as it carried it)
        FrameSource::Navigation(content) => {
            r.url = String::from_utf16_lossy(&content.url);
            r.fetched = Some(Fetched::local(content.bytes.len()));
            r.body = crate::dom::u8_array(scope, content.bytes);
            let content_type = String::from_utf16_lossy(&content.content_type);
            if !content_type.is_empty() {
                r.supplied = Some(content_type.clone());
                r.content_type = content_type;
            }
            if let Some((policy, csp)) = content.policies {
                (r.policy, r.csp) = (Some(policy), csp);
            }
        }
        FrameSource::Srcdoc(text_of) => r.body = text(scope, &text_of),
        // (…its initial about:blank document's referrer its creator's URL, this document's: HTML "create a new browsing
        // context and document")
        FrameSource::None => r.referrer = Some(realm(scope, cid).location.href().to_owned()).filter(|s| !s.is_empty()),
        // (…an about: URL no resource the network has: Fetch's scheme fetch answers about:blank with an empty document and
        // any other with a network error, an empty document too, of a new opaque origin — the URL the document's, its
        // fragment for :target)
        FrameSource::About(url) => {
            // (…its path exactly "blank" — Fetch "scheme fetch" compares the path, not ASCII case-insensitively — the
            // scheme the parser lowercases: `about:BLANK` an error document)
            let path = url.split(['?', '#']).next().unwrap_or_default();
            if !(path.get(..6).is_some_and(|s| s.eq_ignore_ascii_case("about:")) && path.get(6..) == Some("blank")) {
                (r.opaque, r.came) = (true, Came::NetworkError);
            }
            r.url = url;
        }
        // (…a data: URL its own response, its MIME type `text/plain;charset=US-ASCII` where it names none — a malformed
        // one a network error, the empty document; one of a type that makes no document (mime.rs `load`) a download,
        // which the host saves as it does a fetched one's, the frame left at the one it is at; a PDF its viewer's inline
        // content, an empty document of a new opaque origin — and a blob: URL
        // the blob's bytes, kept as the document loaded last, which a reload of it revoked by then loads again: HTML keeps
        // the blob alive for the document)
        FrameSource::Data(url) => match crate::data_url::process(&url) {
            Some((mime, bytes)) if !plugin && crate::mime::load(Some(&mime), &bytes) == crate::mime::Load::Download => {
                r.url = url;
                match navigate(scope, host, cid, container, reload, defer, &mut r)? {
                    FRAME_BUILD => {}
                    other => return Ok(code(scope, other, r.later)),
                }
            }
            Some((mime, bytes)) if crate::mime::load(Some(&mime), &bytes) == crate::mime::Load::Inline => {
                (r.opaque, r.came) = (true, Came::Viewer);
                r.url = url;
            }
            parsed => {
                if let Some((mime, bytes)) = parsed {
                    r.fetched = Some(Fetched::local(bytes.len()));
                    r.body = crate::dom::u8_array(scope, bytes);
                    r.supplied = Some(mime.clone());
                    r.content_type = mime;
                } else {
                    r.came = Came::NetworkError;
                }
                r.url = url;
            }
        },
        FrameSource::Blob(url) => {
            let response = crate::subresource_obtain::scheme_response(scope, host, &url)?;
            if let Some((bytes, content_type)) = response {
                r.fetched = Some(Fetched::local(bytes.len()));
                let content_type = if content_type.is_empty() { "text/html".to_owned() } else { content_type };
                let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
                let content = Content { url: units(&url), bytes: bytes.clone(), content_type: units(&content_type), policies: None };
                realm(scope, cid).keep_frame_loaded(container, content);
                r.body = crate::dom::u8_array(scope, bytes);
                r.content_type = content_type;
            } else {
                (r.opaque, r.came) = (true, Came::NetworkError);
            }
            r.url = url;
        }
        // (…a javascript: URL's document the initial about:blank one, the script it runs run in the frame's realm once
        // its parent and top are wired, a string result replacing the document: HTML "evaluate a javascript: URL" — none
        // where this document's Content Security Policy blocks it, the initial about:blank all there is)
        FrameSource::Javascript(url) => {
            let parsed = realm(scope, cid).frame_place(container).is_some();
            r.javascript = crate::javascript_urls::allowed(scope, cid, &url, Some(container), parsed).map(|url| crate::url_ops::javascript_url_source(&url));
            // (…nothing in a frame the default Trusted Types policy took out of its document as it was asked: Chrome)
            if !realm(scope, cid).is_connected(container) {
                return Ok(code(scope, FRAME_KEPT, 0.0));
            }
            r.url = url;
        }
        FrameSource::Fetch(url) => {
            r.url = url;
            match navigate(scope, host, cid, container, reload, defer, &mut r)? {
                FRAME_BUILD => {}
                other => return Ok(code(scope, other, r.later)),
            }
            if r.came == Came::NetworkError && defer && !plugin {
                let arena = realm(scope, cid);
                let error = ErrorDocument { url: r.url.clone(), target: arena.take_frame_target(container), source: arena.take_frame_source(container) };
                arena.take_frame_src_url(container);
                arena.keep_error_document(container, error);
                return Ok(code(scope, FRAME_ERROR, 0.0));
            }
        }
        // (…the error document a commit's build left to be made as the frame's window is read: `FRAME_ERROR`)
        FrameSource::ErrorDocument(error) => {
            (r.opaque, r.came) = (true, Came::NetworkError);
            r.url = error.url.clone();
            error_document = Some(error);
        }
    }
    // What an `<object>` or an `<embed>` shows of it: a document, or something else, and the element has no navigable.
    let mut done = 0;
    if plugin {
        use crate::plugins::Shown;
        realm(scope, cid).set_frame_nav(container, RESOURCE_NAV, false);
        let shown = match r.came {
            Came::NetworkError => Shown::Unreachable,
            Came::NoDocument => Shown::Document,
            Came::Document if source_blank => Shown::Document,
            Came::Document | Came::Viewer => {
                let body = crate::subresource_obtain::view_bytes(scope, r.body).unwrap_or_default();
                realm(scope, cid).get(container).map_or(Shown::Nothing, |n| crate::plugins::shown(n, r.status, r.supplied.as_deref(), &body))
            }
        };
        let document = matches!(shown, Shown::Document);
        done = crate::plugins::shows(scope, cid, container, shown);
        if !document {
            return Ok(code(scope, FRAME_PLUGIN, f64::from(done)));
        }
    }
    // The document's origins and sandboxing flags, as this realm — its creator's — makes them.
    let arena = realm(scope, cid);
    // (…what its initial about:blank document takes of the container as the container stands, which leaves the
    // navigation its own: HTML "create a new child navigable")
    let target = match &error_document {
        Some(error) => error.target.clone(),
        None if initial => arena.frame_target(container),
        None => arena.take_frame_target(container),
    };
    // (…and the policy container of the document that began its navigation, where another than this one did: a sibling
    // frame's script, a link targeting it — or this one's own as it did, a `<meta>` having changed it since —
    // `take_frame_source` — which a document of a local URL clones; the CSP-derived
    // sandboxing of the policy container document_init.rs settles on is the document's own to take as it is made:
    // document_init.rs `documentCreate`)
    let source = match error_document {
        Some(error) => error.source,
        None if initial => arena.frame_creator(container),
        None => arena.take_frame_source(container),
    };
    let mut created = crate::realm_location::frame_origins(arena, cid, &r.url, target.sandbox.as_deref(), r.csp.as_deref());
    if r.opaque {
        created.document = Some("null".to_owned());
    }
    // The response is in: the URL the navigation started with let go of — and the entry it takes up, whose classic history
    // API state the document starts with and whose controls' state it is given (v8_runtime.rb `load_frame_document`).
    let mut restores = None;
    if !initial {
        arena.take_frame_src_url(container);
        restores = arena.take_frame_restores(container);
    }
    // The URL its location reports — about:srcdoc for a srcdoc, about:blank for none and for a javascript: URL's, whose
    // result's document keeps its initial one's — and the base URL an about: one inherits from its creator, this
    // realm's document.
    let href = if !carried && srcdoc {
        format!("about:srcdoc{}", arena.frame_srcdoc_fragment(container))
    } else if !carried && (r.url.is_empty() || r.javascript.is_some()) {
        "about:blank".to_owned()
    } else {
        r.url.clone()
    };
    let about = href.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("about:"));
    let base = arena.realm_document(cid).filter(|_| about).map(|doc| arena.document_base_url(doc));
    // (…a document of a local URL made of no response's policy container but the one of the document that initiated it —
    // HTML "determine navigation params policy container": a carried one's that it carried, else this one's, its
    // container's: document_init.rs `policy_container` — which a navigation of any other URL has no use for)
    let local = ["about:", "blob:", "data:"].iter().any(|scheme| href.get(..scheme.len()).is_some_and(|p| p.eq_ignore_ascii_case(scheme)));
    let source = if local {
        let (policy, csp) = (r.policy.take(), r.csp.take());
        policy.map(|policy| (policy, csp)).or(source)
    } else {
        None
    };
    let response = [
        v8::null(scope).into(),
        text_or_null(scope, r.csp.as_deref()),
        text_or_null(scope, r.policy.as_deref()),
        text_or_null(scope, r.refresh.as_deref()),
        v8::Boolean::new(scope, r.origin_agent_cluster).into(),
        v8::null(scope).into(),
        v8::null(scope).into(),
        match r.last_modified {
            Some(time) => v8::Number::new(scope, time).into(),
            None => v8::null(scope).into(),
        },
        text_or_null(scope, r.language.as_deref()),
        text_or_null(scope, r.reporting_endpoints.as_deref()),
        match r.status {
            Some(status) => v8::Integer::new_from_unsigned(scope, status).into(),
            None => v8::null(scope).into(),
        },
        text_or_null(scope, r.link.as_deref()),
    ];
    // (…whether the document it makes keeps the Window of the one the frame is at: its initial about:blank's, of its
    // origin — HTML "create and initialize a Document object", document_init.rs `keeps_window` — which the bindings load
    // it into where its navigation commits, `reuseFrameRealm`)
    let keeps = match realm(scope, cid).frame_realm(container) {
        Some(active) => crate::realm_location::keeps_window_of(realm(scope, cid), active, &href, r.csp.as_deref(), created.document.as_deref()),
        None => false,
    };
    let source = match source {
        Some((policy, csp)) => {
            let policy = text(scope, &policy);
            let csp = text_or_null(scope, csp.as_deref());
            v8::Array::new_with_elements(scope, &[policy, csp]).into()
        }
        None => v8::null(scope).into(),
    };
    let kind = match &restores {
        _ if reload => NavigationType::Reload,
        Some(_) => NavigationType::BackForward,
        None => NavigationType::Navigate,
    };
    let init = [
        ("navigated", navigated_value(scope, kind, r.fetched.as_ref())),
        ("content_type", text(scope, &r.content_type)),
        ("origin", text_or_null(scope, created.document.as_deref())),
        ("location_origin", text_or_null(scope, created.location)),
        ("about_base", text_or_null(scope, base.as_deref())),
        ("frame_sandbox", v8::Integer::new_from_unsigned(scope, created.sandbox).into()),
        ("frame_policy", text(scope, target.referrer_policy)),
        ("referrer", text_or_null(scope, r.referrer.as_deref())),
        ("initiator", source),
        ("response", v8::Array::new_with_elements(scope, &response).into()),
    ];
    let init = record(scope, &init);
    let (history_state, form_state) = match restores {
        Some((_, data)) => {
            let state = state_or_null(scope, data.state());
            (v8::Array::new_with_elements(scope, &[state]).into(), state_or_null(scope, data.form_state()))
        }
        None => (v8::null(scope).into(), v8::null(scope).into()),
    };
    let load = [
        ("url", text(scope, &href)),
        ("body", r.body),
        ("jsUrlSource", text_or_null(scope, r.javascript.as_deref())),
        ("clientId", text_or_null(scope, r.client_id.as_deref())),
        ("keepsWindow", v8::Boolean::new(scope, keeps).into()),
        ("historyState", history_state),
        ("formState", form_state),
        ("init", init),
    ];
    let load = record(scope, &load);
    let items = [v8::Integer::new_from_unsigned(scope, FRAME_BUILD).into(), v8::Integer::new_from_unsigned(scope, done).into(), load];
    Ok(v8::Array::new_with_elements(scope, &items).into())
}
// An object of no prototype of `fields`.
fn record<'s>(scope: &mut v8::PinScope<'s, '_>, fields: &[(&str, v8::Local<'s, v8::Value>)]) -> v8::Local<'s, v8::Value> {
    let keys: Vec<v8::Local<'_, v8::Name>> = fields.iter().filter_map(|(k, _)| v8::String::new(scope, k).map(Into::into)).collect();
    let values: Vec<_> = fields.iter().map(|&(_, v)| v).collect();
    let null = v8::null(scope).into();
    v8::Object::with_prototype_and_properties(scope, null, &keys, &values).into()
}

// A session history entry's serialized state, null for none.
fn state_or_null<'s>(scope: &mut v8::PinScope<'s, '_>, state: Option<&[u8]>) -> v8::Local<'s, v8::Value> {
    match state {
        Some(state) => crate::dom::u8_array(scope, state.to_vec()),
        None => v8::null(scope).into(),
    }
}

// The `data:` or `blob:` URL a build's `source` is of, its content carried or not — none of any other.
fn local_url(source: &FrameSource) -> Option<String> {
    match source {
        FrameSource::Data(url) | FrameSource::Blob(url) => Some(url.clone()),
        FrameSource::Navigation(content) => Some(String::from_utf16_lossy(&content.url)).filter(|url| url.starts_with("data:") || url.starts_with("blob:")),
        _ => None,
    }
}

// The network's response to the frame's navigation — ONE host call owning the whole chain, a service worker's per hop
// across every window's registrations (a redirect out of one's scope entering another's) with the network after
// (browser.rb `frame_navigation_fetch`) — filed as its Resource Timing entry, and what it says of the document: none
// for a failed navigation (a worker's network error, a redirect loop), the empty document of a new opaque
// origin. A build parked on a worker
// still activating (`FRAME_DEFERRED`) — HTML "Handle Fetch" waits for it — loads nothing and owes no `load`, its replay
// the full build and load; a response that makes no document (a 204 / 205: HTML "navigate" aborted) leaves the frame at
// the document it is at, its navigation over with no `load` (`FRAME_KEPT`) — one with none yet at its initial
// about:blank, Chrome.
// (…`defer`: its server's time, its sleeps as the host counts them — `slept` — the event loop's to come to before the
// response is in, `FRAME_LATER`: Chrome and Firefox run a page's timer due as a frame's server takes its time, and an
// `async` script that lands meanwhile, before the frame's document — csim-bench r13 `rv_tf`, `rv_af`, `e_mix6`)
#[allow(clippy::too_many_arguments)]
fn navigate<'s>(scope: &mut v8::PinScope<'s, '_>, host: v8::Local<'_, v8::Function>, cid: i32, container: NodeId, reload: bool, defer: bool, r: &mut Response<'s>) -> Result<u32, Terminated> {
    let held = realm(scope, cid).take_held_frame_response(container);
    let parked = realm(scope, cid).take_parked_frame_navigation(container);
    let started = match held.as_ref().map(|&(_, started, _)| started).or(parked.map(|(started, _)| started)) {
        Some(started) => started,
        None => now(scope, host)?,
    };
    let arena = realm(scope, cid);
    let dest = crate::frame_navigation::destination(arena, container);
    let policy = arena.frame_referrer_policy(container);
    let sandbox = arena.frame_target(container).sandbox;
    let activated = arena.frame_navigation_activated(container);
    let active = arena.frame_realm(container);
    let reloaded = active.filter(|_| reload);
    // (…a reload's made by the document reloading, referred as its entry's request was: session_history.rs
    // `frame_reload_referrer` — another's by the container's document as it began: frame_navigation.rs `frame_referrer`)
    // (…and one that takes up its session history entry's as that entry's was: `RealmArena::frame_restores`)
    let (referrer, kept_origin) = match reloaded {
        Some(id) => (Some(crate::session_history::frame_reload_referrer(arena, id)), crate::session_history::frame_kept_origin(arena, id)),
        None => match arena.frame_restores(container) {
            Some((_, data)) => (data.referred(true), data.text("origin").map(str::to_owned)),
            None => (Some(arena.frame_referrer(container)), None),
        },
    };
    let embedder = arena.csp_request_check();
    let controlled = crate::dom::dom(scope).arena.sw_may_control_navigation(cid, Some(container));
    // (…the host's request of it, by name: host_fns.rb `frameNavigationFetch`)
    let fields = [
        ("url", text(scope, &r.url)),
        ("reload", v8::Boolean::new(scope, reload).into()),
        ("referrer", match &referrer {
            Some((source, policy)) => {
                let pair = [text(scope, source), text(scope, policy)];
                v8::Array::new_with_elements(scope, &pair).into()
            }
            None => v8::null(scope).into(),
        }),
        ("secureAncestors", v8::Boolean::new(scope, controlled).into()),
        ("dest", text(scope, dest)),
        ("embedder", crate::referrer::csp_check_value(scope, embedder)),
        ("containerRealm", v8::Integer::new(scope, cid).into()),
        ("referrerPolicy", text(scope, policy)),
        ("initiatorRealm", reloaded.map_or_else(|| v8::null(scope).into(), |id| v8::Integer::new(scope, id).into())),
        ("keptOrigin", text_or_null(scope, kept_origin.as_deref())),
        ("sandbox", text_or_null(scope, sandbox.as_deref())),
        ("activated", v8::Boolean::new(scope, activated).into()),
        ("replacesRealm", active.map_or_else(|| v8::null(scope).into(), |id| v8::Integer::new(scope, id).into())),
        ("serverTimed", v8::Boolean::new(scope, defer).into()),
        ("offered", parked.map_or_else(|| v8::null(scope).into(), |(_, at)| v8::Number::new(scope, at).into())),
    ];
    let request = crate::dom::record(scope, &fields).into();
    let (generation, resp, fresh) = match held {
        Some((generation, _, resp)) => (generation, Some(v8::Local::new(scope, resp)), false),
        None => {
            let generation = realm(scope, cid).await_frame_response(container);
            (generation, call(scope, host, H_FRAME_NAVIGATION, &[request])?.map(|resp| v8::Local::new(scope, resp)), true)
        }
    };
    if !realm(scope, cid).frame_response_in(container, generation) {
        return Ok(FRAME_KEPT);
    }
    let resp = resp.and_then(|resp| v8::Local::<v8::Object>::try_from(resp).ok());
    // (…the violations of its hops the host found, before what its container makes of the response: its `load`)
    crate::csp::collect(scope);
    let slept = resp.filter(|_| fresh && defer).and_then(|resp| member(scope, resp, "slept")).and_then(|s| s.number_value(scope)).filter(|ms| *ms > 0.0);
    if let (Some(slept), Some(held)) = (slept, resp) {
        // (…the real time its server took none of the script's that built the frame, as a fetch()'s: agent_clock.rs
        // `agent_excuse`)
        crate::agent_clock::excuse(crate::dom::dom(scope), slept);
        let held = v8::Global::new(scope, v8::Local::<v8::Value>::from(held));
        realm(scope, cid).hold_frame_response(container, generation, started, held);
        r.later = slept;
        return Ok(FRAME_LATER);
    }
    let flag = |scope: &mut v8::PinScope<'_, '_>, k: &str| resp.and_then(|resp| member(scope, resp, k)).is_some_and(|v| v.is_true());
    let no_document = flag(scope, "no_document");
    // (…a network error, at the URL it failed at: its last hop's, HTML "create navigation params by fetching" setting the
    // entry's URL to each a redirect goes on to — Chrome and Firefox, measured 2026-11-01, traverse back to it)
    let failed_at = flag(scope, "error").then(|| resp.and_then(|resp| member(scope, resp, "url")).map(|v| v.to_rust_string_lossy(scope))).flatten();
    let resp = resp.filter(|_| failed_at.is_none());
    if flag(scope, "deferred") {
        // (…shelved with no realm made and no `load`: the replay — or a read of its window meanwhile, which parks it
        // again — builds it, its `load` re-armed to fire then)
        let offered = resp.and_then(|resp| member(scope, resp, "offered")).and_then(|at| at.number_value(scope)).unwrap_or(0.0);
        let arena = realm(scope, cid);
        arena.park_frame_navigation(container, started, offered);
        arena.set_frame_nav(container, DEFERRED_SW, true);
        arena.set_frame_nav(container, LOAD_FIRED, false);
        return Ok(FRAME_DEFERRED);
    }
    // (…its entry the frame's — an `iframe` / `frame` initiator's — named by the URL it asked for, a network error's too:
    // resource-timing iframe-failed-commit — a 204's and a 205's its response's; none a download's, handed off: Chrome
    // and Firefox)
    let entry = v8::Object::new(scope);
    let leg = resp.and_then(|resp| member(scope, resp, "worker")).and_then(|leg| WorkerLeg::of(scope, leg)).map(|leg| leg.after(started));
    let answered = resp.and_then(|resp| member(scope, resp, "answered")).unwrap_or_else(|| v8::undefined(scope).into());
    let resp_value: v8::Local<v8::Value> = resp.map_or_else(|| v8::null(scope).into(), Into::into);
    let fields = [
        ("name", text(scope, &r.url)),
        ("kind", v8::Integer::new_from_unsigned(scope, crate::resource_timing::J_FRAME).into()),
        ("nid", v8::Number::new(scope, container.to_f64()).into()),
        ("startTime", v8::Number::new(scope, started).into()),
        ("resp", resp_value),
        ("worker", WorkerLeg::value(scope, leg)),
        ("answered", answered),
    ];
    for (k, v) in fields {
        let k = text(scope, k);
        entry.set(scope, k, v);
    }
    if !flag(scope, "download") {
        call(scope, host, H_FILE, &[entry.into()])?;
    }
    if no_document {
        let arena = realm(scope, cid);
        arena.take_frame_history_url(container);
        arena.supersede_frame_nav(container);
        call(scope, host, H_LOAD_BLOCKER_SETTLED, &[])?;
        let arena = realm(scope, cid);
        if arena.frame_nav_has(container, COMMIT_PENDING) {
            arena.set_frame_nav(container, COMMIT_PENDING, false);
            return Ok(FRAME_KEPT);
        }
        (r.came, r.url) = (Came::NoDocument, "about:blank".to_owned());
        r.body = crate::dom::u8_array(scope, Vec::new());
        return Ok(FRAME_BUILD);
    }
    let Some(resp) = resp else {
        (r.opaque, r.came) = (true, Came::NetworkError);
        realm(scope, cid).set_frame_nav(container, ERROR_LOADED, true);
        if let Some(url) = failed_at {
            r.url = url;
        }
        return Ok(FRAME_BUILD);
    };
    let string = |scope: &mut v8::PinScope<'_, '_>, k: &str| member(scope, resp, k).map(|v| v.to_rust_string_lossy(scope)).filter(|s| !s.is_empty());
    r.fetched = member(scope, resp, "navigated").and_then(|facts| v8::Local::<v8::Array>::try_from(facts).ok()).and_then(|facts| navigated_of(scope, facts).1);
    r.status = member(scope, resp, "status").and_then(|v| v.uint32_value(scope));
    r.client_id = string(scope, "resulting_client_id");
    r.referrer = string(scope, "referrer");
    // (…its bytes — a pure-ASCII text body comes without them, its text its bytes)
    r.body = match member(scope, resp, "body_bytes") {
        Some(bytes) => bytes,
        None => {
            let body = string(scope, "body").unwrap_or_default();
            crate::dom::u8_array(scope, body.into_bytes())
        }
    };
    // (…its URL the one its last request was made of, a redirect's or that of https in its place (mixed_content.rs), as the URL
    // parser serializes it; its headers by name, ASCII case-insensitively)
    if let Some(url) = string(scope, "url") {
        let parsed = ada_url::Url::parse(&url, None).ok().map(|u| u.href().to_owned());
        r.url = parsed.unwrap_or(url);
    }
    if let Some(headers) = member(scope, resp, "headers").and_then(|h| v8::Local::<v8::Object>::try_from(h).ok()) {
        // (…read as the host's responses are: response_headers.rs `ResponseFields`, document_init.rs)
        let fields = crate::response_headers::ResponseFields::of_document(|name| crate::fetch_rules::response_header(scope, headers, name));
        (r.csp, r.refresh, r.link, r.origin_agent_cluster, r.last_modified, r.language, r.reporting_endpoints) =
            (fields.csp, fields.refresh, fields.link, fields.origin_agent_cluster, fields.last_modified, fields.language, fields.reporting_endpoints);
        r.policy = fields.referrer_policy.map(str::to_owned);
        if let Some(content_type) = fields.content_type {
            r.supplied = Some(content_type.clone());
            r.content_type = content_type;
        }
    }
    // (…the type its body said, where it did — MIME Sniffing's computed one: navigation_fetch.rs `sniff` — over the
    // header's)
    if let Some(sniffed) = string(scope, "document_type") {
        r.content_type = sniffed;
    }
    // (…a PDF its viewer's document for inline content that doesn't have a DOM: an empty `text/html` one of a new opaque
    // origin and of no policy the response sets — HTML "load a document")
    if flag(scope, "inline") {
        r.body = crate::dom::u8_array(scope, Vec::new());
        r.content_type = "text/html".to_owned();
        (r.csp, r.policy, r.refresh, r.link, r.origin_agent_cluster, r.last_modified, r.language, r.reporting_endpoints) = (None, None, None, None, false, None, None, None);
        (r.opaque, r.came) = (true, Came::Viewer);
    }
    Ok(FRAME_BUILD)
}

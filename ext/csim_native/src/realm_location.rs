// A realm's URL — its document's, which its `Location` reflects (HTML §7.2.4: a Location object's url is its relevant
// document's URL) — as the parts each of the Location's getters reads (url_ops.rs `parts`' order), the origin a frame
// whose URL is opaque reports for it instead (`location.origin` "null" where the document's own origin is its
// parent's), and its document's target fragment: the fragment a load, a fragment navigation or a traversal scrolled to
// — not a history API URL change, which keeps it — from which `:target` resolves (HTML "the indicated part of the
// document"). And its document's origin where that is no origin of its URL's (`documentOrigin`): an opaque-URL frame's
// (about:blank, srcdoc, javascript:) is its creator's, a document sandboxed without allow-same-origin's an opaque one —
// and the key its origin is matched by (`originKey`), which for an opaque origin is the realm's own unless it inherited
// one. The realm's for as long as it lives: a page load sets each anew.

use crate::dom::{dom, nid_arg, realm, realm_id, register, NodeId, RealmArena};
use crate::url_ops::{PART_HASH as HASH, PART_HREF as HREF, PART_ORIGIN as ORIGIN, PART_PATHNAME as PATHNAME, PART_SEARCH as SEARCH};

pub(crate) struct RealmLocation {
    parts: [String; ORIGIN + 1],
    origin_override: Option<String>,
    // (…none until something scrolled to one: the URL's own fragment is it until then)
    target_hash: Option<String>,
    document_origin: Option<String>,
    origin_key: Option<String>,
    // Its origin's domain (HTML §7.5.1: a tuple origin's, null until a `document.domain` write sets it) — and which
    // origin it is, by a number of its own (`ORIGINS`): an origin is a record a document that inherited it shares with
    // its creator (an about:blank frame's, its parent's), its domain one for them all — a frame made before its parent's
    // write reads the domain it set (Chrome and Firefox, measured).
    domain: Option<String>,
    origin_record: u64,
    // Its document's active sandboxing flag set (sandbox.rs), which every frame it makes inherits — its origin a NEW
    // opaque one where that has the sandboxed origin flag.
    pub(crate) sandbox: u32,
    // Its document's internal ancestor origin objects list (`ancestor_origins`): each one's serialization, and the key it is
    // matched by, none for a masked one's new opaque origin.
    ancestors: Vec<(String, Option<String>)>,
    // Whether its browsing context group is cross-origin isolated (`setCrossOriginIsolation`), and whether its agent
    // cluster is keyed by its origin, not its site, once its document's agent is obtained (`origin_keyed_cluster`) — and
    // a worker's agent cluster key, the one the host gives it (`setAgentClusterKey`): a dedicated one's its owner's, a
    // shared or service one's its own.
    cross_origin_isolated: bool,
    // …and, a worker's, whether it is a secure context, as its owner's is (HTML "is a secure context"; `setWorkerSecure`),
    // a service worker's always — a window's its top-level document's to say (navigables.rs `secure_context`).
    pub(crate) worker_secure: Option<bool>,
    origin_keyed: Option<bool>,
    cluster_key: Option<String>,
    // The browsing context group its window is of, and its window's own name (`setBrowsingContextGroup`): the page's, or
    // a window's `window.open` made in the isolate — one its page left since keeping its own (v8_runtime.rb
    // `window_group`) — which its agent cluster is keyed by and a name it looks up is found in (navigables.rs
    // `find_navigable`).
    pub(crate) group: (String, String),
}

// The number the last origin record was given (`origin_record`), one count across the process.
static ORIGINS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn new_origin_record() -> u64 {
    ORIGINS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

// A realm's URL until a document of its own sets one: a page reads `location.href` at module time.
const INITIAL_URL: &str = "http://www.example.com/";

impl Default for RealmLocation {
    fn default() -> Self {
        let url = ada_url::Url::parse(INITIAL_URL, None).expect("the initial URL parses");
        RealmLocation {
            parts: crate::url_ops::texts(&url),
            origin_override: None,
            target_hash: None,
            document_origin: None,
            origin_key: None,
            domain: None,
            origin_record: new_origin_record(),
            sandbox: 0,
            ancestors: Vec::new(),
            cross_origin_isolated: false,
            worker_secure: None,
            origin_keyed: None,
            cluster_key: None,
            group: Default::default(),
        }
    }
}

impl RealmLocation {
    // The realm's URL, serialized.
    pub(crate) fn href(&self) -> &str {
        &self.parts[HREF]
    }
    // The realm's URL is `href` — where it is no URL, `href` its serialization, of a root path and no query nor fragment,
    // the rest as it was.
    pub(crate) fn set_url(&mut self, href: &str) {
        match ada_url::Url::parse(href, None) {
            Ok(url) => self.parts = crate::url_ops::texts(&url),
            Err(_) => {
                self.parts[HREF] = href.to_owned();
                self.parts[PATHNAME] = "/".to_owned();
                self.parts[SEARCH].clear();
                self.parts[HASH].clear();
            }
        }
    }
    // Its document's URL is `url`, which the document open steps take from the entry document: its location's, its
    // location's origin that URL's — its document's origin unchanged, pinned where it followed its URL (WPT
    // crbug-583445-regression: an about:blank URL taken so must not make the document its parent's origin).
    pub(crate) fn take_document_url(&mut self, url: &str) {
        if self.origin() != "null" {
            self.document_origin = Some(self.origin().to_owned());
        }
        self.set_url(url);
        self.origin_override = None;
    }
    // The serialization of its document's origin: its own where it was given one, else its location's — "null" for an
    // opaque one.
    pub(crate) fn origin(&self) -> &str {
        self.document_origin.as_deref().unwrap_or(self.url_origin())
    }
    // …and its location's: its URL's origin — a creator's, where it inherited one (about:blank) — whatever a sandbox
    // made of its document's: the host it was served from.
    pub(crate) fn url_origin(&self) -> &str {
        self.origin_override.as_deref().unwrap_or(&self.parts[ORIGIN])
    }
    // Its document's origin is `text`: an origin's serialization, "null" a new opaque one (sandboxed), `null|<key>` an
    // opaque one inherited with its key (an opaque creator's frame's) — none: its location's.
    pub(crate) fn set_document_origin(&mut self, text: Option<String>) {
        match text.as_deref().and_then(|t| t.strip_prefix("null|")) {
            Some(key) => {
                self.origin_key = Some(key.to_owned());
                self.document_origin = Some("null".to_owned());
            }
            None => self.document_origin = text,
        }
    }
    // Its origin's effective domain (`effective_domain`).
    pub(crate) fn effective_domain(&self) -> Option<String> {
        effective_domain(self.origin(), self.domain.as_deref())
    }
    // Its document's sandboxing is `flags` — its origin a new opaque one where they have the sandboxed origin flag.
    pub(crate) fn set_sandbox(&mut self, flags: u32) {
        self.sandbox = flags;
        if self.sandboxed_origin() {
            self.document_origin = Some("null".to_owned());
        }
    }
    // Whether its browsing context group is cross-origin isolated (`setCrossOriginIsolation`): a structured clone within
    // its agent shares its SharedArrayBuffers (clone.rs).
    pub(crate) fn cross_origin_isolated(&self) -> bool {
        self.cross_origin_isolated
    }
    // Whether its document's origin is a new opaque one its sandboxing made.
    pub(crate) fn sandboxed_origin(&self) -> bool {
        self.sandbox & crate::sandbox::ORIGIN != 0
    }
    // The key its origin is matched by — what a BroadcastChannel is scoped to, a postMessage's target origin matched
    // against: a tuple origin's serialization, an opaque one's a token of the realm `cid` that has it (its own, made
    // the first time it is asked, unless it inherited one), so two unrelated opaque origins never match.
    // …as far as it is known, none made: none for an opaque one no key was made of yet (which no other realm shares).
    pub(crate) fn known_origin_key(&self) -> Option<&str> {
        self.origin_key.as_deref().or_else(|| Some(self.origin()).filter(|&origin| origin != "null"))
    }
    pub(crate) fn origin_key(&mut self, cid: i32) -> String {
        if let Some(key) = &self.origin_key {
            return key.clone();
        }
        let origin = self.origin();
        if origin != "null" {
            return origin.to_owned();
        }
        self.origin_key.insert(opaque_origin_key(format!("realm{cid}"))).clone()
    }
    // The key of the agent cluster the realm is of (HTML "obtain a similar-origin window agent"), in browsing context
    // group `group` of window `window` (the Dom's): its origin's site — its origin where the cluster is origin-keyed
    // (`keyed`: `origin_keyed_cluster`), an opaque origin its own key, its window's (an opaque key is the isolate's
    // alone) — what a WebAssembly.Module serialized in one is read back by in another of it alone.
    fn agent_cluster_key(&mut self, cid: i32, (group, window): (&str, &str), keyed: bool) -> String {
        let key = self.origin_key(cid);
        if is_opaque_origin_key(&key) {
            return format!("{window}|{key}");
        }
        let key = if keyed { key } else { site(&key).unwrap_or(key) };
        format!("{group}|{key}")
    }
    // Its document's ancestor origins list: its ancestors' origins, serialized, the nearest first.
    pub(crate) fn ancestor_origins(&self) -> Vec<String> {
        self.ancestors.iter().map(|(origin, _)| origin.clone()).collect()
    }
    // The fragments to look for the target element by: the target fragment as it stands, then percent-decoded and UTF-8
    // decoded (the one when they say the same) — none for an empty fragment.
    fn target_fragments(&self) -> Vec<String> {
        let hash = self.target_hash.as_deref().unwrap_or(&self.parts[HASH]);
        let raw = hash.strip_prefix('#').unwrap_or(hash);
        if raw.is_empty() {
            return Vec::new();
        }
        fragment_names(raw)
    }
    // Whether the target fragment is the URL's still: a `pushState` since moves the URL alone.
    pub(crate) fn is_at_target(&self) -> bool {
        self.target_hash.as_ref().is_none_or(|hash| *hash == self.parts[HASH])
    }
}

// The names an element is looked for by for a URL's `fragment`: as it stands, then decoded.
pub(crate) fn fragment_names(fragment: &str) -> Vec<String> {
    let decoded = percent_encoding::percent_decode_str(fragment).decode_utf8_lossy();
    if decoded == fragment { vec![fragment.to_owned()] } else { vec![fragment.to_owned(), decoded.into_owned()] }
}

impl RealmArena {
    // Whether realm `realm`'s document's sandboxing has `flag` (sandbox.rs).
    pub(crate) fn sandboxed(&self, realm: i32, flag: u32) -> bool {
        self.realm_state(realm).is_some_and(|s| s.location.sandbox & flag != 0)
    }
    // The realm's target fragment is `hash` (none: the one it has) — and its document `doc`'s target, given one in the
    // arena, the element it indicates.
    fn retarget(&mut self, doc: Option<NodeId>, hash: Option<String>) {
        if hash.is_some() {
            self.location.target_hash = hash;
        }
        if let Some(doc) = doc {
            let fragments = self.location.target_fragments();
            self.set_target(doc, fragments);
        }
    }
    // …and the URL's own again, a script having written its document anew.
    pub(crate) fn retarget_to_url(&mut self, doc: NodeId) {
        self.location.target_hash = None;
        self.retarget(Some(doc), None);
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "locationPart", location_part);
    register(scope, ns, "setLocationURL", set_location_url);
    register(scope, ns, "setTargetHash", set_target_hash);
    register(scope, ns, "scrollToFragment", scroll_to_fragment_op);
    register(scope, ns, "documentOrigin", document_origin);
    register(scope, ns, "opaqueOriginCause", opaque_origin_cause);
    register(scope, ns, "frameOrigins", frame_origins_op);
    register(scope, ns, "keepsWindowFor", keeps_window_for);
    register(scope, ns, "windowOpenedBlank", window_opened_blank);
    register(scope, ns, "documentCommitOrder", document_commit_order);
    register(scope, ns, "pageSandbox", page_sandbox);
    register(scope, ns, "sandboxed", sandboxed_op);
    register(scope, ns, "originKey", origin_key);
    register(scope, ns, "originStorageKey", origin_storage_key);
    register(scope, ns, "realmOrigin", realm_origin);
    register(scope, ns, "realmOriginKey", realm_origin_key);
    register(scope, ns, "originsSameSite", origins_same_site);
    register(scope, ns, "sameOriginDomainRealm", same_origin_domain_realm);
    register(scope, ns, "forgetOrigins", forget_origins);
    register(scope, ns, "setOriginKey", set_origin_key);
    register(scope, ns, "crossOriginIsolated", cross_origin_isolated_op);
    register(scope, ns, "setCrossOriginIsolation", set_cross_origin_isolation);
    register(scope, ns, "setWorkerSecure", set_worker_secure);
    register(scope, ns, "originAgentCluster", origin_agent_cluster);
    register(scope, ns, "setAgentClusterKey", set_agent_cluster_key);
    register(scope, ns, "setBrowsingContextGroup", set_browsing_context_group);
    register(scope, ns, "browsingContextGroup", browsing_context_group);
    register(scope, ns, "effectiveDomain", effective_domain_op);
    register(scope, ns, "setDomain", set_domain_op);
    let domain_writes = crate::dom::dom(scope).arena.domain_writes.store();
    crate::dom::view_word(scope, ns, "domainWrites", domain_writes);
}

// __dom.documentOrigin() -> the serialization of the calling realm's document's origin (`RealmLocation::origin`).
fn document_origin(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let origin = realm(scope, cid).location.origin().to_owned();
    rv.set(v8::String::new(scope, &origin).unwrap().into());
}
// __dom.opaqueOriginCause() -> why the calling realm's document's origin is opaque, as a refusal of its storage or its
// cookies tells it: it is not (OPAQUE_NONE), its document is sandboxed — first, whatever its URL — its URL is a `data:`
// one's, it inherited one (an about:blank frame of a `data:` document).
const OPAQUE_NONE: u32 = 0;
const OPAQUE_SANDBOXED: u32 = 1;
const OPAQUE_DATA_URL: u32 = 2;
const OPAQUE_INHERITED: u32 = 3;
fn opaque_origin_cause(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let location = &realm(scope, cid).location;
    let cause = if location.origin() != "null" {
        OPAQUE_NONE
    } else if location.sandboxed_origin() {
        OPAQUE_SANDBOXED
    } else if location.href().get(..5).is_some_and(|s| s.eq_ignore_ascii_case("data:")) {
        OPAQUE_DATA_URL
    } else {
        OPAQUE_INHERITED
    };
    rv.set_uint32(cause);
}

// What a document realm `cid`'s document creates is seeded with before it loads: its sandboxing flag set (sandbox.rs),
// and its two origins, None for each it takes from its URL —
//   its document's (HTML "determine the origin"): a new opaque one ("null") where its sandboxing has the sandboxed
//   origin flag; else, inherited from this document — an opaque one with its key (`null|<key>`), which no serialization
//   carries — for an about: or javascript: URL, or a blob: URL this realm made (the origin of the document that made
//   it); else its URL's;
//   its location's (`location.origin`): "null" for an opaque URL — about:, javascript:, none — though the document's is
//   inherited; else its URL's, sandboxed or not.
#[derive(Debug, PartialEq)]
pub(crate) struct Creation {
    pub(crate) document: Option<String>,
    pub(crate) location: Option<&'static str>,
    pub(crate) sandbox: u32,
}
fn creation(arena: &mut RealmArena, cid: i32, url: &str, sandbox: u32) -> Creation {
    let scheme = |s: &str| url.get(..s.len()).is_some_and(|p| p.eq_ignore_ascii_case(s));
    let opaque_url = url.is_empty() || scheme("about:") || scheme("javascript:");
    let own_blob = scheme("blob:") && arena.blob_urls.made_by(url, cid);
    let location = &mut arena.location;
    let document = if sandbox & crate::sandbox::ORIGIN != 0 {
        Some("null".to_owned())
    } else if opaque_url || own_blob {
        let origin = location.origin().to_owned();
        Some(if origin == "null" { format!("null|{}", location.origin_key(cid)) } else { origin })
    } else {
        None
    };
    Creation { document, location: opaque_url.then_some("null"), sandbox }
}
// …a frame's, loading `url` ('' for none: about:blank), its container's `sandbox` attribute `sandbox` and its response's
// Content-Security-Policy `csp` (None for none): sandboxed by either, and by this document, whose flags every frame it
// makes takes on (HTML "determine the creation sandboxing flags") — the top-level document's origin's doing where the
// attribute, or this document's own sandboxing, is of a document of that origin.
pub(crate) fn frame_origins(arena: &mut RealmArena, cid: i32, url: &str, sandbox: Option<&str>, csp: Option<&str>) -> Creation {
    let inherited = arena.location.sandbox;
    let mut flags = inherited | crate::sandbox::sandboxing(csp, sandbox);
    if (sandbox.is_some() || inherited != 0) && arena.of_top_level_origin(cid) {
        flags |= crate::sandbox::BY_TOP_LEVEL_ORIGIN;
    }
    creation(arena, cid, url, flags)
}
// …and an about:blank popup's: sandboxed as this document is where its sandbox propagates to the auxiliary browsing
// contexts it opens — no `allow-popups-to-escape-sandbox` — else not at all, its origin then this document's.
pub(crate) fn popup_origins(arena: &mut RealmArena, cid: i32) -> Creation {
    let flags = crate::sandbox::popup_flags(arena.location.sandbox);
    creation(arena, cid, "", flags)
}
// `[document, location, sandbox]` of a `Creation`, each origin null for its URL's, then the referrer policy `policy` of its
// container.
fn creation_value<'s>(scope: &mut v8::PinScope<'s, '_>, created: Creation, policy: &str) -> v8::Local<'s, v8::Value> {
    let mut items: Vec<v8::Local<v8::Value>> = Vec::new();
    for text in [created.document.as_deref(), created.location] {
        items.push(match text.and_then(|t| v8::String::new(scope, t)) {
            Some(t) => t.into(),
            None => v8::null(scope).into(),
        });
    }
    items.push(v8::Integer::new_from_unsigned(scope, created.sandbox).into());
    items.push(v8::String::new(scope, policy).unwrap().into());
    v8::Array::new_with_elements(scope, &items).into()
}
// __dom.frameOrigins(containerNid, url) -> `frame_origins` of the document the container's navigation makes at `url`, of
// what the navigation took of the container as it began — which that document takes (`take_frame_target`).
fn frame_origins_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(container) = nid_arg(scope, &args, 0) else { return };
    let url = args.get(1).to_rust_string_lossy(scope);
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let target = arena.take_frame_target(container);
    let created = frame_origins(arena, cid, &url, target.sandbox.as_deref(), None);
    let value = creation_value(scope, created, target.referrer_policy);
    rv.set(value);
}
// The origins and sandboxing (`Creation`) of the about:blank document a navigation the document of realm `initiator`
// began makes in the navigable whose document is realm `navigable`'s (a reload of an about:blank popup, its `location`
// set to about:blank — by itself or by its opener): its origin the initiator's (HTML "navigate": a URL matching
// about:blank takes the initiator origin), its sandboxing the navigable's, which its document has, whoever navigates it.
pub(crate) fn navigation_origins(scope: &mut v8::PinScope<'_, '_>, initiator: i32, navigable: i32) -> Creation {
    let flags = realm(scope, navigable).location.sandbox;
    creation(realm(scope, initiator), initiator, "", flags)
}
// The sandboxing flags a top-level document of realm `cid` — the page's, a window's — is made with, its policy container's
// CSP list `csp` (None: none): HTML "determine the creation sandboxing flags" for a top-level navigable, its popup
// sandboxing flag set (`popup_sandbox_of`: a pop-up's a Browser hosts, made by a sandboxed document —
// `SessionHistory#popup_sandbox=`), with that list's `sandbox` (`sandboxing`).
fn top_level_flags(scope: &mut v8::PinScope<'_, '_>, cid: i32, csp: Option<&str>) -> u32 {
    crate::session_history::popup_sandbox_of(crate::dom::realm(scope, cid), cid) | crate::sandbox::sandboxing(csp, None)
}
// __dom.pageSandbox(csp) -> `top_level_flags` of the calling realm's document — what a navigation of its navigable to a
// response of Content-Security-Policy `csp` (null for none) is judged by (navigation_fetch.rs `response`).
fn page_sandbox(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let csp = (!args.get(0).is_null_or_undefined()).then(|| args.get(0).to_rust_string_lossy(scope));
    let cid = realm_id(scope);
    let flags = top_level_flags(scope, cid, csp.as_deref());
    rv.set_uint32(flags);
}
// Realm `cid`'s document, one a navigation of a top-level traversable (the page's, a window's `window.open` made in this
// isolate) makes at `url` whose policy container's Content-Security-Policy is `csp`, seeded before it loads: sandboxed
// as its navigable is — HTML "determine the creation sandboxing flags" for a top-level navigable: its popup sandboxing
// flag set (session_history.rs `popup_sandbox_of`) — and by that policy's `sandbox`; its origin a new opaque one where
// they say so, else `origin` and `location_origin` where the navigation gave it one its URL does not say
// (document_init.rs: an about:blank one's its initiator's, 'null' a new opaque one), else its URL's (`creation`).
pub(crate) fn seed_top_level_document(scope: &mut v8::PinScope<'_, '_>, cid: i32, url: &str, csp: Option<&str>, origin: Option<String>, location_origin: Option<String>) {
    let flags = top_level_flags(scope, cid, csp);
    let arena = realm(scope, cid);
    let (document, location_origin) = match origin.filter(|_| flags & crate::sandbox::ORIGIN == 0) {
        Some(origin) => (Some(origin), location_origin),
        None => {
            let created = creation(arena, cid, url, flags);
            (created.document, created.location.map(str::to_owned))
        }
    };
    let location = &mut arena.location;
    location.set_sandbox(flags);
    location.set_document_origin(document);
    location.origin_override = location_origin;
    location.ancestors = Vec::new();
}
// …a frame's: its sandboxing flags `sandbox` (its container's and its creator's: `frame_origins`), its origin `origin`
// (none: its URL's) — a tuple one inherited from realm `parent`'s document the record that one is (`inherit_origin`), its
// domain with it — and its location's `location_origin` (none: its URL's), sandboxed by its policy container's CSP list
// `csp` too, as a top-level document's is: the final sandboxing flag set the navigable's with the policy container's
// CSP-derived ones, a new opaque origin where they say so (`set_sandbox`) — and its ancestors' origins, masked by its
// container's referrer policy `policy`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn seed_frame_document(scope: &mut v8::PinScope<'_, '_>, cid: i32, parent: i32, sandbox: u32, policy: &str, origin: Option<String>, location_origin: Option<String>, csp: Option<&str>) {
    let arena = realm(scope, cid);
    arena.location.set_sandbox(sandbox);
    let inherits = origin.is_some();
    arena.location.set_document_origin(origin);
    if inherits {
        arena.inherit_origin(cid, parent);
    }
    arena.location.origin_override = location_origin;
    let added = crate::sandbox::sandboxing(csp, None);
    if added != 0 {
        let flags = arena.location.sandbox | added;
        arena.location.set_sandbox(flags);
    }
    let own = arena.location.origin_key(cid);
    let ancestors = arena.realm_state_mut(parent).map(|p| ancestor_origins(&mut p.location, parent, &own, policy)).unwrap_or_default();
    arena.location.ancestors = ancestors;
}
// HTML's internal ancestor origin objects list creation steps, of a document of origin key `own` in a frame of realm
// `parent`'s document, whose container's referrer policy is `policy`: that document's origin, then its ancestors' — it and
// those nearest that are same origin with it masked, each a new opaque origin, where the policy is "no-referrer", or
// "same-origin" for a document of another origin.
fn ancestor_origins(parent: &mut RealmLocation, realm: i32, own: &str, policy: &str) -> Vec<(String, Option<String>)> {
    let key = parent.origin_key(realm);
    let mut masked = policy == "no-referrer" || (policy == "same-origin" && key != own);
    let nearest = (parent.origin().to_owned(), Some(key.clone()));
    std::iter::once(&nearest)
        .chain(&parent.ancestors)
        .map(|ancestor| {
            masked = masked && ancestor.1.as_ref() == Some(&key);
            if masked { ("null".to_owned(), None) } else { ancestor.clone() }
        })
        .collect()
}
// __dom.sandboxed(flag, nid) -> whether the document of the realm node `nid` is in — the calling realm's for null — is
// sandboxed by `flag`, one of sandbox.rs's the bindings ask (document-origin.js `SANDBOXED_*`): against scripts
// (scripting disabled — no script of its runs, no event handler content attribute compiles, no javascript: URL is
// evaluated), forms (no form submits: HTML "submit" step 4) or modals (no simple dialog shows, nothing prints).
// (Downloads the engine asks itself: navigables.rs `followHyperlink`.)
fn sandboxed_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(flag) = args.get(0).uint32_value(scope).filter(|&f| f != 0) else { return rv.set_bool(false) };
    let id = nid_arg(scope, &args, 1);
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let realm = id.and_then(|id| arena.get(id)).map_or(cid, |n| n.realm);
    rv.set_bool(arena.sandboxed(realm, flag));
}

// Realm `cid`'s document's origin a new record, with no domain set, and its agent to obtain anew: the next document of a
// window, which a realm kept for it (document_lifecycle.rs `renewDocument`).
pub(crate) fn renew_origin(arena: &mut RealmArena, cid: i32) {
    arena.location.origin_keyed = None;
    arena.give_origin_record(cid, new_origin_record(), None);
}
// __dom.forgetOrigins() — a session reset, its windows gone and its next one of a browsing context group of its own: no
// group's historical agent cluster key map kept, and the count of domain moves none again — no WindowProxy of a realm
// before it left to have memoized one (`domain_writes`) — and none of its documents' images there for the next one's.
fn forget_origins(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let arena = &mut crate::dom::dom(scope).arena;
    arena.agent_cluster_keys.clear();
    arena.domain_writes.set(0);
    arena.forget_shared_images();
}

// __dom.documentCommitOrder() -> the steps a commit replaces its navigable's document in (document_init.rs
// `COMMIT_ORDER`), by name: the bindings' own commit of a frame's response (dom-nodes.js `commitSteps`) runs in it, as the
// host's (browser.rb `commit_steps`).
fn document_commit_order(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let names: Vec<v8::Local<v8::Value>> = crate::document_init::COMMIT_ORDER.iter().map(|n| v8::String::new(scope, n).unwrap().into()).collect();
    rv.set(v8::Array::new_with_elements(scope, &names).into());
}
// __dom.keepsWindowFor(url, csp, origin) -> whether the document a navigation of the calling realm's navigable makes at
// `url` keeps its Window (document_init.rs `keeps_window`): its response's Content-Security-Policy `csp` (null none),
// `origin` the document's where its URL does not say it (an about:blank one's, its initiator's; undefined its URL's).
fn keeps_window_for(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let text = |scope: &mut v8::PinScope<'_, '_>, i: i32| (!args.get(i).is_null_or_undefined()).then(|| args.get(i).to_rust_string_lossy(scope));
    let url = text(scope, 0).unwrap_or_default();
    let csp = text(scope, 1);
    let origin = text(scope, 2);
    let cid = realm_id(scope);
    rv.set_bool(keeps_window_of(realm(scope, cid), cid, &url, csp.as_deref(), origin.as_deref()));
}
// __dom.windowOpenedBlank() — the calling realm's window opened at its initial about:blank alone (`opened_blank`).
fn window_opened_blank(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    if let Some(state) = realm(scope, cid).realm_state_mut(cid) {
        state.opened_blank = true;
    }
}
// …realm `cid`'s (frame_response.rs, a frame's build), `origin` none its URL's.
pub(crate) fn keeps_window_of(arena: &mut crate::dom::RealmArena, cid: i32, url: &str, csp: Option<&str>, origin: Option<&str>) -> bool {
    let origin = origin.map(str::to_owned).or_else(|| crate::document_init::url_origin(url));
    let arena = arena.enter(cid);
    let blank = arena.realm_document(cid).and_then(|d| arena.get(d)).is_some_and(|n| n.state & crate::dom::STATE_INITIAL_ABOUT_BLANK != 0);
    let initial = blank && !arena.realm_state(cid).is_some_and(|s| s.opened_blank);
    let location = &arena.location;
    crate::document_init::keeps_window(initial, location.origin(), location.domain.is_some(), origin.as_deref(), csp)
}
// __dom.originKey() -> the key the calling realm's origin is matched by (`RealmLocation::origin_key`).
fn origin_key(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let key = realm(scope, cid).location.origin_key(cid);
    rv.set(v8::String::new(scope, &key).unwrap().into());
}

// What an opaque origin's key begins with.
const OPAQUE_KEY: &str = "opaque:";

// Whether `key` is an opaque origin's. (…a new one's key, unique by `token` — a data: worker's, by its handle:
// worker_records.rs `worker_origin_key`)
pub(crate) fn is_opaque_origin_key(key: &str) -> bool {
    key.starts_with(OPAQUE_KEY)
}
pub(crate) fn opaque_origin_key(token: String) -> String {
    format!("{OPAQUE_KEY}{token}")
}

// The storage key of realm `cid`'s environment (HTML "obtain a storage key", with the partitioning Chrome and Firefox
// ship, privacycg/storage-partitioning): its top-level site — the site of its top-level traversable's active document, a
// worker's its owner's (blob_rules.rs `partition_site`) — and its origin, by its key (`origin_key`): an opaque one's a
// token of its own. What Web Storage's areas, IndexedDB's databases, Cache Storage's caches, Web Locks' managers and
// BroadcastChannel are scoped to, so a document of another site's window or frame shares none of them with its origin
// as a first party — a pop-up of another site none with its opener's page, whose isolate it shares.
pub(crate) fn storage_key(arena: &mut RealmArena, cid: i32) -> Option<(String, String)> {
    let site = crate::blob_rules::partition_site(arena, cid);
    let origin = arena.realm_state_mut(cid)?.location.origin_key(cid);
    Some((site, origin))
}
// …as one string: the site, then the origin key, a space between (no origin's serialization holds one) — what a
// BroadcastChannel is scoped to (HTML "obtain a storage key for non-storage purposes"), an opaque origin's by its token.
pub(crate) fn storage_key_text(arena: &mut RealmArena, cid: i32) -> String {
    storage_key(arena, cid).map(|(site, origin)| format!("{site} {origin}")).unwrap_or_default()
}

// __dom.originStorageKey() -> the calling realm's storage key, as one string — null for an opaque origin (a sandboxed
// frame's, a data: worker's), which has none: its every storage request (IndexedDB, Cache Storage, Web Locks) a
// SecurityError.
fn origin_storage_key(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    match storage_key(&mut crate::dom::dom(scope).arena, cid).filter(|(_, origin)| !is_opaque_origin_key(origin)) {
        Some((site, origin)) => rv.set(v8::String::new(scope, &format!("{site} {origin}")).unwrap().into()),
        None => rv.set_null(),
    }
}

// The origin a key serializes (what MessageEvent.origin exposes) — an origin key's, or a storage key's origin key
// (`storage_key_text`): "null" for an opaque one's, a tuple origin's itself, '' for none.
pub(crate) fn key_origin(key: &str) -> &str {
    let key = key.rsplit(' ').next().unwrap_or_default();
    if is_opaque_origin_key(key) { "null" } else { key }
}

// …and realm `realm`'s, whichever realm asks — what a WindowProxy of another realm's window and a postMessage across
// realms compare: its origin's serialization, and its key (`origin_key`) — none for a realm dropped (its page torn
// down), or for an argument that is no realm's id. (A realm whose frame was discarded keeps its origin: a Window's
// outlives its browsing context.)
fn other_realm<R>(scope: &mut v8::PinScope<'_, '_>, realm_arg: v8::Local<'_, v8::Value>, read: impl FnOnce(&mut RealmLocation, i32) -> R) -> Option<R> {
    let realm = realm_arg.is_int32().then(|| realm_arg.int32_value(scope)).flatten()?;
    let arena = &mut crate::dom::dom(scope).arena;
    if arena.is_dropped(realm) {
        return None;
    }
    arena.realm_state_mut(realm).map(|st| read(&mut st.location, realm))
}
// __dom.realmOrigin(realm) -> realm `realm`'s document's origin, serialized ('' for none).
fn realm_origin(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let origin = other_realm(scope, args.get(0), |l, _| l.origin().to_owned()).unwrap_or_default();
    rv.set(v8::String::new(scope, &origin).unwrap().into());
}
// __dom.realmOriginKey(realm) -> the key realm `realm`'s origin is matched by ('' for none).
fn realm_origin_key(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let key = other_realm(scope, args.get(0), |l, realm| l.origin_key(realm)).unwrap_or_default();
    rv.set(v8::String::new(scope, &key).unwrap().into());
}
// Whether two realms' origins are the same: false for a realm gone.
pub(crate) fn realms_same_origin(scope: &mut v8::PinScope<'_, '_>, a: i32, b: i32) -> bool {
    let arena = &mut crate::dom::dom(scope).arena;
    let mut key = |realm: i32| {
        if arena.is_dropped(realm) {
            return None;
        }
        arena.realm_state_mut(realm).map(|st| st.location.origin_key(realm))
    };
    let (a, b) = (key(a), key(b));
    a.is_some() && a == b
}
// HTML "same origin-domain": the same opaque origin; or tuple origins of one scheme whose domains are set and the same,
// or set on neither and the origins the same — by their keys as far as they are known (`known_origin_key`: an opaque
// one with none no other's). What HTML's checks of whether a script may reach a window's members ask
// (IsPlatformObjectSameOrigin), its `contentDocument` and its `frameElement`, and a javascript: URL's navigation —
// where a `document.domain` write may make two origins it, or no longer it. (Storage, cookies, a postMessage's target
// origin, a document's encoding and `document.open()` ask "same origin" — `realms_same_origin` — which no domain moves.)
fn same_origin_domain(a: &RealmLocation, b: &RealmLocation) -> bool {
    let (Some(ka), Some(kb)) = (a.known_origin_key(), b.known_origin_key()) else { return false };
    if is_opaque_origin_key(ka) || is_opaque_origin_key(kb) {
        return ka == kb;
    }
    fn scheme(key: &str) -> Option<&str> {
        key.split_once(':').map(|(s, _)| s)
    }
    match (&a.domain, &b.domain) {
        (Some(da), Some(db)) => da == db && scheme(ka) == scheme(kb),
        (None, None) => ka == kb,
        _ => false,
    }
}
impl RealmArena {
    // Whether realms `a`'s and `b`'s origins are same origin-domain (`same_origin_domain`): false for a realm gone.
    pub(crate) fn realms_same_origin_domain(&self, a: i32, b: i32) -> bool {
        let location = |r: i32| (!self.is_dropped(r)).then(|| self.realm_state(r)).flatten().map(|s| &s.location);
        if a == b {
            return location(a).is_some();
        }
        match (location(a), location(b)) {
            (Some(x), Some(y)) => same_origin_domain(x, y),
            _ => false,
        }
    }
    // Realm `cid`'s document's origin the record realm `creator`'s document's is, its domain with it, where it inherited
    // that origin (`creation`): a tuple one, the same.
    pub(crate) fn inherit_origin(&mut self, cid: i32, creator: i32) {
        let Some(from) = self.realm_state(creator).map(|s| &s.location) else { return };
        if from.origin() == "null" || self.realm_state(cid).map(|s| s.location.origin()) != Some(from.origin()) {
            return;
        }
        let (record, domain) = (from.origin_record, from.domain.clone());
        self.give_origin_record(cid, record, domain);
    }
    // Realm `cid`'s document's origin is the record `record`, of domain `domain` — the count of domain writes moved where
    // that moves its domain, as a write does: what a WindowProxy's memo of same origin-domain keys on (`domain_writes`).
    fn give_origin_record(&mut self, cid: i32, record: u64, domain: Option<String>) {
        let Some(location) = self.realm_state_mut(cid).map(|s| &mut s.location) else { return };
        let moved = location.domain != domain;
        location.origin_record = record;
        location.domain = domain;
        if moved {
            self.domain_writes.bump();
        }
    }
    // Realm `cid`'s origin's domain is `host` (HTML `document.domain` setter step 7) — every realm's whose document has
    // that origin too, a frame's that inherited it (`origin_record`).
    fn set_origin_domain(&mut self, cid: i32, host: String) {
        let Some(record) = self.realm_state(cid).map(|s| s.location.origin_record) else { return };
        for state in self.realm_states_mut().filter(|s| s.location.origin_record == record) {
            state.location.domain = Some(host.clone());
        }
        self.domain_writes.bump();
    }
}
// __dom.sameOriginDomainRealm(realm, other) -> whether realm `realm`'s origin is same origin-domain with realm `other`'s, the
// calling one's where none is given (`same_origin_domain`) — false for a realm gone (fail CLOSED).
fn same_origin_domain_realm(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let theirs = args.get(0).int32_value(scope);
    let cid = Some(args.get(1)).filter(|v| v.is_number()).and_then(|v| v.int32_value(scope)).unwrap_or_else(|| realm_id(scope));
    let arena = &crate::dom::dom(scope).arena;
    rv.set_bool(theirs.is_some_and(|r| arena.realms_same_origin_domain(cid, r)));
}
// Whether realm `other`'s origin is realm `cid`'s — by their keys: an opaque origin is the same with the realms that share it
// alone (one that inherited it), never with another opaque one; false for a realm gone (fail CLOSED).
pub(crate) fn same_origin(scope: &mut v8::PinScope<'_, '_>, cid: i32, other: i32) -> bool {
    let arena = &mut dom(scope).arena;
    let mut key = |realm: i32| arena.realm_state_mut(realm).map(|st| st.location.origin_key(realm));
    let keys = [key(cid), key(other)];
    !arena.is_dropped(other) && keys[0].is_some() && keys[0] == keys[1]
}

// __dom.setOriginKey(key) — the key the calling realm's origin is matched by, inherited: a worker's, its creator's.
fn set_origin_key(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let key = (!args.get(0).is_null_or_undefined()).then(|| args.get(0).to_rust_string_lossy(scope));
    let cid = realm_id(scope);
    realm(scope, cid).location.origin_key = key;
}

// __dom.setCrossOriginIsolation(isolated) — whether the calling realm's browsing context group is cross-origin isolated,
// its agent cluster then origin-keyed (`origin_keyed_cluster`).
fn set_cross_origin_isolation(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let isolated = args.get(0).boolean_value(scope);
    let cid = realm_id(scope);
    realm(scope, cid).location.cross_origin_isolated = isolated;
}
// __dom.crossOriginIsolated() -> whether it is.
fn cross_origin_isolated_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_bool(realm(scope, cid).location.cross_origin_isolated);
}
// __dom.setWorkerSecure(secure) — whether the calling realm, a worker's, is a secure context (`worker_secure`).
fn set_worker_secure(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let secure = args.get(0).is_true();
    let cid = realm_id(scope);
    realm(scope, cid).location.worker_secure = Some(secure);
}
impl RealmArena {
    // Whether realm `cid`'s agent cluster is origin-keyed (HTML "obtain a similar-origin window agent"), its document's
    // agent obtained the first time it is asked — as its document is made, `requests` whether its response asked for one
    // (`Origin-Agent-Cluster: ?1`), heeded in a secure context alone ("create and initialize a Document object"); a
    // document no response made (an initial about:blank) asks none. An opaque origin's always is (its key the origin, no
    // site), a cross-origin isolated group's always; else as its group's historical agent cluster key map has its origin,
    // which the first document of that origin the group made decided — so two documents of one origin in one group are
    // of one agent cluster, whatever the second asked. (Chrome keys by origin unless asked not to, `?0`; Firefox, as
    // HTML, by site unless asked to — measured.) Every path a document is made by obtains it as its origin is seeded —
    // the page's, a frame's, a window's, an initial about:blank's as its browsing context is made — so no ask comes
    // first and keys it unasked.
    pub(crate) fn origin_keyed_cluster(&mut self, cid: i32, requests: bool) -> bool {
        if let Some(keyed) = self.realm_state(cid).and_then(|s| s.location.origin_keyed) {
            return keyed;
        }
        let secure = requests && self.secure_context(cid);
        let Some(location) = self.realm_state(cid).map(|s| &s.location) else { return false };
        let keyed = location.cross_origin_isolated || location.origin() == "null" || {
            let key = (location.group.0.clone(), location.origin().to_owned());
            *self.agent_cluster_keys.entry(key).or_insert(secure)
        };
        if let Some(state) = self.realm_state_mut(cid) {
            state.location.origin_keyed = Some(keyed);
        }
        keyed
    }
}
// __dom.originAgentCluster() -> whether the calling realm's agent cluster is origin-keyed (`origin_keyed_cluster`): HTML's
// `originAgentCluster` getter.
fn origin_agent_cluster(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_bool(crate::dom::dom(scope).arena.origin_keyed_cluster(cid, false));
}

// __dom.setAgentClusterKey(key) — the calling realm's agent cluster key, a worker's (`agent_cluster_key`).
fn set_agent_cluster_key(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let key = (!args.get(0).is_null_or_undefined()).then(|| args.get(0).to_rust_string_lossy(scope));
    let cid = realm_id(scope);
    realm(scope, cid).location.cluster_key = key;
}
// Realm `cid`'s agent cluster key, in its window's browsing context group — a worker's the one its host gave it — what a
// dedicated worker it makes is of too.
pub(crate) fn agent_cluster_key(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> String {
    let arena = realm(scope, cid);
    if let Some(key) = &arena.location.cluster_key {
        return key.clone();
    }
    let keyed = arena.origin_keyed_cluster(cid, false);
    let location = &mut arena.location;
    let (group, window) = location.group.clone();
    location.agent_cluster_key(cid, (&group, &window), keyed)
}
// __dom.setBrowsingContextGroup(group, window) — the browsing context group of the calling realm's window (the page's,
// its frames' and its pop-ups' that share it: a window the session opens, or one opened with no opener, is a new one),
// and the window's own name.
fn set_browsing_context_group(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let (group, window) = (args.get(0).to_rust_string_lossy(scope), args.get(1).to_rust_string_lossy(scope));
    let cid = realm_id(scope);
    realm(scope, cid).location.group = (group, window);
}

// __dom.browsingContextGroup() -> [group, cross-origin isolated] of the calling realm's window: what a window
// `window.open` made in this isolate keeps for its documents and its frames to be made in, its page's left since
// (v8_runtime.rb `window_group`).
fn browsing_context_group(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let location = &realm(scope, cid).location;
    let (group, isolated) = (location.group.0.clone(), location.cross_origin_isolated);
    let items = [v8::String::new(scope, &group).unwrap().into(), v8::Boolean::new(scope, isolated).into()];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// __dom.locationPart(part[, location]) -> the realm's URL's part number `part` (url_ops.rs `parts`' order) — its origin
// the one a frame's opaque URL reports, where one is set. Or, `location`, what its Location reads: the URL of its
// browsing context's active document (HTML: a Location's relevant Document is "this Location object's relevant global
// object's browsing context's active document"), which a navigation of it since has made another realm's
// (navigables.rs `browsing_context_realm`) — a function of the document it left reads the next one's, as Chrome's and
// Firefox's do (measured 2026-12-21). And about:blank where its browsing context is gone, its relevant Document null
// (`browsing_context_gone`: its frame removed, a frame above it, its pop-up closed): HTML's url is "this Location
// object's relevant Document's URL, if this Location object's relevant Document is non-null, and about:blank otherwise"
// (whatwg/html#3959; WPT the-location-interface/no-browsing-context.window.js) — Chrome reads the old URL there, Firefox
// '' (measured 2026-12-22). Its own in a document its parent's navigation left, whose URL WPT
// opening-the-input-stream/url.window.js asks for, as both browsers read it.
fn location_part(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let part = args.get(0).int32_value(scope).unwrap_or(0) as usize;
    let of_location = args.get(1).is_true();
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    if of_location && arena.browsing_context_gone(cid) {
        let blank = ada_url::Url::parse("about:blank", None).map(|url| crate::url_ops::texts(&url)).ok();
        let text = blank.and_then(|parts| parts.into_iter().nth(part)).unwrap_or_default();
        return rv.set(v8::String::new(scope, &text).unwrap().into());
    }
    let active = if of_location { arena.browsing_context_realm(cid) } else { cid };
    let Some(state) = arena.realm_state(active) else { return };
    let location = &state.location;
    let text = match &location.origin_override {
        Some(origin) if part == ORIGIN => origin.clone(),
        _ => location.parts.get(part).cloned().unwrap_or_default(),
    };
    let text = v8::String::new(scope, &text).unwrap();
    rv.set(text.into());
}

// __dom.setLocationURL(href) — the realm's URL is `href` (`RealmLocation::set_url`): an observable change.
fn set_location_url(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let href = args.get(0).to_rust_string_lossy(scope);
    let cid = realm_id(scope);
    realm(scope, cid).set_document_location(&href);
}

// __dom.setTargetHash(docNid[, hash]) — the realm's target fragment is `hash`, as `location.hash` spells it (none: the
// one it has, the URL's until something scrolled to one), and its document's target (-1: none in the arena yet) the
// element it indicates — which a traversal, given its `hash`, focuses (focus_update.rs `fragment_focus`), as Chrome's does.
fn set_target_hash(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let doc = nid_arg(scope, &args, 0);
    let hash = (!args.get(1).is_undefined()).then(|| args.get(1).to_rust_string_lossy(scope));
    let cid = realm_id(scope);
    let navigated = hash.is_some();
    realm(scope, cid).retarget(doc, hash);
    if navigated {
        crate::focus_update::fragment_focus(scope, cid);
    }
}

// __dom.scrollToFragment(docNid, hash) — the realm's document navigated to a fragment of its own, `hash` as `location.hash`
// spells it: its target fragment that, and scrolled to (document_scroll.rs `scroll_to_fragment`) — to the top of the
// document for an empty one, and for a "top" of any case that names no element (HTML "indicated part") — or, `intercepted`,
// for any that names none: a navigation a `navigate` listener made one within the document (HTML "process scroll behavior").
fn scroll_to_fragment_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let doc = nid_arg(scope, &args, 0);
    let hash = args.get(1).to_rust_string_lossy(scope);
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    arena.retarget(doc, Some(hash));
    let top = args.get(2).is_true() || arena.location.target_fragments().last().is_none_or(|decoded| decoded.eq_ignore_ascii_case("top"));
    crate::document_scroll::scroll_to_fragment(scope, cid, top);
}

// An origin's effective domain (HTML §7.5.2): `domain`, the one a `document.domain` write set, else its host — None
// for an opaque origin (serialized "null", or none at all).
pub(crate) fn effective_domain(origin: &str, domain: Option<&str>) -> Option<String> {
    if origin.is_empty() || origin == "null" {
        return None;
    }
    domain.map(str::to_owned).or_else(|| ada_url::Url::parse(origin, None).ok().map(|u| u.hostname().to_owned()))
}
// Whether `host` is an IP address — an IPv6 one in its brackets, as a URL's host serializes it.
pub(crate) fn ip_host(host: &str) -> bool {
    host.starts_with('[') || host.parse::<std::net::Ipv4Addr>().is_ok()
}
// A host's public suffix (URL §3.2: the Public Suffix List's, a TLD it does not list its own — the `*` rule) and its
// registrable domain, that suffix and the label before it — none for an IP address, nor the latter for a host that is
// a public suffix itself; a host's trailing dot theirs too (`example.com.`'s are `com.` and `example.com.`), which the
// list's lookup drops — and none for a host whose last label is empty after it (`example.com..`: its own site, Chrome
// measured).
fn public_suffix(host: &str) -> Option<String> {
    listed(host).then(|| psl::suffix_str(host)).flatten().map(|s| with_trailing_dot(host, s))
}
fn registrable_domain(host: &str) -> Option<String> {
    listed(host).then(|| psl::domain_str(host)).flatten().map(|d| with_trailing_dot(host, d))
}
fn listed(host: &str) -> bool {
    !ip_host(host) && !host.ends_with("..")
}
// Whether a host is a public suffix itself (`com`, `co.uk`, `github.io`).
pub(crate) fn is_public_suffix(host: &str) -> bool {
    public_suffix(host).as_deref() == Some(host)
}
fn with_trailing_dot(host: &str, part: &str) -> String {
    if host.ends_with('.') && !part.ends_with('.') { format!("{part}.") } else { part.to_owned() }
}
// HTML "is a registrable domain suffix of or is equal to": `suffix` the host itself, or — both domains — the end of it
// after a dot, where `suffix` is no public suffix, nor the end of the host's (and neither with an empty last label, nor
// `suffix` with an empty first one — `com..`, `.com` — which Chrome refuses).
pub(crate) fn registrable_domain_suffix(suffix: &str, host: &str) -> bool {
    if suffix == host {
        return true;
    }
    if !listed(suffix) || !listed(host) || suffix.starts_with('.') {
        return false;
    }
    if !host.strip_suffix(suffix).is_some_and(|sub| sub.ends_with('.')) {
        return false;
    }
    let public = public_suffix(host).unwrap_or_else(|| host.to_owned());
    public_suffix(suffix).as_deref() != Some(suffix) && public != suffix && !public.ends_with(&format!(".{suffix}"))
}
// The site of `url`'s origin (HTML "obtain a site"), a `blob:` URL's its inner URL's: its scheme and its host's
// registrable domain — the host itself where it has none (an IP address, a public suffix). None for a URL that is no
// http(s) one with a host. One rule for every partition keyed on a site: storage, blob URLs, `Sec-Fetch-Site`.
pub(crate) fn site(url: &str) -> Option<String> {
    let url = ada_url::Url::parse(url.strip_prefix("blob:").unwrap_or(url), None).ok()?;
    let host = url.hostname();
    if !matches!(url.protocol(), "http:" | "https:") || host.is_empty() {
        return None;
    }
    Some(format!("{}//{}", url.protocol(), registrable_domain(host).as_deref().unwrap_or(host)))
}
// Whether `url` is of origin `origin` (its serialization), or of its scheme and registrable domain, where it has one.
pub(crate) fn same_origin_or_domain(url: &str, origin: &str) -> bool {
    let (Ok(url), Ok(other)) = (ada_url::Url::parse(url, None), ada_url::Url::parse(origin, None)) else { return false };
    let domain = |u: &ada_url::Url| registrable_domain(u.hostname());
    url.origin() == origin || (url.protocol() == other.protocol() && domain(&url).is_some() && domain(&url) == domain(&other))
}
// __dom.originsSameSite(a, b) -> whether two tuple origins, by their serializations, are same site (HTML §7.1.1.2): of one
// scheme, and of one host or one registrable domain.
fn origins_same_site(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let [a, b] = [0, 1].map(|i| ada_url::Url::parse(args.get(i).to_rust_string_lossy(scope), None).ok());
    rv.set_bool(a.zip(b).is_some_and(|(a, b)| {
        let domains = [&a, &b].map(|u| registrable_domain(u.hostname()));
        a.protocol() == b.protocol() && (a.hostname() == b.hostname() || (domains[0].is_some() && domains[0] == domains[1]))
    }));
}
pub(crate) fn site_for_ruby(url: String) -> Option<String> {
    site(&url)
}
// `value` host-parsed (URL "host parsing"), or None where it is no host — nothing but a host, as a URL's authority would
// take it, with no port (`:` a forbidden host code point outside an IPv6 address's brackets).
fn domain_host(value: &str) -> Option<String> {
    if !value.starts_with('[') && value.contains(':') {
        return None;
    }
    let url = ada_url::Url::parse(format!("http://{value}/"), None).ok()?;
    let bare = url.host() == url.hostname() && url.pathname() == "/" && url.search().is_empty() && url.hash().is_empty();
    (bare && url.href() == format!("http://{}/", url.host())).then(|| url.hostname().to_owned())
}
// URL "valid domain": what the strict domain parser makes of `text` — UTS #46 ToASCII with UseSTD3ASCIIRules and
// VerifyDnsLength — unless it ends in a number. None for one that is not: an IP address, a percent sign, a tab. But an
// underscore is taken, and hyphens anywhere in a label (`foo_bar.localhost`, `-a.localhost`), as Chrome and Firefox take
// them of a page's host and of an RP ID, where the text's rules, UseSTD3ASCIIRules and CheckHyphens both true, do not.
pub(crate) fn valid_domain(text: &str) -> Option<String> {
    use idna::uts46::{AsciiDenyList, DnsLength, Hyphens, Uts46};
    const STD3_BUT_UNDERSCORE: AsciiDenyList = AsciiDenyList::new(true, "!\"#$%&'()*+,/:;<=>?@[\\]^`{|}~");
    let domain = Uts46::new().to_ascii(text.as_bytes(), STD3_BUT_UNDERSCORE, Hyphens::Allow, DnsLength::VerifyAllowRootDot).ok()?;
    (!ends_in_number(&domain)).then(|| domain.into_owned())
}
// URL "ends in a number checker": its last label — before a trailing dot — all digits, or `0x` hexadecimal digits.
fn ends_in_number(domain: &str) -> bool {
    let last = domain.strip_suffix('.').unwrap_or(domain).rsplit('.').next().unwrap_or_default();
    let hex = last.strip_prefix("0x").or_else(|| last.strip_prefix("0X"));
    (!last.is_empty() && last.bytes().all(|b| b.is_ascii_digit())) || hex.is_some_and(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
}
// `document.domain`'s setter steps past "has a browsing context" (HTML §7.5.2): what a write of `value` sets, or why it
// may not (dom-nodes.js `DOMAIN_*`) — an opaque origin, no host, or one that is no registrable domain suffix of the
// effective domain, nor it — with the host it did parse to.
const DOMAIN_OPAQUE: u32 = 1;
const DOMAIN_UNPARSED: u32 = 2;
const DOMAIN_NOT_SUFFIX: u32 = 3;
fn domain_to_set(effective: Option<&str>, value: &str) -> Result<String, (u32, String)> {
    let effective = effective.ok_or((DOMAIN_OPAQUE, String::new()))?;
    let host = domain_host(value).ok_or((DOMAIN_UNPARSED, String::new()))?;
    if registrable_domain_suffix(&host, effective) {
        Ok(host)
    } else {
        Err((DOMAIN_NOT_SUFFIX, host))
    }
}
// __dom.effectiveDomain(realm) -> the effective domain (`effective_domain`) of realm `realm`'s document's origin — that
// of every document of the realm, one with no browsing context having its creator's — or null for an opaque origin or
// a realm gone.
fn effective_domain_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    match other_realm(scope, args.get(0), |l, _| l.effective_domain()).flatten().and_then(|d| v8::String::new(scope, &d)) {
        Some(d) => rv.set(d.into()),
        None => rv.set_null(),
    }
}
// __dom.setDomain(realm, value) -> null with the domain of realm `realm`'s document's origin set to `value` host-parsed
// (`set_origin_domain`) — nothing set where the calling realm's agent cluster is origin-keyed (HTML step 6:
// `origin_keyed_cluster`), the write then a no-op — else `[why, host, effective]`: why not (`domain_to_set`), the host it
// parsed to and the effective domain ('' for none).
fn set_domain_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let value = args.get(1).to_rust_string_lossy(scope);
    // (…a document sandboxed — its sandboxed document.domain browsing context flag, whatever it allows (step 2) — refused
    // as an opaque origin's is, in the same words (Chrome, measured); and a realm gone, as one with no effective domain)
    let allowed = other_realm(scope, args.get(0), |l, realm| (l.sandbox & crate::sandbox::DOCUMENT_DOMAIN == 0).then(|| (realm, l.effective_domain())));
    let (target, effective) = allowed.flatten().map_or((None, None), |(realm, effective)| (Some(realm), effective));
    let (why, host) = match domain_to_set(effective.as_deref(), &value) {
        Ok(host) => {
            let cid = realm_id(scope);
            let arena = &mut crate::dom::dom(scope).arena;
            if let Some(target) = target.filter(|_| !arena.origin_keyed_cluster(cid, false)) {
                arena.set_origin_domain(target, host);
            }
            return rv.set_null();
        }
        Err(refused) => refused,
    };
    let why = v8::Integer::new_from_unsigned(scope, why).into();
    let item = |s: &str| v8::String::new(scope, s).map_or_else(|| v8::undefined(scope).into(), Into::into);
    let (host, effective) = (item(&host), item(effective.as_deref().unwrap_or_default()));
    rv.set(v8::Array::new_with_elements(scope, &[why, host, effective]).into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_valid_domain_is_what_the_strict_domain_parser_takes() {
        assert_eq!(valid_domain("Example.COM").as_deref(), Some("example.com"));
        assert_eq!(valid_domain("example.com.").as_deref(), Some("example.com."));
        assert_eq!(valid_domain("☕.example").as_deref(), Some("xn--53h.example"));
        assert_eq!(valid_domain("foo_bar.example").as_deref(), Some("foo_bar.example"));
        assert_eq!(valid_domain("-a.b--c.example").as_deref(), Some("-a.b--c.example"));
        for text in ["", "a!b.example", "a b", "b%2eexample.test", "%62.example.test", "b.example.test\t", "a..b", "1.2.3.4", "a.0x10", "a.12.", "[::1]"] {
            assert_eq!(valid_domain(text), None, "{text}");
        }
        assert_eq!(valid_domain("a.1b").as_deref(), Some("a.1b"));
    }

    #[test]
    fn a_url_is_of_an_origin_or_of_its_registrable_domain() {
        assert!(same_origin_or_domain("http://localhost:3000/x", "http://localhost:3000"));
        assert!(same_origin_or_domain("https://a.example.com:8443/", "https://example.com"));
        assert!(!same_origin_or_domain("http://example.com/", "https://example.com"));
        // (…no registrable domain where the host is one label, an address or a public suffix: its origin alone)
        for (url, origin) in [("http://localhost:3001/", "http://localhost:3000"), ("http://127.0.0.1:81/", "http://127.0.0.1"), ("http://co.uk:81/", "http://co.uk")] {
            assert!(!same_origin_or_domain(url, origin), "{url}");
        }
    }

    #[test]
    fn a_site_is_a_registrable_domain_by_the_public_suffix_list() {
        assert_eq!(site("https://a.b.example.com/x").as_deref(), Some("https://example.com"));
        assert_eq!(site("https://a.example.co.uk/").as_deref(), Some("https://example.co.uk"));
        assert_eq!(site("https://user.github.io/").as_deref(), Some("https://user.github.io"));
        assert_eq!(site("http://www1.web-platform.test:8000/").as_deref(), Some("http://web-platform.test"));
        assert_eq!(site("http://localhost:3000/").as_deref(), Some("http://localhost"));
        assert_eq!(site("http://127.0.0.1:3000/").as_deref(), Some("http://127.0.0.1"));
        assert_eq!(site("http://co.uk/").as_deref(), Some("http://co.uk"));
        assert!(registrable_domain_suffix("example.co.uk", "a.example.co.uk"));
        assert!(!registrable_domain_suffix("co.uk", "a.example.co.uk"));
        assert!(!registrable_domain_suffix("github.io", "user.github.io"));
        assert!(!registrable_domain_suffix("test", "a.b.test"));
        // (…a trailing dot the host's, and its parts': another site than the host without it)
        assert_eq!(site("http://www.example.com./").as_deref(), Some("http://example.com."));
        assert_eq!(site("http://com./").as_deref(), Some("http://com."));
        assert!(!registrable_domain_suffix("com.", "www.example.com."));
        assert!(!registrable_domain_suffix("com", "www.example.com."));
        assert!(registrable_domain_suffix("example.com.", "www.example.com."));
        // (…an empty label: a host ending in two dots its own site, `.com` / `com..` no suffix — `a..com` one, Chrome's)
        assert_eq!(site("http://www.example.com../").as_deref(), Some("http://www.example.com.."));
        assert!(!registrable_domain_suffix("com..", "example.com.."));
        assert!(!registrable_domain_suffix(".com", "x.a..com"));
        assert!(registrable_domain_suffix("a..com", "x.a..com"));
        assert!(!registrable_domain_suffix("example.com.", "www.example.com.."));
    }

    #[test]
    fn a_domain_is_set_to_the_effective_one_or_a_superdomain_of_it() {
        assert_eq!(effective_domain("http://a.b.test:8080", None).as_deref(), Some("a.b.test"));
        assert_eq!(effective_domain("http://a.b.test", Some("b.test")).as_deref(), Some("b.test"));
        assert_eq!(effective_domain("null", None), None);
        assert_eq!(domain_to_set(Some("a.b.test"), "B.Test"), Ok("b.test".to_owned()));
        assert_eq!(domain_to_set(Some("a.b.test"), "a.b.test"), Ok("a.b.test".to_owned()));
        assert_eq!(domain_to_set(Some("a.b.test"), "c.test"), Err((DOMAIN_NOT_SUFFIX, "c.test".to_owned())));
        assert_eq!(domain_to_set(Some("ab.test"), "b.test"), Err((DOMAIN_NOT_SUFFIX, "b.test".to_owned())));
        assert_eq!(domain_to_set(Some("a.b.test"), "b.test:80"), Err((DOMAIN_UNPARSED, String::new())));
        assert_eq!(domain_to_set(Some("a.b.test"), "b.test/x"), Err((DOMAIN_UNPARSED, String::new())));
        assert_eq!(domain_to_set(Some("a.b.test"), ""), Err((DOMAIN_UNPARSED, String::new())));
        assert_eq!(domain_to_set(None, "b.test"), Err((DOMAIN_OPAQUE, String::new())));
        // (…an IP address only ever itself, however it was written)
        assert_eq!(domain_to_set(Some("127.0.0.1"), "0x7f.0.0.1"), Ok("127.0.0.1".to_owned()));
        assert_eq!(domain_to_set(Some("1.0.0.1"), "0.1"), Err((DOMAIN_NOT_SUFFIX, "0.0.0.1".to_owned())));
        assert!(ip_host("[::1]") && ip_host("10.0.0.1") && !ip_host("a.test"));
    }

    fn at(href: &str) -> RealmLocation {
        let mut location = RealmLocation::default();
        location.set_url(href);
        location
    }

    #[test]
    fn a_frame_document_takes_its_origins() {
        let mut arena = RealmArena::default();
        arena.location = at("http://a.test/p");
        let origins = |arena: &mut RealmArena, url: &str, sandbox: Option<&str>, csp: Option<&str>| {
            let c = frame_origins(arena, 0, url, sandbox, csp);
            (c.document, c.location)
        };
        let inherited = (Some("http://a.test".to_owned()), Some("null"));
        for url in ["", "about:blank#x", "JAVASCRIPT:void 0"] {
            assert_eq!(origins(&mut arena, url, None, None), inherited, "{url}");
        }
        for url in ["http://b.test/", "data:,x", "blob:http://a.test/0000"] {
            assert_eq!(origins(&mut arena, url, None, None), (None, None), "{url}");
        }
        assert_eq!(origins(&mut arena, "http://b.test/", Some(""), None), (Some("null".to_owned()), None));
        assert_eq!(origins(&mut arena, "", Some("allow-same-origin"), None), inherited);
        assert_eq!(origins(&mut arena, "http://a.test/", None, crate::csp::header_list(&["sandbox".to_owned()], &[]).as_deref()), (Some("null".to_owned()), None));
        let by_page = crate::sandbox::BY_TOP_LEVEL_ORIGIN;
        assert_eq!(frame_origins(&mut arena, 0, "", Some("allow-scripts"), None).sandbox, crate::sandbox::sandboxing(None, Some("allow-scripts")) | by_page);
        // (…its response's own policy no doing of this document's)
        let policy = crate::csp::header_list(&["sandbox".to_owned()], &[]);
        assert_eq!(frame_origins(&mut arena, 0, "", None, policy.as_deref()).sandbox & by_page, 0);
        // (…an opaque origin inherited, its key with it; a sandboxed creator's frames each a new one, its flags theirs)
        arena.location.set_document_origin(Some("null|k".to_owned()));
        assert_eq!(origins(&mut arena, "", None, None), (Some("null|k".to_owned()), Some("null")));
        arena.location.sandbox = crate::sandbox::sandboxing(None, Some("allow-scripts"));
        assert_eq!(origins(&mut arena, "", None, None), (Some("null".to_owned()), Some("null")));
        // (…what this document restricts restricted still, whatever the frame's attribute lifts — and its doing, with none)
        assert!(frame_origins(&mut arena, 0, "", None, None).sandbox & by_page != 0);
        assert!(frame_origins(&mut arena, 0, "", Some("allow-forms"), None).sandbox & crate::sandbox::FORMS != 0);
    }

    // …the example of HTML's "ancestor origins", a.test in b.test in a.test in c.test: a container's policy masks its
    // document and the nearest of the same origin, none past one of another.
    #[test]
    fn ancestor_origins_are_masked_by_a_containers_policy() {
        let of = |parent: &RealmLocation, policy: &str, href: &str| {
            let mut location = at(href);
            location.ancestors = ancestor_origins(&mut at_with(parent), 1, &at(href).origin_key(2), policy);
            location
        };
        fn at_with(parent: &RealmLocation) -> RealmLocation {
            let mut location = at(parent.href());
            location.ancestors = parent.ancestors.clone();
            location
        }
        let (a, b, c) = ("http://a.test", "http://b.test", "http://c.test");
        let top = at(a);
        let child = of(&top, "", b);
        assert_eq!(child.ancestor_origins(), [a]);
        let grandchild = of(&child, "", a);
        assert_eq!(grandchild.ancestor_origins(), [b, a]);
        assert_eq!(of(&grandchild, "no-referrer", c).ancestor_origins(), ["null", b, a]);
        let masked = of(&of(&top, "no-referrer", b), "", a);
        assert_eq!(masked.ancestor_origins(), [b, "null"]);
        assert_eq!(of(&of(&top, "", a), "no-referrer", b).ancestor_origins(), ["null", "null"]);
        assert_eq!(of(&of(&top, "", a), "same-origin", a).ancestor_origins(), [a, a]);
        assert_eq!(of(&of(&top, "", a), "same-origin", b).ancestor_origins(), ["null", "null"]);
    }

    #[test]
    fn same_origin_domain_is_by_the_domains_where_either_is_set() {
        let (mut a, mut b) = (at("http://a.example.test/"), at("http://b.example.test:8000/"));
        assert!(!same_origin_domain(&a, &b));
        a.domain = Some("example.test".to_owned());
        assert!(!same_origin_domain(&a, &b));
        // (…the port no part of it, the scheme one)
        b.domain = Some("example.test".to_owned());
        assert!(same_origin_domain(&a, &b));
        let mut c = at("https://a.example.test/");
        c.domain = Some("example.test".to_owned());
        assert!(!same_origin_domain(&a, &c));
        // (…a domain set on one of two documents of one origin parts them)
        let (d, e) = (at("http://a.example.test/x"), at("http://a.example.test/y"));
        assert!(same_origin_domain(&d, &e) && !same_origin_domain(&a, &d));
        // (…an opaque origin the same one alone)
        let mut f = at("http://a.example.test/");
        f.set_document_origin(Some("null|k".to_owned()));
        let mut g = at("http://a.example.test/");
        g.set_document_origin(Some("null|k".to_owned()));
        assert!(same_origin_domain(&f, &g) && !same_origin_domain(&f, &d));
        g.set_document_origin(Some("null|j".to_owned()));
        assert!(!same_origin_domain(&f, &g));
    }

    #[test]
    fn a_popup_is_sandboxed_as_its_opener_unless_it_escapes() {
        let mut arena = RealmArena::default();
        arena.location = at("http://a.test/p");
        assert_eq!(popup_origins(&mut arena, 0), Creation { document: Some("http://a.test".to_owned()), location: Some("null"), sandbox: 0 });
        arena.location.set_document_origin(Some("null|k".to_owned()));
        arena.location.sandbox = crate::sandbox::sandboxing(None, Some("allow-scripts allow-popups"));
        let propagated = popup_origins(&mut arena, 0);
        assert_eq!((propagated.document.as_deref(), propagated.sandbox), (Some("null"), arena.location.sandbox));
        arena.location.sandbox = crate::sandbox::sandboxing(None, Some("allow-scripts allow-popups allow-popups-to-escape-sandbox"));
        assert_eq!(popup_origins(&mut arena, 0), Creation { document: Some("null|k".to_owned()), location: Some("null"), sandbox: 0 });
    }

    #[test]
    fn a_fragment_is_looked_for_as_it_stands_then_decoded() {
        assert_eq!(at("http://a/#x").target_fragments(), ["x"]);
        assert_eq!(at("http://a/#%C3%A9").target_fragments(), ["%C3%A9", "é"]);
        assert!(at("http://a/#").target_fragments().is_empty());
        assert!(at("http://a/").target_fragments().is_empty());
        // (…a percent sign that escapes nothing kept, a byte that is no UTF-8 U+FFFD: URL "percent-decode", "UTF-8 decode")
        assert_eq!(at("http://a/#%zz%41").target_fragments(), ["%zz%41", "%zzA"]);
        assert_eq!(at("http://a/#%FF").target_fragments(), ["%FF", "\u{FFFD}"]);
    }

    #[test]
    fn a_target_hash_outlives_the_url() {
        let mut location = at("http://a/#x");
        location.target_hash = Some("#y".to_owned());
        location.set_url("http://a/#z");
        assert_eq!(location.target_fragments(), ["y"]);
    }

    #[test]
    fn no_url_keeps_the_rest() {
        let location = at("not a url");
        assert_eq!(location.parts[HREF], "not a url");
        assert_eq!(location.parts[PATHNAME], "/");
        assert_eq!(location.parts[ORIGIN], "http://www.example.com");
    }
}

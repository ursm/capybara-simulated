// A navigation's fetch, hop by hop (HTML "create navigation params by fetching": the request the navigation makes, its
// redirects followed as Fetch "HTTP-redirect fetch" follows them): the request as it stands (fetch_chain.rs — its method
// and body, its URL, its origin tainted by a redirect, its referrer source narrowed by the Referer each hop sent and the
// policy a redirect's `Referrer-Policy` sets), the site Sec-Fetch-Site latches across the chain, and whether a hop to
// another origin wants the navigation's reserved client made anew (one is origin-bound) — and the context its cookies
// are sent and its responses' stored in (cookie_jar.rs `request_context`), by Fetch's "determine the same-site mode"
// (`Nav::cookies`) — and what each response makes of the navigation (`response`): a redirect followed, a network error,
// a hand-off, no document (a 204 / 205, a download) or the document, a top-level traversable's opener policy enforced
// on every one. The host keeps the transport, a service worker's round-trip, the document, the session history; it
// is asked this twice a hop (`hop`, `respond`) by the navigation it is of (navigate.rs).

use crate::http_cache::Posted;
use std::cell::RefCell;

use magnus::{prelude::*, IntoValue, RArray, Ruby, Value};

use crate::cookie_jar::request_context;
use crate::coop::Value as Coop;
use crate::fetch_chain::{Followed, Judged, RequestChain, MAX_REDIRECTS};
use crate::navigation_commit::{Commit, Step};
use crate::response_headers::ResponseFields;
use crate::referrer::{cross_site_for_cookies, fetch_site, http_origin, wider_site, RedirectTaint};

struct Nav {
    chain: RequestChain,
    // The URL its cookies' site measures from (its initiating document's — an about:blank one's creator's), none for one
    // no document began (a user's); whether that document's origin is opaque — of no site, cross-site to every URL — and
    // whether it has a cross-site ancestor (HTML "has cross-site ancestor": the request's client's, Fetch's step 4
    // reads); the URL Sec-Fetch-Site measures from — the initiator, or the origin its entry keeps (`kept_initiator`) —
    // and the Sec-Fetch-Site latched over the hops so far.
    initiator: Option<String>,
    initiator_opaque: bool,
    initiator_cross_site_ancestor: bool,
    site_from: Option<String>,
    site: Option<&'static str>,
    // A traversal's top-level navigation initiator origin (Fetch's step 2): the origin of the document that began the
    // navigation its entry was made by, which HTML keeps in the entry's document state — serialized, `null` an opaque
    // one's; none for one no document began, or for any other navigation, whose initiator is the one above.
    traversed_initiator: Option<String>,
    // The documents above the navigable it navigates — the one its container is in, and that one's up to the top — by
    // which its cookies are cross-site; none for a navigation no such document's site judges.
    ancestors: Option<Vec<Option<String>>>,
    // Whether it navigates a top-level navigable, whose request may retrieve a Lax cookie by a safe method and whose
    // response may set a SameSite one however cross-site.
    top_level: bool,
    // A reload through a user interface element's: whether the request the document it reloads was reached by was
    // cross-site, which its every hop is then (RFC 6265bis §5.2) — none for any other navigation.
    reloaded_cross: Option<bool>,
    // Whether its last hop's cookies were cross-site, which the document its response makes was reached by; and that
    // hop's cookie context (cookie_jar.rs `request_context`), its response's Set-Cookie stored in.
    cross: bool,
    cookies: u32,
    // What its document's timing says of its responses (navigation_timing.rs): each one's Timing-Allow-Origin, and the
    // last one's status, Content-Encoding and Server-Timing.
    allow: Vec<Option<String>>,
    answered: (u32, Option<String>, Option<String>),
}

impl Nav {
    // The hop's cookie context, and whether a document above the navigable is cross-site to its URL — by Fetch's
    // "determine the same-site mode": cross-site where the hop's URL is cross-site to the initiator's origin (step 2,
    // `initiator_cross_site`), where "request's client's has cross-site ancestor is true" (step 4: the
    // INITIATOR's, as the client of a navigation is its initiating document's environment; not of a top-level one, below),
    // or where the chain's redirect-taint is "cross-site" (step 5).
    // - Step 2, "If request's top-level navigation initiator origin is non-null and is not same site with request's URL's
    //   origin, then return 'unset-or-less'", is not applied to a top-level GET: read as it stands it would
    //   withhold the Lax cookie from every cross-site top-level GET — a link from another site's page — which no browser
    //   does, and which is the very request a Lax cookie is for. Such a GET is cross-site and Lax
    //   (`LAX_RETRIEVE`), as step 3 below would make it; any other request takes step 2 as it stands. So step 3 is not
    //   the only step whose text is not applied as written.
    // - Step 3, "If request's method is 'GET' and request's destination is 'document', then return 'lax-or-less'", read as
    //   it stands would withhold the Strict cookie from every top-level GET, a same-site one's too, which no browser does
    //   (Chrome and Firefox both send it): a top-level GET keeps Strict where steps 2 and 5 leave it same-site, and is Lax
    //   (`LAX_RETRIEVE`) where they do not — so a→b→a's top-level GET back to a is Lax, as Firefox 159 makes it (Chrome
    //   156 sends Strict; measured 2026-10-31) — and step 4, which it returns before, it never reads.
    // - Step 4 makes a top-level POST from a frame of a's under b's page cross-site, its Strict and Lax cookies withheld;
    //   Chrome and Firefox send them both, so a top-level navigation is not judged by it.
    // - A frame's navigation is cross-site where a document above the frame it navigates is (`frame_cross`): not Fetch's
    //   step 4, which reads the initiator's, but the cookie layer's — the Lax exception is a top-level navigation's alone,
    //   and the WPT double-nested-frame tests expect a frame under a cross-site one judged so whoever navigates it.
    // A reload through a user interface element's where the request it reloads was, never otherwise (RFC 6265bis §5.2).
    // Its response stores a SameSite cookie however cross-site where it is a top-level navigation's (`TOP_LEVEL_NAV`: RFC
    // 6265bis §5.7, as browsers do) — Fetch's "parse and store response `Set-Cookie` headers" would allow one only at
    // "strict-or-less", which step 3 makes no top-level GET's.
    fn cookies(&self) -> (bool, u32) {
        let target = &self.chain.target;
        let frame_cross = self.ancestors.as_ref().is_some_and(|a| a.iter().any(|u| cross_site_for_cookies(u.as_deref(), target)));
        let safe = self.chain.method == "GET";
        let top_level_get = self.top_level && safe;
        let cross = self.reloaded_cross.unwrap_or_else(|| {
            frame_cross
                || self.initiator_cross_site(target)
                || (!self.top_level && self.initiator_cross_site_ancestor)
                || self.chain.taint.cross_site()
        });
        let secure = http_origin(target).as_deref().is_some_and(crate::url_ops::potentially_trustworthy);
        (frame_cross, request_context(secure, cross, top_level_get, self.top_level))
    }
    // Whether `target` is cross-site to the initiator: by its origin — an opaque one's to every URL — not by the site for
    // cookies of the documents above it (RFC 6265bis §5.2.1), as Fetch's "determine the same-site mode" judges a
    // top-level navigation by its "top-level navigation initiator origin", and as Chrome 156 and Firefox 159 do (measured
    // 2026-10-31: a popup a's frame under b's page opens to a gets the Strict cookie in both); same-site for a navigation
    // no document began (a request of no client). A frame's navigation is cross-site by the documents above the frame
    // as well (`Nav::cookies`).
    // A traversal's by the initiator origin its entry's document state keeps, not the document it is made by (HTML
    // "create navigation params by fetching": "set request's top-level navigation initiator origin to entry's document
    // state's initiator origin").
    fn initiator_cross_site(&self, target: &str) -> bool {
        self.initiator_opaque
            || match self.traversed_initiator.as_deref() {
                Some(origin) => cross_site_for_cookies(Some(origin), target),
                None => fetch_site(self.initiator.as_deref().unwrap_or(""), target) == "cross-site",
            }
    }
}

pub(crate) struct NavigationFetch {
    // The origin a redirect judges its request by and walks its redirect-taint with (fetch_chain.rs): a traversal's its
    // client's (`client_origin`), else its request's origin — its initiator's, `null` an opaque one's — else a new opaque
    // one's, `null`: a navigation of the user's, of no client (HTML "create navigation params by fetching": "If request's
    // client is null … Set request's origin to a new opaque origin").
    origin: String,
    // What its network requests say of it beside the chain's state: its destination (`document`, `iframe`), whether its
    // source snapshot had transient activation (`Sec-Fetch-User`), whether it has an origin to send (a navigation some
    // document began, or a re-post of one), and the cookie jar its cookies come from and go to (cookie_jar.rs; none, 0).
    dest: String,
    user_activated: bool,
    has_origin: bool,
    jar: u64,
    // Whether a service worker may answer its hops: none where no registration could (the session has none), else
    // whether its navigable may be controlled at an HTTPS URL — a client is controlled only where every ancestor is a
    // secure context (secure-context.https) — and the top-level site its registration is matched in, a frame's its
    // container's top-level traversable's (none: each hop's own URL's, a top-level navigable's).
    sw: Option<(bool, Option<String>)>,
    st: RefCell<Nav>,
    // A top-level traversable's navigation's opener policy enforcement, none for a frame's.
    coop: RefCell<Option<CoopEnforcement>>,
    // …and, a top-level traversable's or a frame's, what it does to its session history and what it comes to
    // (navigation_commit.rs).
    commit: RefCell<Option<Commit>>,
    // Whether its last response's Content-Security-Policy sandboxes the document it makes into an opaque origin.
    sandboxed: std::cell::Cell<bool>,
}

// HTML's opener policy enforcement result as a navigation's responses come ("enforce a response's opener policy"): the
// policy and origin the next response is judged against — the navigable's document's before the first (its origin none
// until it is asked for), the previous response's after — and whether a browsing context group switch is needed, once
// needed needed whatever comes after. The facts of the document it leaves are the host's to give, asked once and only
// where a policy but "unsafe-none" is in play: its origin serialized, whether it is its initial about:blank, and its
// navigable's popup sandboxing flag set.
struct CoopEnforcement {
    coop: Coop,
    origin: Option<String>,
    facts: Option<(String, bool, u32)>,
    switch: bool,
    // Whether its session has the loopback stand-in, which a response's context is judged by (url_ops.rs).
    stand_in: bool,
}

impl CoopEnforcement {
    // The response at `url` of opener policy `response` and Content-Security-Policy `csp`, enforced: the switch judged
    // against what it follows by coop.rs `switch_needed` (HTML "check if COOP values require a browsing context group
    // switch", the popup check where the document is its initial about:blank), the next judged against this one; and then
    // false — a network error, the switch it needed standing — for one of a policy but "unsafe-none" to a navigable whose
    // popup sandboxing flags sandbox it; responseOrigin determined with those and that policy's `sandbox`, so opaque under
    // the sandboxed origin browsing context flag. (HTML "create navigation params by fetching" errors for the policy's
    // `sandbox` too, "If finalSandboxFlags is not empty and responseCOOP's value is not "unsafe-none""; Chrome 159 and
    // Firefox 162 both load that response, in a group of its own, and refuse a sandboxed pop-up's alone: whatwg/html#8481.)
    // (…the host asked nothing where both are "unsafe-none", which match: every hop of a page that sets none)
    fn enforce<E>(&mut self, response: Coop, csp: Option<&str>, url: &str, facts: impl FnOnce() -> Result<(String, bool, u32), E>) -> Result<bool, E> {
        let mut origin = http_origin(url).unwrap_or_default();
        if self.coop != Coop::UnsafeNone || response != Coop::UnsafeNone {
            if self.facts.is_none() {
                self.facts = Some(facts()?);
            }
            let (document_origin, initial, popup) = self.facts.clone().unwrap_or_default();
            let sandbox = popup | crate::sandbox::sandboxing(csp, None);
            if sandbox & crate::sandbox::ORIGIN != 0 {
                "null".clone_into(&mut origin);
            }
            let from = self.origin.get_or_insert(document_origin);
            self.switch |= crate::coop::switch_needed(initial, from, self.coop, &origin, response);
            if response != Coop::UnsafeNone && popup != 0 {
                return Ok(false);
            }
        }
        self.coop = response;
        self.origin = Some(origin);
        Ok(true)
    }
}

// (…a command and its payload, as the host reads it: `[name, *payload]`)
pub(crate) fn command(ruby: &Ruby, name: &str, payload: &[Value]) -> RArray {
    let out = ruby.ary_new_capa(payload.len() + 1);
    let _ = out.push(name);
    for v in payload {
        let _ = out.push(*v);
    }
    out
}

// `NavigationFetch::start`'s answer for a navigation to `url` by `method` — and, `refuses_data`, a document's navigation
// of a top-level traversable, `refused` for a `data:` URL it would render, or none at all (`data_navigation`), before
// anything of the navigation begins (navigate.rs, a top-level traversable's: its document is asked whether it may be
// unloaded only for one that goes on; `frame_route`, a frame's).
pub(crate) fn start(url: &str, method: &str, refuses_data: bool) -> &'static str {
    let parsed = ada_url::Url::parse(url, None).ok();
    let protocol = parsed.as_ref().map_or("", |u| u.protocol());
    if parsed.as_ref().is_some_and(crate::url_ops::matches_about_blank) {
        "about_blank"
    } else if method == "GET" && protocol == "blob:" {
        "blob"
    } else if protocol == "data:" {
        if refuses_data && !data_downloads(url) { "refused" } else { "data" }
    } else if protocol == "about:" || (method != "GET" && !matches!(protocol, "http:" | "https:")) {
        "fail"
    } else {
        "fetch"
    }
}
// Whether a navigation to `url` is handed to external software, its navigable staying at the document it is at (HTML
// "navigate": a URL of no fetch scheme, `javascript:` apart, a `mailto:`'s). Chrome and Firefox.
pub(crate) fn hands_off(url: &str) -> bool {
    ada_url::Url::parse(url, None).is_ok_and(|u| !matches!(u.protocol(), "about:" | "blob:" | "data:" | "file:" | "http:" | "https:" | "javascript:"))
}

// Native.frame_route(url, method) -> where a frame's navigation to `url` by `method` goes, of its URL's scheme (HTML
// "navigate", Fetch "scheme fetch"): `none` — handed to external software (`hands_off`), the frame left at its document
// — `fail` — a request but a GET no fetch here answers (`start`: a form's POST to a `blob:` or `javascript:` URL, or to
// about:srcdoc; one to about:blank or a `data:` URL is answered as a GET is), the frame's error document — `fetch` — an
// HTTP(S) URL, its request the host's to make — `blank` — one that matches about:blank, a document made of none —
// `blob` — a GET of a `blob:` URL, its blob's bytes — `local` — a `data:` URL or another `about:` one (about:srcdoc),
// the frame's container's to make of its URL — `javascript` — a `javascript:` URL, run in the document it is at, which
// unloads nothing — or `other`: no URL a navigation of the frame's container makes anything of but a network error.
pub(crate) fn frame_route(url: String, method: String) -> &'static str {
    let method = method.to_ascii_uppercase();
    let protocol = ada_url::Url::parse(&url, None).map(|u| u.protocol().to_owned()).unwrap_or_default();
    if hands_off(&url) {
        return "none";
    }
    match (start(&url, &method, false), protocol.as_str()) {
        (_, "http:" | "https:") => "fetch",
        ("fail", _) if method != "GET" => "fail",
        ("about_blank", _) => "blank",
        ("blob", _) => "blob",
        (_, "data:" | "about:") => "local",
        (_, "javascript:") => "javascript",
        _ => "other",
    }
}

// What a navigation to the `data:` URL `url` comes to, Fetch's scheme fetch its response: `fail` where it is no data:
// URL's (a network error); `download` where its MIME type makes no document (mime.rs `makes_document`) — handed off,
// whoever navigates; else `document`, of a new opaque origin. A document's navigation of a top-level traversable to one
// that is no download is refused before it begins (`start`, `refuses_data`): HTML has no such rule; Chrome and Firefox
// refuse a link's, a form's, `location`'s, a refresh's, `open(url, '_self')`'s, leave a new window one opens at
// about:blank, and let the user's — the address bar, the driver's `visit` — and a download through (measured
// 2026-10-30 and 2026-11-01).
pub(crate) fn data_navigation(url: &str) -> (&'static str, Option<(String, Vec<u8>)>) {
    let is_data = url.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("data:"));
    match is_data.then(|| crate::data_url::process(url)).flatten() {
        None => ("fail", None),
        Some(r) if crate::mime::load(Some(&r.0), &r.1) == crate::mime::Load::Download => ("download", Some(r)),
        Some(r) if crate::mime::load(Some(&r.0), &r.1) == crate::mime::Load::Inline => ("inline", Some(r)),
        Some(r) => ("document", Some(r)),
    }
}
// …whether it is a download, its MIME type read alone — its body decoded only where the type needs it (an unknown one's:
// mime.rs `needs_body`).
fn data_downloads(url: &str) -> bool {
    match crate::data_url::mime_type(url) {
        Some(mime) if crate::mime::needs_body(Some(&mime)) => data_navigation(url).0 == "download",
        Some(mime) => crate::mime::load(Some(&mime), b"") == crate::mime::Load::Download,
        None => false,
    }
}

// The schemes a fetch goes to (Fetch "fetch scheme"): a navigation redirected to any other is handed off.
const FETCH_SCHEMES: [&str; 6] = ["about:", "blob:", "data:", "file:", "http:", "https:"];

// The request a navigation's fetch is made of (`NavigationFetch::of`), as navigate.rs chooses it: its `method`, `url`,
// whether its body is empty (`body_empty`), its `referrer` (the referrer source, none none) and `referrer_policy`, its
// `initiator` (the URL Sec-Fetch-Site and the request's origin are of, none none), its `kept_initiator` (a script's
// replay's: the initiator origin its entry's document state keeps, serialized, which Sec-Fetch-Site measures from in the
// initiator's place — none where it keeps none, or for any other navigation), its `origin` (the request's origin serialized, where it is not its initiator's — a re-post's, the one it was first sent with: the document state's
// initiator origin), `origin_null` (an opaque initiator's: its origin `null`, its site cross-site),
// `initiator_cross_site_ancestor` (whether the initiating document has a cross-site ancestor: referrer.rs
// `requestClient`), `ancestors` (the document origins above the navigable its cookies are judged by — none none, each
// none for one not known), `dest` (its destination: `document` a top-level navigable's, whose request may retrieve a Lax
// cookie by a safe method and whose response may set a SameSite one; `iframe` a frame's), `user_activated` (whether its
// source snapshot had transient activation), `jar` (the session's cookie jar, 0 none), `sw` (none where no service
// worker can answer it — no registration — else whether its navigable may be controlled at an HTTPS URL and the
// top-level site a registration is matched in: none each hop's URL's), `reloaded_cross_site` (a reload through a user
// interface element's: whether the request the document it reloads was reached by was cross-site — none for any other
// navigation), `client_origin` (a traversal's or a user's reload's, of no initiator: its request's client's origin
// serialized — its navigable's active document's, as HTML "apply the history step" snapshots that document's source
// snapshot params where none is given, "as if navigable navigated itself" — which its redirect-taint is walked with in
// place of `origin`), `traversed_initiator` (a top-level replay's: its entry's document state's initiator origin,
// serialized — which its cookies are judged by alone, Fetch's step 2), `traversable` (a top-level traversable's, by its
// number: the opener policy of its document — session_history.rs `opener_policy_of` — is what its responses' are
// enforced against: `respond`; none a frame's) and `commit` (what it does to its session history: navigation_commit.rs).
pub(crate) struct FetchRequest {
    pub(crate) method: String,
    pub(crate) url: String,
    pub(crate) body_empty: bool,
    pub(crate) referrer: Option<String>,
    pub(crate) referrer_policy: String,
    pub(crate) initiator: Option<String>,
    pub(crate) kept_initiator: Option<String>,
    pub(crate) origin: Option<String>,
    pub(crate) origin_null: bool,
    pub(crate) initiator_cross_site_ancestor: bool,
    pub(crate) ancestors: Option<Vec<Option<String>>>,
    pub(crate) dest: String,
    pub(crate) user_activated: bool,
    pub(crate) jar: u64,
    pub(crate) sw: Option<(bool, Option<String>)>,
    pub(crate) reloaded_cross_site: Option<bool>,
    pub(crate) client_origin: Option<String>,
    pub(crate) traversed_initiator: Option<String>,
    pub(crate) traversable: Option<u64>,
    pub(crate) commit: Option<Commit>,
}

// A hop to make (`NavigationFetch::hop`): its method and URL, the headers its network request carries (its Rack env's
// `HTTP_*` pairs: `request_headers`), its referrer source and policy, the site Sec-Fetch-Site latched so far, whether its
// origin is tainted `null`, whether the documents above the navigable are cross-site to it, its cookie context, and the
// top-level site a service worker that may answer it is matched in (none where none may: `sw_site`).
pub(crate) struct Hop {
    pub(crate) method: String,
    pub(crate) target: String,
    pub(crate) headers: Vec<(&'static str, Vec<u8>)>,
    pub(crate) ref_source: Option<String>,
    pub(crate) ref_policy: Option<String>,
    pub(crate) site: Option<&'static str>,
    pub(crate) tainted: bool,
    pub(crate) frame_cross: bool,
    pub(crate) cookies: u32,
    pub(crate) worker_site: Option<String>,
}

// What a hop's response makes of the navigation (`NavigationFetch::respond`), HTML "create navigation params by fetching"
// and "navigate":
// - `Fail` — a network error, its error document at `target`: a response whose opener policy is enforced against a
//   navigable sandboxed (by its popup sandboxing flags or the response's Content-Security-Policy: HTML's
//   finalSandboxFlags, step 12.3), or a redirect that is not followed (`redirect`);
// - `Redirect` — the next hop, its body gone where it makes a GET, a hop to another origin wanting the reserved client made
//   anew (`redirect`);
// - `HandOff` — a redirect to a URL of no fetch scheme, the navigable keeping its document;
// - `NoContent` — a 204 / 205: the navigation aborted, the navigable at the document it is at, no `load` and no session
//   history entry (HTML "populate a session history entry's document"; Chrome, measured 2026-10-24: the page's link and
//   form, a frame's form, link, `location` and `src` alike);
// - `Download` — a response that downloads (its Content-Disposition, or a type that makes no document: mime.rs
//   `document_type`): handed off to be saved, no document made;
// - `Inline` — a PDF, its viewer's document for inline content (mime.rs `Load::Inline`);
// - `Sniff` — one whose body says which, and the type of its document (mime.rs `load`);
// - `Document` — the document it makes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Outcome {
    Fail,
    Redirect { to_get: bool, new_client: bool },
    HandOff,
    NoContent,
    Download,
    Inline,
    Sniff,
    Document,
}

impl NavigationFetch {
    // The fetch `request` describes.
    pub(crate) fn of(request: FetchRequest) -> Self {
        let FetchRequest {
            method,
            url,
            body_empty,
            referrer,
            referrer_policy,
            initiator,
            kept_initiator,
            origin,
            origin_null: initiator_opaque,
            initiator_cross_site_ancestor,
            ancestors,
            dest,
            user_activated,
            jar,
            sw,
            reloaded_cross_site,
            client_origin,
            traversed_initiator,
            traversable,
            mut commit,
        } = request;
        let initiator = initiator.filter(|u| !u.is_empty());
        let (site_from, site_opaque) = match kept_initiator {
            Some(kept) => (Some(kept.clone()), kept == "null"),
            None => (initiator.clone(), initiator_opaque),
        };
        let given_origin = origin.filter(|o| !o.is_empty());
        let has_origin = initiator.is_some() || given_origin.is_some();
        let origin = given_origin.or_else(|| initiator.as_deref().and_then(http_origin));
        let dest = if dest.is_empty() { "iframe".to_owned() } else { dest };
        let opaque = initiator_opaque || origin.as_deref() == Some("null");
        let judged_origin = match client_origin.filter(|o| !o.is_empty()) {
            Some(client) => client,
            None if initiator_opaque => "null".to_owned(),
            None => origin.clone().unwrap_or_else(|| "null".to_owned()),
        };
        if let Some(c) = commit.as_mut() {
            c.at(&url);
        }
        let coop = traversable.map(|id| CoopEnforcement {
            coop: crate::session_history::opener_policy_of(id),
            origin: None,
            facts: None,
            switch: false,
            stand_in: crate::session_history::loopback_stand_in_of(id),
        });
        NavigationFetch {
            origin: judged_origin,
            user_activated,
            has_origin,
            jar,
            sw,
            coop: RefCell::new(coop),
            commit: RefCell::new(commit),
            sandboxed: std::cell::Cell::new(false),
            st: RefCell::new(Nav {
                chain: RequestChain {
                    method: if method.is_empty() { "GET".to_owned() } else { method.to_ascii_uppercase() },
                    target: url,
                    headers: Vec::new(),
                    body_empty,
                    body_streamed: false,
                    effective_origin: if opaque { Some("null".to_owned()) } else { origin },
                    taint: RedirectTaint::default(),
                    ref_policy: Some(referrer_policy),
                    ref_source: referrer.filter(|u| !u.is_empty()),
                    passed: Vec::new(),
                    dispatches: 0,
                },
                initiator,
                initiator_opaque,
                initiator_cross_site_ancestor,
                site_from,
                site: site_opaque.then_some("cross-site"),
                traversed_initiator: traversed_initiator.filter(|o| !o.is_empty()),
                ancestors,
                top_level: dest == "document",
                reloaded_cross: reloaded_cross_site,
                cross: false,
                cookies: 0,
                allow: Vec::new(),
                answered: (0, None, None),
            }),
            dest,
        }
    }

    // The hop to make (`Hop`) — through a service worker that controls it, where one may (`worker_site`: `sw_site`), or the
    // network, whose request carries its `headers` (`request_headers`, its cookies from the jar at `now`). (…never a
    // 22nd: `redirect` fails the 21st's redirect as it is reached)
    pub(crate) fn hop(&self, now: f64) -> Hop {
        let mut st = self.st.borrow_mut();
        st.chain.dispatch();
        let (frame_cross, cookies) = st.cookies();
        st.cross = cookies & crate::cookie_jar::CROSS_SITE != 0;
        st.cookies = cookies;
        if let Some(commit) = self.commit.borrow_mut().as_mut() {
            commit.crossed(st.cross);
        }
        Hop {
            headers: self.request_headers(&st, now),
            method: st.chain.method.clone(),
            target: st.chain.target.clone(),
            ref_source: st.chain.ref_source.clone(),
            ref_policy: st.chain.ref_policy.clone(),
            site: st.site,
            tainted: st.chain.effective_origin.as_deref() == Some("null"),
            frame_cross,
            cookies,
            worker_site: self.sw_site(&st.chain.target),
        }
    }

    // The top-level site a service worker registration that may answer a hop to `target` is matched in — none where no
    // worker may: no registration, or an HTTPS URL its navigable may not be controlled at (an insecure ancestor). (…an
    // http one is let through whatever the ancestors: a scope prefix-matches its client URL, so an https registration
    // never controls it)
    fn sw_site(&self, target: &str) -> Option<String> {
        let (secure, site) = self.sw.as_ref()?;
        if !*secure && target.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://")) {
            return None;
        }
        Some(site.clone().unwrap_or_else(|| crate::realm_location::site(target).unwrap_or_default()))
    }

    // The headers a hop's network request carries of the navigation (its Rack env keys): its Fetch metadata (Fetch
    // "append the Fetch metadata headers for a request": Sec-Fetch-Site the initiator's relation to the hop widened across
    // the chain (`Nav::site_from`) — `none` a user's, an opaque initiator's cross-site — Sec-Fetch-Mode `navigate`, its destination, and
    // Sec-Fetch-User where its source snapshot had transient activation); its `Upgrade-Insecure-Requests` (Upgrade Insecure
    // Requests §3.2.1, which any navigation's has in Chrome 159 and Firefox 162); its Referer (the chain's: its policy over the
    // source the previous hop left, as a URL is sent: referrer.rs `referrer_url`); its Origin, an unsafe method's alone
    // (Fetch "append a request `Origin` header": `null` once a redirect tainted it or its initiator is opaque, and where
    // its referrer policy withholds it); and its cookies, the jar's for its URL in the hop's context — none where a service
    // worker may answer the hop first: Fetch reads them as the network request is made, after the worker's leg (and its
    // preload), which may set some, so the host attaches them then.
    fn request_headers(&self, st: &Nav, now: f64) -> Vec<(&'static str, Vec<u8>)> {
        let target = &st.chain.target;
        let site = wider_site(st.site, fetch_site(st.site_from.as_deref().unwrap_or(""), target));
        let mut out: Vec<(&'static str, Vec<u8>)> = vec![
            ("HTTP_SEC_FETCH_SITE", site.as_bytes().to_vec()),
            ("HTTP_SEC_FETCH_MODE", b"navigate".to_vec()),
            ("HTTP_SEC_FETCH_DEST", self.dest.as_bytes().to_vec()),
            ("HTTP_UPGRADE_INSECURE_REQUESTS", b"1".to_vec()),
        ];
        if self.user_activated {
            out.push(("HTTP_SEC_FETCH_USER", b"?1".to_vec()));
        }
        if let Some(referer) = st.chain.referer().as_deref().and_then(crate::referrer::referrer_url) {
            out.push(("HTTP_REFERER", referer.into_bytes()));
        }
        if self.has_origin && !matches!(st.chain.method.as_str(), "GET" | "HEAD") {
            let origin = st.chain.effective_origin.as_deref().unwrap_or("null");
            let policy = st.chain.ref_policy.as_deref().unwrap_or("");
            out.push(("HTTP_ORIGIN", crate::referrer::origin_header(origin, policy, target, false).as_bytes().to_vec()));
        }
        if self.jar != 0 && self.sw_site(target).is_none() {
            let cookies = crate::cookie_jar::retrieve(self.jar, target, st.cookies, now);
            if !cookies.is_empty() {
                out.push(("HTTP_COOKIE", cookies));
            }
        }
        out
    }

    // Whether the response whose fields are `fields` needs the facts of the document the navigation leaves to have its
    // opener policy enforced (`CoopEnforcement::enforce`): a top-level traversable's, where a policy but "unsafe-none" is
    // in play and they were not given yet.
    pub(crate) fn wants_facts(&self, fields: &ResponseFields) -> bool {
        let slot = self.coop.borrow();
        let Some(c) = slot.as_ref() else { return false };
        c.facts.is_none() && (c.coop != Coop::UnsafeNone || fields.opener_policy(&self.st.borrow().chain.target, c.stand_in) != Coop::UnsafeNone)
    }

    // What the hop's response — of status `status`, its fields `fields` — makes of the navigation (`Outcome`), its
    // Set-Cookie stored first in the hop's cookie context at `now` (none for a response no network made: a service
    // worker's, whose own fetches store theirs). A top-level traversable's opener policy is enforced on each, a redirect's
    // too (`enforce_coop`), `facts` those of the document the navigation leaves, `[origin, initial about:blank, popup
    // sandboxing flags]`, where they are needed (`wants_facts`).
    pub(crate) fn respond(&self, status: u32, fields: &ResponseFields, now: Option<f64>, facts: Option<(String, bool, u32)>) -> Outcome {
        if let Some(now) = now.filter(|_| self.jar != 0) {
            let st = self.st.borrow();
            crate::cookie_jar::store_lines(self.jar, &st.chain.target, &fields.set_cookie, st.cookies, now);
        }
        if !self.enforce_coop(fields, facts) {
            return Outcome::Fail;
        }
        self.st.borrow_mut().allow.push(fields.timing_allow_origin.clone());
        if let Some(locations) = fields.redirect_locations(status) {
            return self.redirect(status, &locations, fields.referrer_policy);
        }
        self.st.borrow_mut().answered = (status, fields.content_encoding.clone(), fields.server_timing.clone());
        self.sandboxed.set(crate::sandbox::sandboxing(fields.csp.as_deref(), None) & crate::sandbox::ORIGIN != 0);
        if matches!(status, 204 | 205) {
            Outcome::NoContent
        } else if fields.downloads() {
            Outcome::Download
        } else if fields.inline() {
            Outcome::Inline
        } else if fields.sniffs() {
            Outcome::Sniff
        } else {
            Outcome::Document
        }
    }

    // HTML "enforce a response's opener policy" (`CoopEnforcement::enforce`), true where the navigation goes on.
    fn enforce_coop(&self, fields: &ResponseFields, facts: Option<(String, bool, u32)>) -> bool {
        let mut slot = self.coop.borrow_mut();
        let Some(result) = slot.as_mut() else { return true };
        let target = self.st.borrow().chain.target.clone();
        let policy = fields.opener_policy(&target, result.stand_in);
        result.enforce(policy, fields.csp.as_deref(), &target, || Ok::<_, std::convert::Infallible>(facts.unwrap_or_default())).unwrap_or(true)
    }

    // What a redirect response of the hop makes of the navigation, its Location fields `locations`, its
    // `Referrer-Policy` (parsed) `policy`: the next hop (`Outcome::Redirect`), its request a GET where the redirect makes
    // one, a hop to another origin wanting the reserved client made anew — a hand-off — a URL of no fetch scheme
    // (`mailto:`, an app's own), handed off to external software, the navigable keeping its document (HTML "create
    // navigation params by fetching": non-fetch-scheme navigation params) — or a network error: a Location no URL, one
    // given more than once differently, a fetch scheme no HTTP(S) one, a port blocked, the 21st hop.
    fn redirect(&self, status: u32, locations: &[Vec<u8>], policy: Option<&str>) -> Outcome {
        let mut st = self.st.borrow_mut();
        // (…the 21st hop's redirect a network error as it is reached — Fetch "HTTP-redirect fetch": a request redirected 20
        // times already — not a hop of its own)
        if st.chain.dispatches > MAX_REDIRECTS {
            return Outcome::Fail;
        }
        let target = st.chain.target.clone();
        // (…the Referer it sent: the next hop's referrer source; the site it was at, latched)
        let sent = st.chain.referer();
        st.site = Some(wider_site(st.site, fetch_site(st.site_from.as_deref().unwrap_or(""), &target)));
        let judged = Judged { cors: false, origin: &self.origin, tainting_cors: false };
        match st.chain.follow(status, locations, &judged) {
            Followed::Follow(from, to_get) => {
                st.chain.refer_on(sent, policy.map(str::to_owned));
                let new_client = http_origin(&from) != http_origin(&st.chain.target);
                if let Some(commit) = self.commit.borrow_mut().as_mut() {
                    commit.redirected(&st.chain.target, st.chain.method == "GET");
                }
                Outcome::Redirect { to_get, new_client }
            }
            Followed::Answer | Followed::Fail => {
                let handed_off = match locations {
                    [one] => ada_url::Url::parse(&String::from_utf8_lossy(one), Some(&target)).is_ok_and(|u| !FETCH_SCHEMES.contains(&u.protocol())),
                    _ => false,
                };
                if handed_off { Outcome::HandOff } else { Outcome::Fail }
            }
        }
    }

    // What the navigation's URL makes of it before any request (HTML "navigate", Fetch "scheme fetch"): `about_blank` — a
    // URL that matches about:blank (url_ops.rs `matches_about_blank`), a document made of none, whatever its method —
    // `blob` — a GET of a `blob:` URL, its blob's document — `fail` — a network error: any other `about:` URL
    // (`about:BLANK` too: Fetch "scheme fetch" answers about:blank alone), any request but a GET to a URL no HTTP(S) one
    // (a `blob:` URL is fetched by a GET alone), a traversal's of an entry a POST made (`Commit::posts_none`) that kept
    // no response of it (`posted`) — `data` — a `data:` URL, its own response (`data_navigation`) — or `fetch`, its hops
    // to make (`hop`).
    pub(crate) fn start(&self) -> &'static str {
        let posts_none = self.commit.borrow().as_ref().is_some_and(|c| c.posts_none() && c.posted().is_none());
        let st = self.st.borrow();
        if posts_none && st.chain.method == "POST" { "fail" } else { start(&st.chain.target, &st.chain.method, false) }
    }

    // The response a traversal's POST came to as its entry kept it, which answers it (`Commit::posted`); and the one a
    // POST sent now does, its entry's to keep.
    pub(crate) fn posted(&self) -> Option<std::sync::Arc<Posted>> {
        self.commit.borrow().as_ref().filter(|_| self.request_method() == "POST").and_then(Commit::posted)
    }
    pub(crate) fn keep_posted(&self, posted: Option<Posted>) {
        self.commit_with(|c| c.keep_posted(posted));
    }

    // Whether the navigation's responses need a browsing context group switch (`enforce_coop`).
    pub(crate) fn coop_switch(&self) -> bool {
        self.coop.borrow().as_ref().is_some_and(|c| c.switch)
    }

    // The request as it stands, the Referer its last hop sent — the referrer of the document its response makes — and
    // whether that hop's cookies were cross-site: the request the document was reached by, which a reload of it through a
    // user interface element is judged by.
    pub(crate) fn target(&self) -> String {
        self.st.borrow().chain.target.clone()
    }
    // …made of `url` in its place (mixed_content.rs).
    pub(crate) fn upgrade(&self, url: String) {
        if let Some(commit) = self.commit.borrow_mut().as_mut() {
            commit.upgraded(&url);
        }
        self.st.borrow_mut().chain.target = url;
    }
    pub(crate) fn request_method(&self) -> String {
        self.st.borrow().chain.method.clone()
    }
    pub(crate) fn redirected(&self) -> bool {
        self.st.borrow().chain.redirected()
    }
    pub(crate) fn referrer(&self) -> Option<String> {
        self.st.borrow().chain.referer()
    }
    // How the document its last response makes came, its body of `encoded` bytes on the wire and `decoded` undone — a local
    // scheme's of no response of the network's, its status 200 — its servers having taken `took` over it
    // (navigation_timing.rs), its service worker's part of it the host's to add (navigate.rs `navigated`).
    pub(crate) fn fetched(&self, encoded: f64, decoded: f64, took: [f64; 3], cached: Option<String>) -> crate::navigation_timing::Fetched {
        let st = self.st.borrow();
        let hidden = st.chain.ref_policy.as_deref() == Some("no-referrer");
        let (redirects, crossed_origins) = crate::navigation_timing::redirects_shown(&st.chain.url_list(), &st.allow, hidden);
        let (status, content_encoding, server_timing) = st.answered.clone();
        crate::navigation_timing::Fetched { status: if status == 0 { 200 } else { status }, redirects, crossed_origins, encoded, decoded, content_encoding, server_timing, took, cached, ..Default::default() }
    }
    // …and what the entry its container's document files of it is told of its hops.
    pub(crate) fn timing(&self) -> crate::resource_timing::Chain {
        let st = self.st.borrow();
        crate::resource_timing::Chain::of_navigation(&self.origin, &st.chain.url_list(), &st.allow)
    }
    pub(crate) fn cross_site(&self) -> bool {
        self.st.borrow().cross
    }

    // Whether a document of a local scheme it makes takes the opener policy the host gives (`local_policy`): none where its
    // entry kept one — a replay's (`Commit::local_policy`).
    pub(crate) fn asks_policy(&self) -> bool {
        self.commit.borrow().as_ref().and_then(Commit::replayed_policy).is_none()
    }

    // A top-level navigation's or a frame's (`commit`), step by step — each the step the host takes (navigation_commit.rs
    // `Step`), its session history done with as that says; `policy` the opener policy a document of a local scheme
    // inherits, where `asks_policy`. The first, what its URL makes of it before any request (`start`): its hops to make,
    // its blob to give (`blob_commit`), about:blank's document, a `data:` URL's response's (`data_navigation`), an error
    // document.
    pub(crate) fn begin_commit(&self, policy: Option<String>) -> Step {
        let start = self.start();
        let url = self.target();
        self.commit_with(|c| c.begin(&url));
        let step = match start {
            "about_blank" => {
                // (…a replay's its entry's document state's: `Commit::replayed_origin`)
                let replayed = self.commit.borrow().as_ref().and_then(Commit::replayed_origin);
                let st = self.st.borrow();
                let creator = replayed.unwrap_or_else(|| st.initiator.as_deref().filter(|_| !st.initiator_opaque).and_then(http_origin));
                drop(st);
                Step::AboutBlank(creator, self.local_policy(policy))
            }
            "blob" => Step::Blob,
            "data" => match data_navigation(&url) {
                ("download", Some((mime, bytes))) => Step::Download(Some(mime), Some(bytes)),
                ("inline", Some((mime, _))) => Step::Inline(Some(mime), None),
                ("document", response @ Some(_)) => Step::Document(response),
                _ => Step::Error,
            },
            "fetch" => Step::Fetch,
            _ => Step::Error,
        };
        self.ended(step)
    }
    // …what the blob of a `blob:` URL's GET makes of it, its type `given` (none none) and its bytes `bytes` (mime.rs `load`)
    // — none none, which no store resolved: a network error. The blob its document is made of kept by its entry, as the URL
    // record a session history entry keeps keeps its blob URL entry (URL parser): what a traversal or a reload of it
    // fetches again, revoked since or not.
    pub(crate) fn blob_commit(&self, given: Option<String>, bytes: Option<&[u8]>, policy: Option<String>) -> Step {
        let given = given.unwrap_or_default();
        let step = match bytes {
            None => Step::Error,
            Some(bytes) => {
                let load = blob_load(&given, bytes);
                if !matches!(load, crate::mime::Load::Download) {
                    let blob: std::sync::Arc<[u8]> = bytes.into();
                    self.commit_with(|c| c.keep_blob(blob, &given));
                }
                match load {
                    crate::mime::Load::Download => Step::Download(Some(given), None),
                    crate::mime::Load::Inline => Step::Inline(Some(given), Some(self.local_policy(policy))),
                    crate::mime::Load::Document(essence) => {
                        let ctype = if given.is_empty() { essence } else { given };
                        Step::BlobDocument(ctype, self.local_policy(policy))
                    }
                }
            }
        };
        self.ended(step)
    }
    // …what its last hop's `outcome` makes of it.
    pub(crate) fn response_commit(&self, outcome: Option<Outcome>) -> Step {
        let step = match outcome {
            Some(Outcome::HandOff | Outcome::NoContent) => Step::None,
            Some(Outcome::Download) => Step::Download(None, None),
            Some(Outcome::Inline) => Step::Inline(None, None),
            Some(Outcome::Document) => Step::Document(None),
            _ => Step::Error,
        };
        self.ended(step)
    }

    // The host done with it, whatever became of it — another navigation ended it, the host failed in it — what it holds
    // let go (`Commit::let_go`).
    pub(crate) fn close(&self) {
        self.commit_with(Commit::let_go);
    }
    fn commit_with(&self, f: impl FnOnce(&mut Commit)) {
        if let Some(commit) = self.commit.borrow_mut().as_mut() {
            f(commit);
        }
    }
    fn local_policy(&self, given: Option<String>) -> String {
        if let Some(kept) = self.commit.borrow().as_ref().and_then(Commit::replayed_policy) {
            return kept;
        }
        let policy = given.unwrap_or_else(|| "unsafe-none".to_owned());
        self.commit_with(|c| c.keep_policy(&policy));
        policy
    }
    fn ended(&self, step: Step) -> Step {
        let sandboxed = self.sandboxed.get() && matches!(step, Step::Document(None));
        let sent = self.referrer();
        self.commit_with(|c| {
            c.sent(sent);
            c.end(&step, sandboxed);
        });
        step
    }
}

// What a blob of type `given` ('' none) and bytes `bytes` loads as (mime.rs `load`, of its first bytes).
pub(crate) fn blob_load(given: &str, bytes: &[u8]) -> crate::mime::Load {
    crate::mime::load(Some(given).filter(|t| !t.is_empty()), &bytes[..bytes.len().min(1445)])
}

// A `Step` as the host reads it: ['fetch'], ['blob'], ['none'], ['download', type, bytes] (a local scheme's type, a
// `data:` URL's bytes; nil each else), ['error'], ['inline', type, policy] (a local scheme's response type, the opener
// policy a blob's takes; nil each else), ['about_blank', creator origin, policy], ['blob_document', type, policy],
// ['document', type, bytes] (a `data:` URL's; nil each the host's response).
pub(crate) fn step_for_ruby(ruby: &Ruby, step: Step) -> RArray {
    let response = |r: Option<(String, Vec<u8>)>| -> [Value; 2] {
        r.map_or([ruby.qnil().as_value(); 2], |(mime, bytes)| [mime.into_value_with(ruby), ruby.str_from_slice(&bytes).as_value()])
    };
    match step {
        Step::Fetch => command(ruby, "fetch", &[]),
        Step::Blob => command(ruby, "blob", &[]),
        Step::None => command(ruby, "none", &[]),
        Step::Download(mime, bytes) => command(ruby, "download", &[mime.into_value_with(ruby), bytes.map_or(ruby.qnil().as_value(), |b| ruby.str_from_slice(&b).as_value())]),
        Step::Error => command(ruby, "error", &[]),
        Step::Inline(mime, policy) => command(ruby, "inline", &[mime.into_value_with(ruby), policy.into_value_with(ruby)]),
        Step::AboutBlank(creator, policy) => command(ruby, "about_blank", &[creator.into_value_with(ruby), policy.into_value_with(ruby)]),
        Step::BlobDocument(mime, policy) => command(ruby, "blob_document", &[mime.into_value_with(ruby), policy.into_value_with(ruby)]),
        Step::Document(r) => command(ruby, "document", &response(r)),
    }
}

// …and what the document it makes is made of besides its response (`Step::made`), as the host hands it document_init.rs
// `documentInit` — a key each that is set: `inline`, `origin` ('null'), `coop`, `content_type`, `initiator` (`source`,
// `[referrer policy, CSP list]`, nil for none), `about_origin` (nil an opaque one), `replay`.
pub(crate) fn made_for_ruby(ruby: &Ruby, made: crate::navigation_commit::Made, source: Option<(String, Option<String>)>) -> magnus::RHash {
    let hash = ruby.hash_new();
    let set = |k: &str, v: Value| {
        let _ = hash.aset(ruby.to_symbol(k), v);
    };
    if made.inline {
        set("inline", ruby.qtrue().as_value());
    }
    if made.opaque {
        set("origin", "null".into_value_with(ruby));
    }
    if let Some(coop) = made.coop {
        set("coop", coop.into_value_with(ruby));
    }
    if let Some(ty) = made.content_type {
        set("content_type", ty.into_value_with(ruby));
    }
    if made.initiator {
        set("initiator", source.into_value_with(ruby));
    }
    if let Some(origin) = made.about_origin {
        set("about_origin", origin.into_value_with(ruby));
    }
    if made.replay {
        set("replay", ruby.qtrue().as_value());
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frames_navigation_goes_where_its_urls_scheme_says() {
        let route = |url: &str, method: &str| frame_route(url.to_owned(), method.to_owned());
        assert_eq!(route("HTTPS://a.test/", "post"), "fetch");
        assert_eq!(route("mailto:a@a.test", "GET"), "none");
        assert_eq!((route("about:blank#x", "GET"), route("about:blank", "POST")), ("blank", "blank"));
        assert_eq!((route("about:srcdoc", "GET"), route("about:BLANK", "GET"), route("Data:,x", "POST")), ("local", "local", "local"));
        assert_eq!((route("blob:https://a.test/1", "GET"), route("blob:https://a.test/1", "POST")), ("blob", "fail"));
        assert_eq!((route("javascript:1", "GET"), route("javascript:1", "POST")), ("javascript", "fail"));
        assert_eq!((route("file:///x", "GET"), route("/relative", "GET")), ("other", "other"));
    }

    #[test]
    fn a_top_level_data_navigation_is_the_users_or_a_download() {
        assert_eq!(start("data:,x", "GET", false), "data");
        assert_eq!(start("DATA:,x", "POST", false), "data");
        assert_eq!(start("Data:,x", "GET", true), "refused");
        assert_eq!(start("data:text/plain;base64,%", "GET", true), "refused");
        assert_eq!(start("data:application/zip,x", "GET", true), "data");
        assert_eq!(start("http://a.test/", "GET", true), "fetch");
        assert_eq!(data_navigation("data:text/html,<p>x").0, "document");
        let (verdict, response) = data_navigation("data:application/octet-stream;base64,YWJj");
        assert_eq!((verdict, response), ("download", Some(("application/octet-stream".to_owned(), b"abc".to_vec()))));
        assert_eq!(data_navigation("data:text/plain;base64,%").0, "fail");
    }

    fn nav(method: &str, url: &str, initiator: &str) -> Nav {
        Nav {
            chain: RequestChain {
                method: method.to_owned(),
                target: url.to_owned(),
                headers: Vec::new(),
                body_empty: false,
                body_streamed: false,
                effective_origin: http_origin(initiator),
                taint: RedirectTaint::default(),
                ref_policy: None,
                ref_source: Some(initiator.to_owned()),
                passed: Vec::new(),
                dispatches: 0,
            },
            initiator: Some(initiator.to_owned()),
            initiator_opaque: false,
            initiator_cross_site_ancestor: false,
            site_from: Some(initiator.to_owned()),
            site: None,
            traversed_initiator: None,
            ancestors: Some(vec![Some("http://a.test/top".to_owned())]),
            top_level: false,
            reloaded_cross: None,
            cross: false,
            cookies: 0,
            allow: Vec::new(),
            answered: (0, None, None),
        }
    }

    #[test]
    fn a_network_hop_carries_its_fetch_metadata_referer_and_origin() {
        let fetch = |st: Nav, has_origin: bool| NavigationFetch {
            origin: "http://a.test".to_owned(),
            dest: "iframe".to_owned(),
            user_activated: true,
            has_origin,
            jar: 0,
            sw: None,
            st: RefCell::new(st),
            coop: RefCell::new(None),
            commit: RefCell::new(None),
            sandboxed: std::cell::Cell::new(false),
        };
        let header = |headers: &[(&str, Vec<u8>)], name: &str| headers.iter().find(|(n, _)| *n == name).map(|(_, v)| String::from_utf8_lossy(v).into_owned());
        let mut st = nav("POST", "http://a.test/form#frag", "http://a.test/page#x");
        st.chain.ref_policy = Some("unsafe-url".to_owned());
        let post = fetch(st, true);
        let headers = post.request_headers(&post.st.borrow(), 0.0);
        assert_eq!(header(&headers, "HTTP_SEC_FETCH_SITE").as_deref(), Some("same-origin"));
        assert_eq!(header(&headers, "HTTP_SEC_FETCH_MODE").as_deref(), Some("navigate"));
        assert_eq!(header(&headers, "HTTP_SEC_FETCH_DEST").as_deref(), Some("iframe"));
        assert_eq!(header(&headers, "HTTP_SEC_FETCH_USER").as_deref(), Some("?1"));
        assert_eq!(header(&headers, "HTTP_REFERER").as_deref(), Some("http://a.test/page"));
        assert_eq!(header(&headers, "HTTP_ORIGIN").as_deref(), Some("http://a.test"));
        // (…tainted by a redirect to another origin and back: Origin `null`, Sec-Fetch-Site the chain's widest)
        {
            let mut st = post.st.borrow_mut();
            let judged = Judged { cors: false, origin: "http://a.test", tainting_cors: false };
            st.site = Some(wider_site(st.site, fetch_site("http://a.test/page", "http://a.test/form")));
            assert!(matches!(st.chain.follow(307, &[b"http://b.test/x".to_vec()], &judged), Followed::Follow(..)));
            st.site = Some(wider_site(st.site, fetch_site("http://a.test/page", "http://b.test/x")));
            assert!(matches!(st.chain.follow(307, &[b"http://a.test/back".to_vec()], &judged), Followed::Follow(..)));
        }
        let headers = post.request_headers(&post.st.borrow(), 0.0);
        assert_eq!(header(&headers, "HTTP_ORIGIN").as_deref(), Some("null"));
        assert_eq!(header(&headers, "HTTP_SEC_FETCH_SITE").as_deref(), Some("cross-site"));
        // (…a GET's none; a navigation no document began none either)
        let get = fetch(nav("GET", "http://a.test/x", "http://a.test/page"), true);
        assert_eq!(header(&get.request_headers(&get.st.borrow(), 0.0), "HTTP_ORIGIN"), None);
        let users = fetch(Nav { initiator: None, site_from: None, ..nav("POST", "http://a.test/x", "http://a.test/page") }, false);
        let headers = users.request_headers(&users.st.borrow(), 0.0);
        assert_eq!(header(&headers, "HTTP_ORIGIN"), None);
        assert_eq!(header(&headers, "HTTP_SEC_FETCH_SITE").as_deref(), Some("none"));
    }

    #[test]
    fn a_worker_may_answer_a_hop_where_one_is_registered_and_the_navigable_may_be_controlled() {
        let fetch = |sw: Option<(bool, Option<String>)>| NavigationFetch {
            origin: "null".to_owned(),
            dest: "iframe".to_owned(),
            user_activated: false,
            has_origin: false,
            jar: 0,
            sw,
            st: RefCell::new(nav("GET", "http://a.test/", "")),
            coop: RefCell::new(None),
            commit: RefCell::new(None),
            sandboxed: std::cell::Cell::new(false),
        };
        assert_eq!(fetch(None).sw_site("http://a.test/x"), None);
        // (…a top-level navigable's matched in each hop URL's site; a frame's in its top-level site)
        assert_eq!(fetch(Some((true, None))).sw_site("https://www.a.test/x").as_deref(), Some("https://a.test"));
        assert_eq!(fetch(Some((true, Some("http://top.test".into())))).sw_site("http://a.test/x").as_deref(), Some("http://top.test"));
        // (…an https hop under an insecure ancestor none; an http one all the same)
        let insecure = fetch(Some((false, Some("http://top.test".into()))));
        assert_eq!(insecure.sw_site("HTTPS://a.test/x"), None);
        assert_eq!(insecure.sw_site("http://a.test/x").as_deref(), Some("http://top.test"));
    }

    #[test]
    fn each_response_s_opener_policy_is_enforced_against_the_one_before_it() {
        let fresh = |coop: Coop| CoopEnforcement { coop, origin: None, facts: None, switch: false, stand_in: false };
        let facts = |sandbox: u32| move || Ok::<_, ()>(("http://a.test".to_owned(), false, sandbox));
        // (…none asked of the document where every policy is "unsafe-none")
        let mut none = fresh(Coop::UnsafeNone);
        assert_eq!(none.enforce(Coop::UnsafeNone, None, "http://b.test/", || Err(())), Ok(true));
        assert!(!none.switch && none.facts.is_none());
        // (…a redirect of "same-origin" switches whatever comes after)
        let mut chain = fresh(Coop::UnsafeNone);
        assert_eq!(chain.enforce(Coop::SameOrigin, None, "http://a.test/r", facts(0)), Ok(true));
        assert!(chain.switch);
        assert_eq!(chain.enforce(Coop::UnsafeNone, None, "http://a.test/x", facts(0)), Ok(true));
        assert!(chain.switch);
        // (…the same policy of the same origin, no switch; another origin's, one)
        let mut same = fresh(Coop::SameOrigin);
        assert_eq!(same.enforce(Coop::SameOrigin, None, "http://a.test/y", facts(0)), Ok(true));
        assert!(!same.switch);
        assert_eq!(same.enforce(Coop::SameOrigin, None, "http://b.test/y", facts(0)), Ok(true));
        assert!(same.switch);
        // (…a policy to a navigable sandboxed by its popup flags a network error, by the response's CSP none)
        assert_eq!(fresh(Coop::UnsafeNone).enforce(Coop::SameOrigin, None, "http://a.test/", facts(crate::sandbox::SCRIPTS)), Ok(false));
        assert_eq!(fresh(Coop::UnsafeNone).enforce(Coop::SameOrigin, crate::csp::header_list(&["sandbox".to_owned()], &[]).as_deref(), "http://a.test/", facts(0)), Ok(true));
        assert_eq!(fresh(Coop::UnsafeNone).enforce(Coop::UnsafeNone, crate::csp::header_list(&["sandbox".to_owned()], &[]).as_deref(), "http://a.test/", facts(0)), Ok(true));
    }

    #[test]
    fn a_redirect_latches_the_site_and_narrows_the_referrer_by_its_policy() {
        let mut st = nav("POST", "http://a.test/form", "http://a.test/page");
        let judged = Judged { cors: false, origin: "http://a.test", tainting_cors: false };
        let sent = st.chain.referer();
        st.site = Some(wider_site(st.site, fetch_site("http://a.test/page", "http://a.test/form")));
        assert!(matches!(st.chain.follow(307, &[b"http://b.test/x".to_vec()], &judged), Followed::Follow(_, false)));
        st.chain.refer_on(sent, Some("origin".to_owned()));
        assert_eq!(st.chain.referer().as_deref(), Some("http://a.test/"));
        assert_eq!(wider_site(st.site, fetch_site("http://a.test/page", &st.chain.target)), "cross-site");
        assert!(cross_site_for_cookies(Some("http://a.test/top"), &st.chain.target));
    }

    #[test]
    fn a_hop_sends_its_cookies_as_its_navigable_and_its_site_judge_them() {
        use crate::cookie_jar::{CROSS_SITE, HTTP, LAX_RETRIEVE, TOP_LEVEL_NAV};
        // (…a frame's by the documents above it: cross-site to them, no Lax exception, no top-level one)
        let frame = nav("GET", "http://b.test/f", "http://a.test/page");
        let (frame_cross, ctx) = frame.cookies();
        assert!(frame_cross);
        assert_eq!(ctx & (CROSS_SITE | LAX_RETRIEVE | TOP_LEVEL_NAV), CROSS_SITE);
        // (…a top-level navigation's by its initiator's site: a cross-site GET's request may retrieve a Lax cookie, a
        // POST's not, and either's response may set a SameSite one)
        let top = Nav { ancestors: None, top_level: true, ..nav("GET", "http://b.test/", "http://a.test/page") };
        assert_eq!(top.cookies(), (false, HTTP | CROSS_SITE | LAX_RETRIEVE | TOP_LEVEL_NAV));
        let post = Nav { ancestors: None, top_level: true, ..nav("POST", "http://a.test/", "http://a.test/page") };
        assert_eq!(post.cookies().1 & (CROSS_SITE | LAX_RETRIEVE | TOP_LEVEL_NAV), TOP_LEVEL_NAV);
        // (…an opaque initiator's cross-site wherever it goes)
        let opaque = Nav { initiator_opaque: true, ..post };
        assert_eq!(opaque.cookies(), (false, HTTP | CROSS_SITE | TOP_LEVEL_NAV));
        // (…a reload through a user interface element's by the request it reloads, whatever its own site)
        let reload = Nav { reloaded_cross: Some(true), ..nav("GET", "http://a.test/", "") };
        assert_eq!(reload.cookies(), (false, HTTP | CROSS_SITE));
        let reload = Nav { reloaded_cross: Some(false), initiator: Some("http://b.test/page".into()), ..reload };
        assert_eq!(reload.cookies().1 & CROSS_SITE, 0);
    }

    #[test]
    fn a_hop_back_home_through_another_site_is_tainted_cross_site() {
        use crate::cookie_jar::{CROSS_SITE, LAX_RETRIEVE};
        // (…a → b → a, top-level: its redirect-taint "cross-site" at home — Fetch's "determine the same-site mode", the
        // Lax cookie alone, as Firefox 159 sends it (measured 2026-10-31) — and Sec-Fetch-Site the chain's widest)
        let mut st = Nav { ancestors: None, top_level: true, ..nav("GET", "http://b.test/r", "http://a.test/page") };
        assert_eq!(st.cookies().1 & (CROSS_SITE | LAX_RETRIEVE), CROSS_SITE | LAX_RETRIEVE);
        let judged = Judged { cors: false, origin: "http://a.test", tainting_cors: false };
        st.site = Some(wider_site(st.site, fetch_site("http://a.test/page", &st.chain.target)));
        assert!(matches!(st.chain.follow(302, &[b"http://a.test/home".to_vec()], &judged), Followed::Follow(..)));
        assert_eq!(st.chain.taint, RedirectTaint::CrossSite);
        assert_eq!(st.cookies().1 & (CROSS_SITE | LAX_RETRIEVE), CROSS_SITE | LAX_RETRIEVE);
        assert_eq!(wider_site(st.site, fetch_site("http://a.test/page", &st.chain.target)), "cross-site");
        // (…a → a: no taint, the Strict cookie kept by a top-level GET, step 3 notwithstanding)
        let home = Nav { ancestors: None, top_level: true, ..nav("GET", "http://a.test/x", "http://a.test/page") };
        assert_eq!(home.cookies().1 & (CROSS_SITE | LAX_RETRIEVE), LAX_RETRIEVE);
    }

    #[test]
    fn a_traversal_is_judged_by_its_entrys_initiator_origin() {
        use crate::cookie_jar::{CROSS_SITE, LAX_RETRIEVE};
        let context = |entry: Option<&str>| {
            let st = Nav { ancestors: None, top_level: true, initiator: None, traversed_initiator: entry.map(str::to_owned), ..nav("GET", "http://a.test/home", "") };
            st.cookies().1 & (CROSS_SITE | LAX_RETRIEVE)
        };
        // (…an entry another site's link made: Lax, no Strict; an opaque one's alike; its own site's, or a user's, Strict)
        assert_eq!(context(Some("http://b.test")), CROSS_SITE | LAX_RETRIEVE);
        assert_eq!(context(Some("null")), CROSS_SITE | LAX_RETRIEVE);
        assert_eq!(context(Some("http://sub.a.test")), LAX_RETRIEVE);
        assert_eq!(context(None), LAX_RETRIEVE);
    }

    #[test]
    fn a_top_level_navigation_is_judged_by_its_initiators_origin() {
        use crate::cookie_jar::CROSS_SITE;
        let cross = |initiator: &str, opaque: bool, target: &str| {
            let st = Nav { ancestors: None, top_level: true, initiator_opaque: opaque, ..nav("GET", target, initiator) };
            st.cookies().1 & CROSS_SITE != 0
        };
        // (…same-site by its origin, whatever documents are above it; an opaque one cross-site to every URL)
        assert!(!cross("http://a.test/page", false, "http://a.test/x"));
        assert!(!cross("http://sub.a.test/page", false, "http://a.test/x"));
        assert!(cross("http://b.test/page", false, "http://a.test/x"));
        assert!(cross("http://a.test/page", true, "http://a.test/x"));
        // (…an initiator with a cross-site ancestor: no top-level navigation cross-site by that)
        let post = Nav { ancestors: None, top_level: true, initiator_cross_site_ancestor: true, ..nav("POST", "http://a.test/x", "http://a.test/page") };
        assert_eq!(post.cookies().1 & CROSS_SITE, 0);
        let get = Nav { ancestors: None, top_level: true, initiator_cross_site_ancestor: true, ..nav("GET", "http://a.test/x", "http://a.test/page") };
        assert_eq!(get.cookies().1 & CROSS_SITE, 0);
        // (…a frame's navigation cross-site by the documents above the frame, however same-site its initiator)
        assert_eq!(nav("GET", "http://b.test/f", "http://b.test/page").cookies().1 & CROSS_SITE, CROSS_SITE);
    }
}

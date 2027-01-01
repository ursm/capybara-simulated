// A document's navigation timing (Navigation Timing Level 2, and Level 1's `performance.timing` and
// `performance.navigation`): what its navigation was — a navigation, a reload, a traversal — how its response came, and
// when each step of its load was reached, on its realm's clock. The realm's performance timeline keeps it
// (perf_timeline.rs), from its creation (document_init.rs `documentCreate`) on; its load's steps (document_lifecycle.rs,
// script_lists.rs) each write a number here, and the bindings make its objects as a page asks for them (performance.js):
// a page that reads none of it pays for those numbers alone.
//
// The driver's network is instantaneous, so the steps before the document was made have places in its clock's first
// millisecond (`REDIRECT_START` …), and what its servers took of their own between them (`Fetched`): its time origin is
// that long before it — and as long again as the `unload` of the document it replaced ran — so that a page reads what a
// browser's reads, a `responseStart` past 0 and before its `performance.now()`, the same every run.

use crate::dom::{dom, realm, realm_id, register, Dom, NodeId};
use crate::resource_timing::{content_encoding, minimize_mime, server_timing, set_fields, timing_allowed, Answer, Field};
use crate::subresource_obtain::{text, text_or_null};
use crate::sw_router::Routed;

// HTML's navigation timing type.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum NavigationType {
    #[default]
    Navigate,
    Reload,
    BackForward,
}
impl NavigationType {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Navigate => "navigate",
            Self::Reload => "reload",
            Self::BackForward => "back_forward",
        }
    }
    fn of(name: &str) -> Self {
        [Self::Reload, Self::BackForward].into_iter().find(|t| t.name() == name).unwrap_or_default()
    }
    // …as Level 1's `performance.navigation.type` numbers them (`TYPE_NAVIGATE`, `TYPE_RELOAD`, `TYPE_BACK_FORWARD`).
    fn legacy(self) -> u32 {
        self as u32
    }
}

// The PerformanceTiming interface's attributes (Navigation Timing §4.1), each a time of a `NavigationTiming` by its
// place: what a mark may not be named in a Window, and what a measure reads by name (User Timing §3.2).
pub(crate) const PERFORMANCE_TIMING_NAMES: [&str; 21] = [
    "navigationStart", "unloadEventStart", "unloadEventEnd", "redirectStart", "redirectEnd", "fetchStart",
    "domainLookupStart", "domainLookupEnd", "connectStart", "connectEnd", "secureConnectionStart", "requestStart",
    "responseStart", "responseEnd", "domLoading", "domInteractive", "domContentLoadedEventStart",
    "domContentLoadedEventEnd", "domComplete", "loadEventStart", "loadEventEnd",
];
const UNLOAD_START: usize = 1;
const UNLOAD_END: usize = 2;
const REDIRECT_START: usize = 3;
const REDIRECT_END: usize = 4;
const FETCH_START: usize = 5;
const CONNECT_END: usize = 9;
const SECURE_CONNECTION_START: usize = 10;
const REQUEST_START: usize = 11;
const RESPONSE_START: usize = 12;
const RESPONSE_END: usize = 13;
const DOM_LOADING: usize = 14;
pub(crate) const DOM_INTERACTIVE: usize = 15;
pub(crate) const CONTENT_LOADED_START: usize = 16;
pub(crate) const CONTENT_LOADED_END: usize = 17;
pub(crate) const DOM_COMPLETE: usize = 18;
pub(crate) const LOAD_START: usize = 19;
pub(crate) const LOAD_END: usize = 20;

// When the steps before a document is made are, in milliseconds of its navigation: a redirect, the fetch, its request, its
// response's first byte and its last, the unload of the document it replaces — which its own duration follows — and how
// long the whole of it is besides.
const REDIRECTED_AT: f64 = 0.1;
const FETCHED_AT: f64 = 0.2;
const REQUESTED_AT: f64 = 0.3;
const RESPONDED_AT: f64 = 0.5;
const RECEIVED_AT: f64 = 0.7;
const UNLOADED_AT: f64 = 0.8;
pub(crate) const NAVIGATION_MS: f64 = 1.0;

// How the response a document is made of came: its status, how many redirects its request was made by — those its entry
// may show (`redirects`), and whether all were of its own origin, which Level 1 and the unload of the document it
// replaces ask — its body's size on the wire and decoded, its Content-Encoding and Server-Timing fields, and how long,
// in milliseconds, its redirects took their servers, its last response's headers after them, and its body after those;
// and whether it came of a cache ("cache"), the HTTP cache's or its session history entry's, none of it over the wire, or was
// revalidated there ("validated": resource_timing.rs) — and, its
// last hop offered to a service worker, how long after that its fetch event was dispatched and it answered or let it go
// (`worker`) and how its rules routed it (`routed`), whose answer the response is, when the navigation began, on its window's clock (agent_clock.rs
// `navigation_clock`), and how long after its last request the first interim response to it came, where one did.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Fetched {
    pub(crate) status: u32,
    pub(crate) redirects: u32,
    pub(crate) crossed_origins: bool,
    pub(crate) encoded: f64,
    pub(crate) decoded: f64,
    pub(crate) content_encoding: Option<String>,
    pub(crate) server_timing: Option<String>,
    pub(crate) took: [f64; 3],
    pub(crate) cached: Option<String>,
    // …its last hop's fetch event dispatched, none of a worker gone in the wait for it, and answered or let go.
    pub(crate) worker: Option<(Option<f64>, f64)>,
    pub(crate) routed: Option<Routed>,
    pub(crate) answered: Option<Answer>,
    pub(crate) began: Option<f64>,
    pub(crate) interim: Option<f64>,
}

impl Fetched {
    // How long its servers and its service worker took of the navigation.
    fn waited(&self) -> f64 {
        self.took.iter().sum::<f64>() + self.worker.map_or(0.0, |(_, left)| left)
    }
    // …of a `data:` or `blob:` URL, a body of `size` bytes.
    pub(crate) fn local(size: usize) -> Self {
        Fetched { status: 200, encoded: size as f64, decoded: size as f64, ..Fetched::default() }
    }
}

// How many of a navigation's redirects its document's timing shows, and whether they crossed origins, its request's URL
// list `urls`, each response's Timing-Allow-Origin `allow` and its referrer policy `no-referrer` or not
// (`unreferred`): all of them where every URL is of the document's origin, or where every redirect's response lets that
// origin time it — HTML "create the navigation timing entry", its response's "has cross-origin redirects" and its
// request's "redirect taint". (…a chain that began at another origin than it ended at shows none even where that one's own
// redirects were the first origin's alone, whose taint is "same-origin" to the text: Chrome 159 and Firefox 162)
pub(crate) fn redirects_shown(urls: &[String], allow: &[Option<String>], unreferred: bool) -> (u32, bool) {
    let origin_of = |url: &str| ada_url::Url::parse(url, None).map(|u| u.origin()).unwrap_or_default();
    let Some((last, passed)) = urls.split_last().filter(|(_, passed)| !passed.is_empty()) else { return (0, false) };
    let here = origin_of(last);
    let crossed = passed.iter().any(|url| origin_of(url) != here);
    let allowed = || !unreferred && allow.get(..passed.len()).is_some_and(|each| each.iter().all(|tao| tao.as_ref().is_some_and(|tao| timing_allowed(tao, &here))));
    (if !crossed || allowed() { passed.len() as u32 } else { 0 }, crossed)
}

// `navigated`, what the host hands `documentInit` of how a navigation came to its document: `[type]` one of no fetch,
// `[type, status, redirects, crossed origins, encoded size, decoded size, Content-Encoding, Server-Timing, the three
// times its servers took, whether the HTTP cache had it, the two of its service worker, whose answer it is (`Answer::of`),
// when it began, its first interim response, how its service worker's rules routed it]` a response's, null for none.
pub(crate) fn navigated_value<'s>(scope: &mut v8::PinScope<'s, '_>, kind: NavigationType, fetched: Option<&Fetched>) -> v8::Local<'s, v8::Value> {
    let mut items = vec![text(scope, kind.name())];
    if let Some(f) = fetched {
        items.extend([f64::from(f.status), f64::from(f.redirects)].map(|n| -> v8::Local<'_, v8::Value> { v8::Number::new(scope, n).into() }));
        items.push(v8::Boolean::new(scope, f.crossed_origins).into());
        items.extend([f.encoded, f.decoded].map(|n| -> v8::Local<'_, v8::Value> { v8::Number::new(scope, n).into() }));
        items.extend([&f.content_encoding, &f.server_timing].map(|t| text_or_null(scope, t.as_deref())));
        items.extend(f.took.map(|ms| -> v8::Local<'_, v8::Value> { v8::Number::new(scope, ms).into() }));
        items.push(text_or_null(scope, f.cached.as_deref()));
        let [dispatched, left] = f.worker.map_or([None; 2], |(dispatched, left)| [dispatched, Some(left)]);
        let mut number = |n: Option<f64>| n.map_or_else(|| v8::null(scope).into(), |n| -> v8::Local<'_, v8::Value> { v8::Number::new(scope, n).into() });
        let [dispatched, left, began, interim] = [dispatched, left, f.began, f.interim].map(&mut number);
        items.extend([dispatched, left, text_or_null(scope, f.answered.map(Answer::name)), began, interim, text_or_null(scope, f.routed.map(Routed::wire).as_deref())]);
    }
    v8::Array::new_with_elements(scope, &items).into()
}
pub(crate) fn navigated_of(scope: &mut v8::PinScope<'_, '_>, facts: v8::Local<'_, v8::Array>) -> (NavigationType, Option<Fetched>) {
    let item = |i: u32| facts.get_index(scope, i).filter(|v| !v.is_null_or_undefined()).map(|v| (v.number_value(scope).unwrap_or(0.0), v.is_true(), v.to_rust_string_lossy(scope)));
    let kind = item(0).map_or_else(Default::default, |(.., name)| NavigationType::of(&name));
    let number = |i: u32| item(i).map_or(0.0, |(n, ..)| n);
    let (status, redirects, encoded, decoded) = (number(1), number(2), number(4), number(5));
    let fetched = (facts.length() > 1).then(|| Fetched {
        status: status as u32,
        redirects: redirects as u32,
        crossed_origins: item(3).is_some_and(|(_, yes, _)| yes),
        encoded,
        decoded,
        content_encoding: item(6).map(|(.., t)| t),
        server_timing: item(7).map(|(.., t)| t),
        took: [8, 9, 10].map(number),
        cached: item(11).map(|(.., t)| t),
        worker: item(13).map(|(left, ..)| (item(12).map(|(at, ..)| at), left)),
        answered: item(14).and_then(|(.., name)| Answer::of(&name)),
        began: item(15).map(|(at, ..)| at),
        interim: item(16).map(|(at, ..)| at),
        routed: item(17).and_then(|(.., wire)| Routed::of(&wire)),
    });
    (kind, fetched)
}

#[derive(Clone)]
pub(crate) struct NavigationTiming {
    // The number the bindings keep its entry by, as any entry's, and the document's.
    pub(crate) serial: u32,
    pub(crate) url: Vec<u16>,
    // Whether its entry was queued on the observers, as its load ended.
    pub(crate) queued: bool,
    kind: NavigationType,
    fetched: Option<Fetched>,
    content_type: Option<String>,
    // When its last hop was offered to a service worker, and when that one's rules were asked about it: 0 for one offered to
    // none, or routed to no fetch event, and for a worker of no rules.
    worker_start: f64,
    router_start: f64,
    // When its response's headers were in, which its `responseStart` is but where an interim response came first; 0 for none.
    headers_start: f64,
    // Each attribute's time (`PERFORMANCE_TIMING_NAMES`), in milliseconds since the realm's time origin: 0 one not
    // reached, or none of its business.
    times: [f64; PERFORMANCE_TIMING_NAMES.len()],
}

impl NavigationTiming {
    // …of a document at `url` made of `fetched` (none: a document of no fetch — an about:blank one, a `srcdoc`, a
    // `javascript:` URL's result — whose fetch's times are all 0, as Chrome's), `base` when its navigation began on its
    // realm's clock and `unload` how long the `unload` of the document of its origin it replaced ran, where it did.
    fn new(serial: u32, url: &str, kind: NavigationType, fetched: Option<Fetched>, content_type: Option<String>, base: f64, unload: Option<f64>) -> Self {
        let mut times = [0.0; PERFORMANCE_TIMING_NAMES.len()];
        let (mut worker_start, mut router_start, mut headers_start) = (0.0, 0.0, 0.0);
        if let Some(fetched) = &fetched {
            let [redirected, responded, received] = fetched.took;
            let fetch = base + redirected;
            if fetched.redirects > 0 {
                (times[REDIRECT_START], times[REDIRECT_END]) = (base + REDIRECTED_AT, fetch + FETCHED_AT);
            }
            // (…a hop offered to a service worker fetched from its fetch event's dispatch — HTML's "worker start" and Service
            // Workers' "fetch event dispatch time" — a response the worker's from its answer, the network's asked for from
            // its letting go)
            let (dispatch, left) = fetched.worker.unwrap_or_default();
            let dispatched = dispatch.unwrap_or(left);
            let (offered, left) = (fetch + FETCHED_AT, left.max(dispatched));
            let started = offered + dispatched;
            if dispatch.is_some() && !fetched.routed.is_some_and(Routed::past_event) {
                worker_start = offered;
            }
            if fetched.routed.is_some() {
                router_start = offered;
            }
            times[FETCH_START..=CONNECT_END].fill(started);
            if url.get(..6).is_some_and(|s| s.eq_ignore_ascii_case("https:")) {
                times[SECURE_CONNECTION_START] = started;
            }
            let (requested, headers) = match fetched.answered {
                Some(_) => (started, offered + left),
                None => (fetch + left + REQUESTED_AT, fetch + left + responded + RESPONDED_AT),
            };
            let interim = fetched.interim.filter(|_| fetched.answered.is_none()).map(|after| (requested - REQUESTED_AT + after + RESPONDED_AT).min(headers));
            headers_start = headers;
            (times[REQUEST_START], times[RESPONSE_START], times[RESPONSE_END]) = (requested, interim.unwrap_or(headers), headers + received + (RECEIVED_AT - RESPONDED_AT));
        }
        if let Some(ran) = unload {
            let base = base + fetched.as_ref().map_or(0.0, Fetched::waited);
            (times[UNLOAD_START], times[UNLOAD_END]) = (base + UNLOADED_AT, base + UNLOADED_AT + ran);
        }
        NavigationTiming { serial, url: url.encode_utf16().collect(), queued: false, kind, fetched, content_type, worker_start, router_start, headers_start, times }
    }
    // The time of attribute `at`: none of its response's end while it is still coming (`receiving`).
    pub(crate) fn time(&self, at: usize) -> f64 {
        self.times.get(at).copied().filter(|_| at != RESPONSE_END || !self.receiving()).unwrap_or(0.0)
    }
    // Whether its response's body is still coming, as its document sees it: one its server took time over, until its
    // parser is through with it — the driver has the whole of it before it parses any. (…Chrome 159: `responseEnd` and
    // the body's sizes 0 until then; Firefox 162 the sizes alone, its `responseEnd` the `responseStart`)
    fn receiving(&self) -> bool {
        self.times[DOM_INTERACTIVE] == 0.0 && self.fetched.as_ref().is_some_and(|f| f.took[2] > 0.0)
    }
    // …as `performance.timing` has it, of a realm whose time origin is `origin`: a whole number of milliseconds since the
    // epoch, 0 where it was not reached — and a redirect's where one crossed origins, whatever it allows.
    fn legacy(&self, at: usize, origin: f64) -> f64 {
        match self.time(at) {
            _ if at == 0 => origin.floor(),
            0.0 => 0.0,
            _ if matches!(at, REDIRECT_START | REDIRECT_END) && self.crossed_origins() => 0.0,
            t => (origin + t).floor(),
        }
    }
    // Its entry's attributes that no step of its load moves, as a resource's are (resource_timing.rs `entry_fields`).
    fn entry_fields(&self) -> Vec<(&'static str, Field)> {
        use Field::{Metrics, Number, Text};
        let none = Fetched::default();
        let fetched = self.fetched.as_ref().unwrap_or(&none);
        let url = String::from_utf16_lossy(&self.url);
        let http = self.fetched.is_some() && url.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("http"));
        let time = |at: usize| Number(self.times[at]);
        let words = |t: &str| Text(t.to_owned());
        vec![
            ("name", Text(url)),
            ("initiatorType", words("navigation")),
            ("deliveryType", words(if fetched.cached.is_some() { "cache" } else { "" })),
            ("nextHopProtocol", words(if http && fetched.answered.is_none() { "http/1.1" } else { "" })),
            ("workerStart", Number(self.worker_start)),
            ("redirectStart", time(REDIRECT_START)),
            ("redirectEnd", time(REDIRECT_END)),
            ("fetchStart", time(FETCH_START)),
            ("domainLookupStart", time(FETCH_START + 1)),
            ("domainLookupEnd", time(FETCH_START + 2)),
            ("connectStart", time(FETCH_START + 3)),
            ("connectEnd", time(CONNECT_END)),
            ("secureConnectionStart", time(SECURE_CONNECTION_START)),
            ("requestStart", time(REQUEST_START)),
            ("finalResponseHeadersStart", Number(if http { self.headers_start } else { 0.0 })),
            ("firstInterimResponseStart", if http && fetched.interim.is_some() && fetched.answered.is_none() { time(RESPONSE_START) } else { Number(0.0) }),
            ("responseStart", time(RESPONSE_START)),
            // (…until it is in, 0: `receiving`, which the bindings ask as they read it)
            ("responseEnd", time(RESPONSE_END)),
            ("workerRouterEvaluationStart", Number(self.router_start)),
            ("workerCacheLookupStart", Number(if fetched.routed.is_some_and(|r| r.matched == "cache") { self.router_start } else { 0.0 })),
            ("workerMatchedSourceType", words(fetched.routed.map_or("", |r| r.matched))),
            ("workerFinalSourceType", words(fetched.routed.map_or("", |r| r.answered))),
            ("transferSize", Number(match fetched.cached.as_deref() {
                _ if self.fetched.is_none() || fetched.answered == Some(Answer::Made) => 0.0,
                Some("validated") => 300.0,
                Some(_) => 0.0,
                None => fetched.encoded + 300.0,
            })),
            ("encodedBodySize", Number(fetched.encoded)),
            ("decodedBodySize", Number(fetched.decoded)),
            ("responseStatus", Number(f64::from(fetched.status))),
            ("renderBlockingStatus", words("non-blocking")),
            ("contentType", Text(self.content_type.as_deref().map(minimize_mime).unwrap_or_default())),
            ("contentEncoding", Text(fetched.content_encoding.as_deref().map(content_encoding).unwrap_or_default())),
            ("serverTiming", Metrics(fetched.server_timing.as_deref().map(server_timing).unwrap_or_default())),
            ("unloadEventStart", time(UNLOAD_START)),
            ("unloadEventEnd", time(UNLOAD_END)),
            ("type", words(self.kind.name())),
            ("redirectCount", Number(f64::from(fetched.redirects))),
        ]
    }
    fn crossed_origins(&self) -> bool {
        self.fetched.as_ref().is_some_and(|f| f.crossed_origins)
    }
}

// The document a navigable leaves as its navigation commits (`left_document`): the teardown it goes in (unload_walks.rs),
// the navigable, its origin, serialized, and when its `unload` began and how long it ran, on its agent's clock.
pub(crate) struct Left {
    walk: u32,
    navigable: Navigable,
    origin: String,
    began: f64,
    ran: Option<f64>,
}
// A navigable, as its documents' realms name it: the page's top-level traversable, a window's by its key, a frame's by its
// number.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Navigable {
    Window(i32),
    Frame(u32),
}

// Realm `cid`'s document about to be unloaded, by teardown `walk`, as its navigable goes on to another: its unload timed
// from here (HTML "unload a document", its unload timing info) — none of an initial about:blank, whose unload Chrome and Firefox
// give the next document no times of.
pub(crate) fn document_leaves(d: &mut Dom, walk: u32, cid: i32) {
    let initial = d.arena.realm_document(cid).and_then(|doc| d.arena.get(doc)).is_none_or(|n| n.state & crate::dom::STATE_INITIAL_ABOUT_BLANK != 0);
    let origin = d.arena.realm_state(cid).map(|s| s.location.origin().to_owned()).filter(|o| !initial && o != "null");
    let began = crate::agent_clock::agent_now(d);
    d.arena.left_document = origin.map(|origin| Left { walk, navigable: d.arena.navigable_of(cid), origin, began, ran: None });
}
// …and unloaded, as its teardown goes on to its next step: the documents of its frames, whose unloads are none of its own.
// Whole milliseconds, so that what the driver itself took of real time moves no time of the next document's.
pub(crate) fn document_left(d: &mut Dom, walk: u32) {
    if d.arena.left_document.as_ref().is_some_and(|left| left.walk == walk && left.ran.is_none()) {
        let now = crate::agent_clock::agent_now(d);
        if let Some(left) = d.arena.left_document.as_mut() {
            left.ran = Some((now - left.began).floor());
        }
    }
}

// The document of realm `cid`, at `url`, made — `navigated` how its navigation came to it (`navigated_of`) — its timing
// begun: its realm's time origin as much before now as its navigation took (`NAVIGATION_MS`, its servers' time), but
// where its Window is an earlier document's, whose origin was taken then.
pub(crate) fn created(scope: &mut v8::PinScope<'_, '_>, cid: i32, url: &str, navigated: Option<v8::Local<'_, v8::Array>>, content_type: Option<String>) {
    let (kind, fetched) = navigated.map_or_else(Default::default, |facts| navigated_of(scope, facts));
    let d = dom(scope);
    let navigable = d.arena.navigable_of(cid);
    let left = d.arena.left_document.take_if(|left| left.navigable == navigable);
    let own = d.arena.realm_state(cid).map(|s| s.location.origin().to_owned());
    let crossed = fetched.as_ref().is_some_and(|f| f.crossed_origins);
    let unload = left.filter(|left| !crossed && own.as_ref() == Some(&left.origin)).and_then(|left| left.ran);
    let took = NAVIGATION_MS + unload.unwrap_or(0.0) + fetched.as_ref().map_or(0.0, Fetched::waited);
    // (…its last hop offered at FETCHED_AT of it, so its first began that much later than it)
    let since = fetched.as_ref().and_then(|f| f.began).map(|began| began - FETCHED_AT);
    let base = crate::agent_clock::navigation_began(d, cid, took, since);
    let timeline = &mut d.arena.enter(cid).perf_timeline;
    let serial = timeline.next_serial();
    timeline.navigations.push(NavigationTiming::new(serial, url, kind, fetched, content_type, base, unload));
}

// Realm `cid`'s document `doc` begins to load: its load's times all still to come — a document a `javascript:` URL's
// result makes in the realm of the one it replaces a new one, of an entry of its own.
pub(crate) fn loading(d: &mut Dom, cid: i32) {
    let now = crate::agent_clock::perf_seen(d, cid);
    let timeline = &mut d.arena.enter(cid).perf_timeline;
    if let Some(loaded) = timeline.navigations.last().filter(|n| n.times[DOM_LOADING] != 0.0).cloned() {
        let serial = timeline.next_serial();
        timeline.navigations.push(NavigationTiming { serial, queued: false, ..loaded });
    }
    if let Some(navigation) = timeline.navigations.last_mut() {
        navigation.times[DOM_LOADING..].fill(0.0);
        navigation.times[DOM_LOADING] = now;
    }
}
// …reached step `at` of its load: the time it first did, which no `document.open()` of it after moves (Chrome and Firefox).
pub(crate) fn reached(scope: &mut v8::PinScope<'_, '_>, cid: i32, doc: NodeId, at: usize) {
    let d = dom(scope);
    if d.arena.realm_document(cid) != Some(doc) {
        return;
    }
    let now = crate::agent_clock::perf_seen(d, cid);
    if let Some(navigation) = d.arena.enter(cid).perf_timeline.navigations.last_mut().filter(|n| n.times[at] == 0.0) {
        navigation.times[at] = now;
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "navigationEntry", entry_op);
    register(scope, ns, "navigationTime", time_op);
    register(scope, ns, "navigationReceiving", receiving_op);
    register(scope, ns, "legacyTiming", legacy_timing_op);
    register(scope, ns, "legacyNavigation", legacy_navigation_op);
}
// __dom.navigationEntry(serial) -> what the bindings make the navigation timing entry kept by `serial` of: its attributes
// (`entry_fields`), its `navigationId`, and `serial` itself, which its later members' times are read by (`navigationTime`).
fn entry_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let serial = args.get(0).uint32_value(scope).unwrap_or(0);
    let cid = realm_id(scope);
    let timeline = &mut realm(scope, cid).perf_timeline;
    let id = timeline.navigation_id();
    let Some(navigation) = timeline.navigations.iter().find(|n| n.serial == serial) else { return rv.set_null() };
    let mut fields = navigation.entry_fields();
    fields.extend([("navigationId", Field::Number(id as f64)), ("serial", Field::Number(f64::from(serial)))]);
    let out = v8::Object::new(scope);
    set_fields(scope, out, fields);
    rv.set(out.into());
}
// The place of the attribute argument `i` names (`PERFORMANCE_TIMING_NAMES`).
fn attribute_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, i: i32) -> usize {
    let name = args.get(i).to_rust_string_lossy(scope);
    PERFORMANCE_TIMING_NAMES.iter().position(|n| *n == name).unwrap_or(PERFORMANCE_TIMING_NAMES.len())
}
// __dom.navigationTime(serial, name) -> the time of attribute `name` of the navigation timing
// kept by `serial`: 0 until its load reaches it.
fn time_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let serial = args.get(0).uint32_value(scope).unwrap_or(0);
    let at = attribute_arg(scope, &args, 1);
    let cid = realm_id(scope);
    rv.set_double(realm(scope, cid).perf_timeline.navigations.iter().find(|n| n.serial == serial).map_or(0.0, |n| n.time(at)));
}
// __dom.navigationReceiving(serial) -> whether the response of the navigation timing kept by `serial` is still coming.
fn receiving_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let serial = args.get(0).uint32_value(scope).unwrap_or(0);
    let cid = realm_id(scope);
    rv.set_bool(realm(scope, cid).perf_timeline.navigations.iter().any(|n| n.serial == serial && n.receiving()));
}
// __dom.legacyTiming(name) -> `performance.timing`'s attribute `name` (`NavigationTiming::legacy`), of the realm's document.
fn legacy_timing_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let at = attribute_arg(scope, &args, 0);
    let cid = realm_id(scope);
    let origin = crate::agent_clock::origin_of(dom(scope), cid);
    let navigation = realm(scope, cid).perf_timeline.navigations.last();
    rv.set_double(navigation.map_or(if at == 0 { origin.floor() } else { 0.0 }, |n| n.legacy(at, origin)));
}
// __dom.legacyNavigation() -> `[type, redirectCount]` of `performance.navigation`, its count none of a redirect that
// crossed origins.
fn legacy_navigation_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let navigation = realm(scope, cid).perf_timeline.navigations.last();
    let kind = navigation.map_or(0, |n| n.kind.legacy());
    let redirects = navigation.and_then(|n| n.fetched.as_ref()).filter(|f| !f.crossed_origins).map_or(0, |f| f.redirects);
    let items = [kind, redirects].map(|n| v8::Integer::new_from_unsigned(scope, n).into());
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_redirect_is_shown_to_its_own_origin_or_where_every_hop_allows_it() {
        let urls = |list: &[&str]| list.iter().map(|&u| u.to_owned()).collect::<Vec<_>>();
        let (any, none) = (Some("*".to_owned()), None);
        assert_eq!(redirects_shown(&urls(&["https://a.test/"]), &[], false), (0, false));
        assert_eq!(redirects_shown(&urls(&["https://a.test/1", "https://a.test/2", "https://a.test/3"]), &[none.clone(), none.clone()], true), (2, false));
        // (…another origin's: by its Timing-Allow-Origin, each one's)
        let crossing = urls(&["https://b.test/1", "https://a.test/2", "https://a.test/3"]);
        assert_eq!(redirects_shown(&crossing, &[any.clone(), any.clone()], false), (2, true));
        assert_eq!(redirects_shown(&crossing, &[Some("https://a.test".to_owned()), none.clone()], false), (0, true));
        assert_eq!(redirects_shown(&crossing, &[any.clone(), any], true), (0, true));
        assert_eq!(redirects_shown(&urls(&["https://a.test/1", "https://a.test/2", "https://b.test/3"]), &[none.clone(), none], false), (0, true));
    }

    #[test]
    fn a_documents_times_are_in_the_order_its_navigation_reached_them() {
        let fetched = Fetched { status: 200, redirects: 1, encoded: 10.0, decoded: 20.0, ..Fetched::default() };
        let timing = NavigationTiming::new(1, "https://a.test/", NavigationType::Navigate, Some(fetched.clone()), None, 5.0, Some(3.0));
        let steps = [REDIRECT_START, REDIRECT_END, FETCH_START, CONNECT_END, REQUEST_START, RESPONSE_START, RESPONSE_END, UNLOAD_START, UNLOAD_END];
        assert!(timing.time(REDIRECT_START) > 5.0 && steps.windows(2).all(|w| timing.time(w[0]) <= timing.time(w[1])));
        assert_eq!((timing.time(DOM_LOADING), timing.time(LOAD_END)), (0.0, 0.0));
        let mut slow = NavigationTiming::new(1, "https://a.test/", NavigationType::Navigate, Some(Fetched { took: [10.0, 20.0, 40.0], ..fetched.clone() }), None, 0.0, Some(3.0));
        // (…its response's end 0 until its parser is at its end: a server still sending it)
        assert!(slow.receiving() && slow.time(RESPONSE_END) == 0.0);
        slow.times[DOM_INTERACTIVE] = 80.0;
        let at = [REDIRECT_START, REDIRECT_END, FETCH_START, REQUEST_START, RESPONSE_START, RESPONSE_END, UNLOAD_START].map(|at| slow.time(at).floor());
        assert_eq!(at, [0.0, 10.0, 10.0, 10.0, 30.0, 70.0, 70.0]);
        assert_eq!(timing.legacy(REDIRECT_START, 1000.5), 1005.0);
        assert_eq!((timing.legacy(0, 1000.5), timing.legacy(LOAD_END, 1000.5)), (1000.0, 0.0));
        // (…one that crossed origins none of Level 1's; a document of no fetch none of its fetch's)
        let crossed = NavigationTiming::new(1, "http://a.test/", NavigationType::Navigate, Some(Fetched { crossed_origins: true, ..fetched }), None, 0.0, None);
        assert_eq!((crossed.legacy(REDIRECT_END, 1000.0), crossed.time(SECURE_CONNECTION_START)), (0.0, 0.0));
        assert!(crossed.time(REDIRECT_END) > 0.0);
        let blank = NavigationTiming::new(1, "about:blank", NavigationType::Navigate, None, None, 0.0, None);
        assert!((0..PERFORMANCE_TIMING_NAMES.len()).all(|at| blank.time(at) == 0.0));
    }
}

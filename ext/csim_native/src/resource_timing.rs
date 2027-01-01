// What a resource timing entry reads off its response (Resource Timing, Server Timing): the metrics its `Server-Timing`
// header lists, its `contentType` (the response's MIME type minimized), its `contentEncoding`, and whether its
// `Timing-Allow-Origin` lets the document see its timing. The bindings (performance.js) make the entries.

use crate::sw_router::Routed;

// A `Server-Timing` metric: its name, its `dur` (0 for none) and its `desc` ('' for none).
#[derive(Debug, PartialEq)]
pub(crate) struct Metric {
    pub(crate) name: String,
    pub(crate) duration: f64,
    pub(crate) description: String,
}

// Server Timing §3 "parse a server-timing header": its comma-separated metrics, each `name *( OWS ";" OWS param )`, a
// param `key [ OWS "=" OWS value ]` — a value a token or an HTTP quoted-string (a `\` taking the character after it, a
// comma inside it no metric's end; one never closed `""`) — the first `dur` and the first `desc` of a metric taken, any
// other param ignored, and what the grammar cannot take after a name or a param skipped to the next `;` or `,` ("user
// agents MUST ignore extraneous characters"). A metric with no name is none.
pub(crate) fn server_timing(value: &str) -> Vec<Metric> {
    type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;
    fn ows(chars: &mut Chars) {
        while chars.next_if(|c| matches!(c, ' ' | '\t')).is_some() {}
    }
    fn token(chars: &mut Chars) -> String {
        let mut t = String::new();
        while let Some(c) = chars.next_if(|c| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(*c)) {
            t.push(c);
        }
        t
    }
    // (…up to the next `;` or `,`, a quoted string skipped whole)
    fn extraneous(chars: &mut Chars) {
        let mut quoted = false;
        while let Some(c) = chars.next_if(|&c| quoted || (c != ';' && c != ',')) {
            match c {
                '"' => quoted = !quoted,
                '\\' if quoted => {
                    chars.next();
                }
                _ => {}
            }
        }
    }
    fn quoted_string(chars: &mut Chars) -> String {
        let mut s = String::new();
        loop {
            match chars.next() {
                None => return String::new(),
                Some('"') => return s,
                Some('\\') => match chars.next() {
                    Some(c) => s.push(c),
                    None => return String::new(),
                },
                Some(c) => s.push(c),
            }
        }
    }
    let mut metrics = Vec::new();
    let mut chars = value.chars().peekable();
    loop {
        ows(&mut chars);
        if chars.peek().is_none() {
            return metrics;
        }
        let name = token(&mut chars);
        extraneous(&mut chars);
        let (mut duration, mut description) = (None, None);
        while chars.next_if_eq(&';').is_some() {
            ows(&mut chars);
            let key = token(&mut chars).to_ascii_lowercase();
            ows(&mut chars);
            let mut param = String::new();
            if chars.next_if_eq(&'=').is_some() {
                ows(&mut chars);
                param = if chars.next_if_eq(&'"').is_some() { quoted_string(&mut chars) } else { token(&mut chars) };
            }
            extraneous(&mut chars);
            match key.as_str() {
                // (…a number past leading whitespace, as Chrome reads one; anything else, or none finite, 0)
                "dur" if duration.is_none() => {
                    let number = param.trim_start_matches([' ', '\t', '\n', '\r', '\x0c']).parse::<f64>().ok();
                    duration = Some(number.filter(|d| d.is_finite()).unwrap_or(0.0));
                }
                "desc" if description.is_none() => description = Some(param),
                _ => {}
            }
        }
        chars.next_if_eq(&',');
        if !name.is_empty() {
            metrics.push(Metric { name, duration: duration.unwrap_or(0.0), description: description.unwrap_or_default() });
        }
    }
}

// Resource Timing "minimize a supported MIME type" of the response's MIME type (Fetch "extract a MIME type" from its
// `Content-Type`, the last of a combined list that parses): a JavaScript type `text/javascript`, a JSON one
// `application/json`, SVG `image/svg+xml`, any other XML type `application/xml`, any other its essence — '' where none
// parses. (OPEN: mimesniff's "supported by the user agent" gate, '' for a type it does not support, is not modelled.)
pub(crate) fn minimize_mime(content_type: &str) -> String {
    let Some(mime) = crate::mime::extract(content_type) else { return String::new() };
    let essence = mime.essence.as_str();
    if crate::script::is_javascript_mime(essence) {
        "text/javascript".to_owned()
    } else if crate::mime::is_json(essence) {
        "application/json".to_owned()
    } else if essence == "image/svg+xml" {
        essence.to_owned()
    } else if crate::mime::is_xml(essence) {
        "application/xml".to_owned()
    } else {
        essence.to_owned()
    }
}

// Resource Timing's `contentEncoding`: one coding the user agent knows, as written (case-folded); a list "multiple"; a
// coding it does not know — `identity` is none on the wire — "@unknown"; no header, or an empty one, ''.
pub(crate) fn content_encoding(header: &str) -> String {
    let raw = header.trim_matches([' ', '\t', '\n', '\r']);
    if raw.is_empty() {
        return String::new();
    }
    if raw.contains(',') {
        return "multiple".to_owned();
    }
    let coding = raw.to_ascii_lowercase();
    if matches!(coding.as_str(), "br" | "dcb" | "dcz" | "deflate" | "gzip" | "zstd") { coding } else { "@unknown".to_owned() }
}

// Fetch's "TAO check" for a cross-origin response: its `Timing-Allow-Origin` values, comma-separated, one `*` or the
// requesting document's origin serialized.
pub(crate) fn timing_allowed(tao: &str, origin: &str) -> bool {
    crate::headers::decode_split(tao).iter().any(|v| v == "*" || (!v.is_empty() && v == origin))
}

// What a resource's entry is told of the hops its response came through (`FetchPlan#timing`,
// `NavigationFetch::timing`): whether the document may time them — every response's "TAO check" passed, that of one at
// another origin, or of any after it, by its `Timing-Allow-Origin` — whether one was at another origin than the
// document's, and how long, in milliseconds, the redirects took their servers and the last response's headers did after
// them — and the first of the interim responses (103 Early Hints) ahead of it, where there was one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Chain {
    pub(crate) allowed: bool,
    pub(crate) crossed: bool,
    pub(crate) redirected: f64,
    pub(crate) responded: f64,
    pub(crate) interim: Option<f64>,
}
impl Chain {
    // …of a response no plan of the host's hops made (a service worker's answer, a held connection's), as its URL — the
    // one it ended at where that is another, `final_url` — whether it is another origin's all the same (`foreign`) and its `Timing-Allow-Origin` say.
    fn of_response(name: &str, final_url: &str, foreign: bool, document_origin: &str, tao: Option<&str>) -> Self {
        let here = (!document_origin.is_empty()).then_some(document_origin);
        let crossed = foreign || [name, final_url].iter().any(|url| ada_url::Url::parse(url, None).is_ok_and(|u| Some(u.origin().as_str()) != here));
        Chain { allowed: !crossed || tao.is_some_and(|t| timing_allowed(t, here.unwrap_or_default())), crossed, ..Chain::default() }
    }
    // …of a frame's document, whose request — of origin `origin` — went through `urls`, each response's
    // `Timing-Allow-Origin` in `allow`.
    pub(crate) fn of_navigation(origin: &str, urls: &[String], allow: &[Option<String>]) -> Self {
        let (mut crossed, mut allowed, mut taint) = (false, true, crate::referrer::RedirectTaint::default());
        let mut last: Option<&str> = None;
        for (i, url) in urls.iter().enumerate() {
            if let Some(last) = last {
                taint = taint.step(origin, last, url);
            }
            last = Some(url);
            crossed |= crate::referrer::http_origin(url).as_deref() != Some(origin);
            let sent = if taint.origin_tainted() { "null" } else { origin };
            allowed &= !crossed || allow.get(i).and_then(Option::as_deref).is_some_and(|tao| timing_allowed(tao, sent));
        }
        Chain { allowed, crossed, ..Chain::default() }
    }
}

// A request's time with the service worker it was offered to (Service Workers "Handle Fetch"): when the hop it ended on
// was offered to it — 0 for its first, offered as it was made — and when the worker answered or let it go, on its client's
// clock; whether it was `gone` by then, a navigation's wait for one still activating over with no fetch event of it; and how
// the worker's rules routed it, where it has any.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct WorkerLeg {
    from: f64,
    left: f64,
    gone: bool,
    routed: Option<Routed>,
}
impl WorkerLeg {
    // …as the bindings have it, `[from, left, gone, routed]` (sw-client.js `swFetchChain`, whose workers are never gone),
    // and as they are told it: undefined for none.
    pub(crate) fn of(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<Self> {
        let pair = v8::Local::<v8::Array>::try_from(value).ok()?;
        let [from, left] = [0, 1].map(|i| pair.get_index(scope, i).and_then(|t| t.number_value(scope)).unwrap_or(0.0));
        let gone = pair.get_index(scope, 2).is_some_and(|gone| gone.is_true());
        let routed = pair.get_index(scope, 3).filter(|routed| routed.is_string()).and_then(|routed| Routed::of(&routed.to_rust_string_lossy(scope)));
        Some(WorkerLeg { from, left, gone, routed })
    }
    // …told since its request was made, at `start`.
    pub(crate) fn after(self, start: f64) -> Self {
        WorkerLeg { from: start + self.from, left: start + self.left, ..self }
    }
    pub(crate) fn value<'s>(scope: &mut v8::PinScope<'s, '_>, leg: Option<Self>) -> v8::Local<'s, v8::Value> {
        let Some(WorkerLeg { from, left, gone, routed }) = leg else { return v8::undefined(scope).into() };
        let [from, left] = [from, left].map(|t| v8::Number::new(scope, t).into());
        let gone = v8::Boolean::new(scope, gone).into();
        let routed = routed.and_then(|routed| v8::String::new(scope, &routed.wire())).map_or_else(|| v8::undefined(scope).into(), Into::into);
        v8::Array::new_with_elements(scope, &[from, left, gone, routed]).into()
    }
}

// What a fetch tells its entry (Resource Timing §4.6 "mark resource timing" — the response's facts as the host has them):
// its URL, what its hops let the document see of it (`Chain`), whether it is opaque, a frame's document or a no-cors
// element load, when it started and ended, whether it came from the cache ("cache") or
// was revalidated ("validated"), its body's encoded and decoded sizes, whether it was redirected, its status, its
// `Content-Type`, `Content-Encoding` and `Server-Timing` headers, whether it blocked rendering; and whether it failed
// (a network error: nothing but its times); its time with a service worker, and whether that one answered it.
pub(crate) struct Facts {
    pub(crate) name: String,
    pub(crate) chain: Chain,
    pub(crate) opaque: bool,
    pub(crate) document: bool,
    pub(crate) no_cors: bool,
    pub(crate) start: f64,
    pub(crate) end: f64,
    pub(crate) cached: Option<String>,
    pub(crate) encoded: f64,
    pub(crate) decoded: f64,
    pub(crate) redirected: bool,
    pub(crate) status: f64,
    pub(crate) content_type: Option<String>,
    pub(crate) content_encoding: Option<String>,
    pub(crate) server_timing: Option<String>,
    pub(crate) render_blocking: bool,
    pub(crate) failed: bool,
    pub(crate) worker: Option<WorkerLeg>,
    pub(crate) answered: Option<Answer>,
}
// Whose response a service worker answered with: one of its own making, or — a navigation's — the network's, handed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Made,
    Relayed,
}
impl Answer {
    // …as the host names them (Browser's `NavigationTimes`).
    pub(crate) fn of(name: &str) -> Option<Self> {
        match name {
            "made" => Some(Self::Made),
            "relayed" => Some(Self::Relayed),
            _ => None,
        }
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Made => "made",
            Self::Relayed => "relayed",
        }
    }
}
// …and what the entry's attributes are made of them: a timing not allowed reads 0 (or ""), as its `transferSize` and
// its `Server-Timing`; a status, a type, a coding and a body's sizes not exposed — an opaque response's, one of another
// origin's to a frame's document or a no-cors element load — too (Fetch: the response body info a CORS check gives, the
// timing the "TAO check"; Firefox 162 so, Chrome 159 the sizes by the TAO check still). Its times are the fetch's start
// and the time its servers took after it (the network the driver models is instantaneous): a redirect's, then the last
// response's headers'; a TLS handshake only for an https: URL, a redirect's only where one was; its `transferSize` the
// body's encoded size and 300 octets of headers — nothing from the cache, the headers alone for a revalidation. A service
// worker's answer came over no connection (its protocol '', its `transferSize` 0, where the text has the 300 octets:
// Chrome and Firefox, whatever the worker made it of — but for a navigation answered with a response of the network's,
// where they part, Firefox's 0) and is a response from the time it answered; a request it let go is
// the network's from then. `workerStart` is when its last hop was offered to it, told a page of any resource of its own
// but a frame's document that may not be timed: it is the page's own worker's (Chrome, and WPT
// service-workers/resource-timing.sub; the text's "opaque timing info" has none; no `workerStart` in Firefox 162), and
// none of a network error's, nor of one the worker's rules had go to no fetch event (`Routed`) — which are asked as it is
// offered, and the cache one names looked up at once.
const REDIRECT_MS: f64 = 0.1;
// …and a response's headers, or an interim response, as long after the request as its server slept, where it did, and a
// tick.
const RESPONDED_MS: f64 = 0.1;
pub(crate) enum Field {
    Number(f64),
    Text(String),
    Metrics(Vec<Metric>),
}
pub(crate) fn entry_fields(f: &Facts) -> Vec<(&'static str, Field)> {
    use Field::{Metrics, Number, Text};
    let allowed = !f.failed && f.chain.allowed;
    let exposed = !f.failed && !f.opaque && !(f.chain.crossed && (f.document || f.no_cors));
    // (…a redirect's a tick of the clock at least, as its answer took time to come)
    // (…those a worker answered with followed, its last hop's start)
    let leg = f.worker.map_or(WorkerLeg { from: f.start, left: f.start, gone: true, routed: None }, |w| WorkerLeg { from: w.from.max(f.start), left: w.left.max(f.start), ..w });
    let redirected = allowed && f.redirected;
    let hopped = leg.from > f.start && f.chain.redirected == 0.0;
    let fetched = match redirected {
        true if hopped => leg.from.min(f.end),
        true => (leg.left + f.chain.redirected.max(REDIRECT_MS)).min(f.end),
        false => f.start,
    };
    let requested = if f.answered.is_some() { fetched } else { leg.left.max(fetched).min(f.end) };
    let after = |slept: f64| requested + if slept > 0.0 { slept + RESPONDED_MS } else { 0.0 };
    let responded = if f.answered.is_some() { leg.left.max(fetched).min(f.end) } else { after(f.chain.responded).min(f.end) };
    let interim = f.chain.interim.filter(|_| allowed && f.answered.is_none()).map(|slept| after(slept).min(responded));
    let offered = !leg.gone && !f.failed && (allowed || !f.document) && !leg.routed.is_some_and(Routed::past_event);
    let routed = leg.routed.filter(|_| allowed);
    let only = |yes: bool, time: f64| Number(if yes { time } else { 0.0 });
    let at = |yes: bool| only(yes, fetched);
    let cached = f.cached.as_deref();
    let (encoded, decoded) = if exposed { (f.encoded, f.decoded) } else { (0.0, 0.0) };
    let transfer = match (allowed, cached) {
        (false, _) | (true, Some("cache")) => 0.0,
        _ if f.answered == Some(Answer::Made) => 0.0,
        (true, Some("validated")) => 300.0,
        (true, _) => encoded + 300.0,
    };
    let shown = |yes: bool, s: String| Text(if yes { s } else { String::new() });
    vec![
        ("deliveryType", shown(allowed && cached.is_some(), "cache".to_owned())),
        ("nextHopProtocol", shown(allowed && f.answered.is_none(), "http/1.1".to_owned())),
        ("workerStart", only(offered, leg.from.min(fetched))),
        ("redirectStart", only(redirected, f.start)),
        ("redirectEnd", at(redirected)),
        ("fetchStart", Number(fetched)),
        ("domainLookupStart", at(allowed)),
        ("domainLookupEnd", at(allowed)),
        ("connectStart", at(allowed)),
        ("connectEnd", at(allowed)),
        ("secureConnectionStart", at(allowed && f.name.get(..6).is_some_and(|s| s.eq_ignore_ascii_case("https:")))),
        ("requestStart", only(allowed, requested)),
        ("finalResponseHeadersStart", only(allowed, responded)),
        ("firstInterimResponseStart", Number(interim.unwrap_or(0.0))),
        ("responseStart", only(allowed, interim.unwrap_or(responded))),
        ("responseEnd", Number(f.end)),
        ("workerRouterEvaluationStart", only(routed.is_some(), leg.from.min(fetched))),
        ("workerCacheLookupStart", only(routed.is_some_and(|r| r.matched == "cache"), leg.from.min(fetched))),
        ("workerMatchedSourceType", Text(routed.map_or("", |r| r.matched).to_owned())),
        ("workerFinalSourceType", Text(routed.map_or("", |r| r.answered).to_owned())),
        ("transferSize", Number(transfer)),
        ("encodedBodySize", Number(encoded)),
        ("decodedBodySize", Number(decoded)),
        ("responseStatus", Number(if exposed { f.status } else { 0.0 })),
        ("renderBlockingStatus", Text(if f.render_blocking { "blocking" } else { "non-blocking" }.to_owned())),
        ("contentType", shown(exposed, f.content_type.as_deref().map(minimize_mime).unwrap_or_default())),
        ("contentEncoding", shown(exposed, f.content_encoding.as_deref().map(content_encoding).unwrap_or_default())),
        ("serverTiming", Metrics(if allowed { f.server_timing.as_deref().map(server_timing).unwrap_or_default() } else { Vec::new() })),
    ]
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "resourceTimingEntry", entry_op);
}
// A string of `s` — a key internalized, as a property key is (every entry makes its fields).
fn key<'s>(scope: &mut v8::PinScope<'s, '_>, s: &str) -> Option<v8::Local<'s, v8::String>> {
    v8::String::new_from_one_byte(scope, s.as_bytes(), v8::NewStringType::Internalized)
}
fn text<'s>(scope: &mut v8::PinScope<'s, '_>, s: &str) -> v8::Local<'s, v8::Value> {
    v8::String::new(scope, s).map_or_else(|| v8::undefined(scope).into(), Into::into)
}
// The member `name` of `obj` (none: no object) as it is, undefined where it has none.
fn raw<'s>(scope: &mut v8::PinScope<'s, '_>, obj: Option<v8::Local<'_, v8::Object>>, name: &str) -> v8::Local<'s, v8::Value> {
    obj.and_then(|o| key(scope, name).and_then(|k| o.get(scope, k.into()))).unwrap_or_else(|| v8::undefined(scope).into())
}
// …None where it is null or undefined.
fn member<'s>(scope: &mut v8::PinScope<'s, '_>, obj: Option<v8::Local<'_, v8::Object>>, name: &str) -> Option<v8::Local<'s, v8::Value>> {
    Some(raw(scope, obj, name)).filter(|v| !v.is_null_or_undefined())
}
// …as a string (None for none, or one falsy where `truthy`); as `x | 0`, 0 for none.
fn string_of(scope: &mut v8::PinScope<'_, '_>, obj: Option<v8::Local<'_, v8::Object>>, name: &str, truthy: bool) -> Option<String> {
    let v = member(scope, obj, name)?;
    (!truthy || v.boolean_value(scope)).then(|| v.to_rust_string_lossy(scope))
}
fn int_of(scope: &mut v8::PinScope<'_, '_>, obj: Option<v8::Local<'_, v8::Object>>, name: &str) -> Option<f64> {
    let v = member(scope, obj, name)?;
    Some(v.int32_value(scope).unwrap_or(0) as f64)
}
fn flag_of(scope: &mut v8::PinScope<'_, '_>, obj: Option<v8::Local<'_, v8::Object>>, name: &str) -> bool {
    let v = raw(scope, obj, name);
    v.boolean_value(scope)
}
// The kinds of a fetch only a Resource Timing entry is filed for, which no consumer of the judge's or the plan's makes: a
// frame's document; a dedicated worker's main script (`WORKER_MODULE` a module worker's); a `fetch()` (`FETCH_BEACON`
// `sendBeacon`'s); an XMLHttpRequest; an EventSource's connection; a navigation's preload, its service worker's to file. (constants.js imports them.)
pub(crate) const J_FRAME: u32 = 16;
pub(crate) const J_WORKER_SCRIPT: u32 = 17;
pub(crate) const J_FETCH: u32 = 18;
pub(crate) const J_XHR: u32 = 19;
pub(crate) const J_EVENT_SOURCE: u32 = 20;
pub(crate) const J_PRELOAD: u32 = 21;
const WORKER_MODULE: u32 = 1;
const FETCH_BEACON: u32 = 1;
// The initiator type of an entry of `kind` (the detail in its high bits), of its element `nid` (Resource Timing
// "initiator type", resource-timing/initiator-type/*) — None where the caller names it: a timed resource's, a CSS
// image's, which the engine handed it (subresources.rs `timed_resources`, rendered.rs `take_owed_css_images`).
fn initiator_of(realm: &crate::dom::RealmArena, kind: u32, nid: Option<crate::dom::NodeId>) -> Option<&'static str> {
    use crate::subresource_judge::{J_AUDIO, J_CLASSIC_SCRIPT, J_FONT, J_IMAGE, J_LINK, J_SHEET, J_VIDEO};
    let node = nid.and_then(|id| realm.get(id));
    let detail = kind >> 8;
    Some(match kind & 0xff {
        J_IMAGE if node.is_some_and(|n| n.is_html_named("input")) => "input",
        J_IMAGE if node.is_some_and(|n| &*n.local_name == "image") => "image",
        // (…a poster frame's: Chrome's, resource-timing/initiator-type/video.html, where Firefox says `img`)
        J_IMAGE if node.is_some_and(|n| n.is_html_named("video")) => "video",
        // (…a `<feImage>`'s: Chrome's; Firefox says `img` of a parsed one, `feImage` of a script's)
        J_IMAGE if node.is_some_and(|n| &*n.local_name == "feImage") => "other",
        J_IMAGE => "img",
        J_CLASSIC_SCRIPT | crate::subresource_plan::J_MODULE_SCRIPT => "script",
        // (…a media element's data, the element's own fetch)
        J_VIDEO => "video",
        J_AUDIO => "audio",
        // (…a module preload's a script fetched, not run: 'other' — Resource Timing L2)
        J_LINK if detail & crate::link_resource::OBTAINS_MODULEPRELOAD != 0 => "other",
        J_LINK => "link",
        // (…an `@import`'s and a face's: the sheet's)
        J_SHEET | J_FONT => "css",
        // (…its container's: an `<iframe>`'s, a `<frame>`'s, an `<object>`'s, an `<embed>`'s)
        J_FRAME => nid.map_or("iframe", |container| crate::frame_navigation::destination(realm, container)),
        J_WORKER_SCRIPT if detail & WORKER_MODULE != 0 => "script",
        J_WORKER_SCRIPT | J_EVENT_SOURCE => "other",
        J_PRELOAD => "navigation",
        J_FETCH if detail & FETCH_BEACON != 0 => "beacon",
        J_FETCH => "fetch",
        J_XHR => "xmlhttprequest",
        _ => return None,
    })
}
// Whether an entry of `kind` is of a request the engine plans (subresource_plan.rs), whose no-cors-ness its plan says —
// no fetch only an entry is filed for, whose own is a CORS request's or a navigation's.
fn planned_kind(kind: u32) -> bool {
    use crate::subresource_judge::{J_AUDIO, J_CLASSIC_SCRIPT, J_FONT, J_IMAGE, J_LINK, J_SHEET, J_VIDEO};
    matches!(kind & 0xff, J_IMAGE | J_VIDEO | J_AUDIO | J_CLASSIC_SCRIPT | crate::subresource_plan::J_MODULE_SCRIPT | J_LINK | J_SHEET | J_FONT | crate::subresource_plan::J_CSS_IMAGE | crate::subresource_plan::J_TIMED)
}
// Whether the page files the entry of `name` of `kind` now: an image's (but a failed load's, `failed`, each time; a CORS
// one's apart from a no-cors one's), an `@import`'s and a module script's once for the page, as its memory cache (its
// module map) serves them after
// (`RealmArena::timed_resources`, Chrome: cached-image-gets-single-entry) — a `<link>`'s sheet and a module preload's
// the fetch an `@import` or a graph of the same URL is served by, where it loaded (`ok`, an ok status) in the same mode
// (a no-cors sheet for a no-cors `@import`), which another fetches again, as a graph's failed module is — and a
// `<link>`'s once per load of its URL: its load task can run twice for one element, on connection and on the attribute
// change that completed it (`RealmArena::link_timings`, the URL it filed last); every other each time.
fn filed_once(realm: &mut crate::dom::RealmArena, kind: u32, nid: Option<crate::dom::NodeId>, name: &str, failed: bool, ok: bool, no_cors: bool) -> bool {
    use crate::link_resource::{OBTAINS_MODULEPRELOAD, OBTAINS_STYLESHEET};
    use crate::subresource_judge::{J_IMAGE, J_LINK, J_SHEET};
    let served = |realm: &mut crate::dom::RealmArena, set: &'static str| !realm.timed_resources.contains(&(set, name.to_owned()));
    match kind & 0xff {
        J_IMAGE => failed || realm.timed_resources.insert((if no_cors { "img" } else { "cors img" }, name.to_owned())),
        // (…an `@import` the style engine asks for on every rebuild that feeds it, its fetch one for the page whatever came)
        J_SHEET if nid.is_none() => realm.timed_resources.insert(("css", name.to_owned())),
        crate::subresource_plan::J_MODULE_SCRIPT => served(realm, "script") && (!ok || realm.timed_resources.insert(("script", name.to_owned()))),
        J_LINK => {
            let Some(id) = nid else { return true };
            if realm.link_timings.get(&id).is_some_and(|last| **last == *name) {
                return false;
            }
            realm.link_timings.insert(id, name.into());
            // (…what it loaded the memory cache's for the page's `@import`s and module graphs after)
            let detail = kind >> 8;
            if ok && no_cors && detail & OBTAINS_STYLESHEET != 0 {
                realm.timed_resources.insert(("css", name.to_owned()));
            }
            if ok && detail & OBTAINS_MODULEPRELOAD != 0 {
                realm.timed_resources.insert(("script", name.to_owned()));
            }
            true
        }
        _ => true,
    }
}
// __dom.resourceTimingEntry(desc) -> the fields of the entry a fetch files (`entry_fields`), its `name`, `startTime`
// and `initiatorType` among them, `serverTiming` a flat [name, duration, description, …] list — or null for a resource
// of no network scheme, or that the page files no more. `desc` what the fetch tells of it: `{ name, kind, nid, plan,
// initiatorType, owner, startTime, endTime, resp, answer, body, noCors, cached, encoded, decoded, status,
// headers, type, redirected, broken }`, `resp` a response hash (status / headers / bytes / encoded / cached / redirected / type /
// url / tao / timing / contentEncoding / serverTiming) the rest defaults from — none for a network error, an entry of
// its times alone, but where `status` is given — `answer` a controlling service worker's (`{bytes | body | size, status, type,
// contentType, headers, tao}`, `{blocked[, status]}` for none that is a response, sw-client.js), `body` a text body of the
// asset cache's that sizes one with no hash, `worker` its time with a service worker (`WorkerLeg`) — its
// end now, where no `endTime` says. The document's origin is the calling realm's.
fn entry_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Ok(desc) = v8::Local::<v8::Object>::try_from(args.get(0)) else { return };
    let desc = Some(desc);
    let resp = member(scope, desc, "resp").and_then(|v| v8::Local::<v8::Object>::try_from(v).ok());
    // (…its name the description's, else its response's URL)
    let name = string_of(scope, desc, "name", true).or_else(|| string_of(scope, resp, "url", true)).unwrap_or_default();
    // (…none for a resource whose URL is of no HTTP(S) scheme — Fetch's "finalize and report timing" returns for its
    // original URL's: data:, blob:, about: …)
    if !name.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("http:")) && !name.get(..6).is_some_and(|s| s.eq_ignore_ascii_case("https:")) {
        return;
    }
    // (…a controlling service worker's answer to it, `answer`, made its entry's facts: its status — none of an answer
    // that is no response — its body's size, its content type, whether it is opaque)
    let answer = member(scope, desc, "answer").and_then(|v| v8::Local::<v8::Object>::try_from(v).ok());
    let blocked = flag_of(scope, answer, "blocked");
    let status_given = match answer {
        Some(_) if blocked => member(scope, answer, "status").map(|v| v.number_value(scope).unwrap_or(0.0)),
        Some(_) => Some(member(scope, answer, "status").and_then(|v| v.number_value(scope)).unwrap_or(200.0)),
        None => member(scope, desc, "status").map(|v| v.number_value(scope).unwrap_or(0.0)),
    };
    let failed = resp.is_none() && status_given.is_none();
    let headers = member(scope, desc, "headers").or_else(|| member(scope, resp.or(answer), "headers")).and_then(|h| v8::Local::<v8::Object>::try_from(h).ok());
    let [tao_header, content_type, encoding_header, timing_header] = match headers {
        Some(h) => crate::fetch_rules::response_headers(scope, h, ["timing-allow-origin", "content-type", "content-encoding", "server-timing"]),
        None => [None, None, None, None],
    };
    let content_type = content_type.or_else(|| string_of(scope, answer, "contentType", true));
    // (…its sizes a text body's, its response's, or as given; none of a network error)
    let (mut encoded, mut decoded) = (0.0, 0.0);
    if answer.is_some() && !blocked {
        let bytes = member(scope, answer, "bytes").and_then(|v| v8::Local::<v8::ArrayBufferView>::try_from(v).ok());
        let size = match (bytes, member(scope, answer, "size").and_then(|n| n.number_value(scope))) {
            (_, Some(size)) => size,
            (Some(b), _) => b.byte_length() as f64,
            (None, None) => string_of(scope, answer, "body", false).map_or(0.0, |b| b.len() as f64),
        };
        (encoded, decoded) = (int_of(scope, answer, "encoded").unwrap_or(size), size);
    } else if answer.is_none() && !failed {
        if let Some(body) = string_of(scope, desc, "body", false) {
            (encoded, decoded) = (body.len() as f64, body.len() as f64);
        } else {
            let sized = if resp.is_some() { [resp, resp] } else { [desc, desc] };
            let (bytes_key, encoded_key) = if resp.is_some() { ("bytes", "encoded") } else { ("decoded", "encoded") };
            decoded = int_of(scope, sized[0], bytes_key).unwrap_or(0.0);
            encoded = int_of(scope, sized[1], encoded_key).unwrap_or(decoded);
        }
    }
    let status = match status_given {
        Some(n) => n,
        None => int_of(scope, resp, "status").unwrap_or(0.0),
    };
    // (…a response's, or a worker's answer the client followed redirects to: sw-client.js `workerAnswerFacts`, sw_request.rs
    // `SwChain#take` — a redirect a worker followed inside its answer none of the entry's, so no other answer may say it)
    let redirected_resp = flag_of(scope, resp.or(answer), "redirected");
    let final_url = if redirected_resp { string_of(scope, resp.or(answer), "url", true) } else { None };
    let mut initiator = string_of(scope, desc, "initiatorType", true).unwrap_or_else(|| "other".to_owned());
    let mut no_cors = flag_of(scope, desc, "noCors");
    // (…a navigation's request — a frame's document's, a plugin's resource's — whose status and type a cross-origin
    // response exposes none of: Resource Timing "mark resource timing", the response's origin not the request's)
    let mut navigation = false;
    let mut memory_cached = false;
    let mut render_blocking = false;
    let cid = crate::dom::realm_id(scope);
    // (…of its consumer's `kind` — `J_*`, constants.js, `J_*` here for a fetch only an entry is filed for — its request's
    // `plan`, else its element's (`nid`) now: what says its initiator type, whether its request is a no-cors one and
    // whether the page files it at all — `filed_once`)
    use crate::subresource_judge::{J_CLASSIC_SCRIPT, J_LINK, J_SHEET};
    if let Some(kind) = member(scope, desc, "kind").and_then(|v| v.uint32_value(scope)) {
        let nid = member(scope, desc, "nid").and_then(|v| v.integer_value(scope)).and_then(crate::dom::NodeId::from_i64);
        let owner = member(scope, desc, "owner").and_then(|v| v.integer_value(scope)).and_then(crate::dom::NodeId::from_i64);
        let planned = member(scope, desc, "plan").and_then(|v| v.uint32_value(scope));
        let broken = flag_of(scope, desc, "broken");
        let realm = crate::dom::realm(scope, cid);
        if let Some(by_kind) = initiator_of(realm, kind, nid) {
            initiator = by_kind.to_owned();
        }
        if planned.is_some() || planned_kind(kind) {
            let plan = planned.unwrap_or_else(|| crate::subresource_plan::plan_in(realm, kind, nid, None, None));
            no_cors = crate::subresource_plan::no_cors(plan);
            navigation = crate::subresource_plan::navigation(plan);
        }
        memory_cached = planned_kind(kind);
        // (…an `@import`'s where its owner's does)
        if matches!(kind & 0xff, J_LINK | J_SHEET | J_CLASSIC_SCRIPT | crate::subresource_plan::J_MODULE_SCRIPT) {
            render_blocking = realm.blocks_rendering(cid, owner.or(nid), &name);
        }
        let ok = !failed && (200.0..300.0).contains(&status);
        if !filed_once(realm, kind, nid, &name, failed || broken, ok, no_cors) {
            return;
        }
    }
    let response_type = string_of(scope, desc, "type", true).or_else(|| string_of(scope, resp.or(answer), "type", true));
    let cached_given = raw(scope, desc, "cached");
    let cached = if cached_given.is_undefined() { string_of(scope, resp, "cached", true) } else { cached_given.boolean_value(scope).then(|| cached_given.to_rust_string_lossy(scope)) };
    let redirected_given = raw(scope, desc, "redirected");
    let redirected = if redirected_given.is_undefined() { redirected_resp } else { redirected_given.boolean_value(scope) };
    let now = crate::agent_clock::perf_now(crate::dom::dom(scope), cid);
    let start = member(scope, desc, "startTime").and_then(|v| v.number_value(scope)).unwrap_or(now);
    let mut end = member(scope, desc, "endTime").and_then(|v| v.number_value(scope)).unwrap_or(now);
    let opaque = response_type.as_deref() == Some("opaque");
    let worker = member(scope, desc, "worker").and_then(|leg| WorkerLeg::of(scope, leg));
    let told = member(scope, resp.or(answer), "timing");
    let answered = match string_of(scope, desc, "answered", true) {
        Some(name) => Answer::of(&name),
        None => (answer.is_some() && told.is_none()).then_some(Answer::Made),
    };
    let (chain, redirected) = match told.and_then(|v| v8::Local::<v8::Array>::try_from(v).ok()) {
        Some(told) => {
            let item = |i: u32| told.get_index(scope, i).map_or((false, 0.0), |v| (v.is_true(), v.number_value(scope).unwrap_or(0.0)));
            // (…redirected too where its response, an opaque one, does not say it)
            let interim = told.get_index(scope, 5).filter(|v| v.is_number()).and_then(|v| v.number_value(scope));
            (Chain { allowed: item(0).0, crossed: item(1).0, redirected: item(3).1, responded: item(4).1, interim }, redirected || item(2).0)
        }
        None => {
            let tao = string_of(scope, resp.or(answer), "tao", false).or(tao_header);
            // (…a worker's answer of another origin's too, whatever URL it answers: Chrome and Firefox, where the text's
            // "TAO check" is passed by a request of its own origin's)
            let foreign = matches!(response_type.as_deref(), Some("cors" | "opaque"));
            let chain = Chain::of_response(&name, final_url.as_deref().unwrap_or(&name), foreign, crate::dom::realm(scope, cid).location.origin(), tao.as_deref());
            (chain, redirected)
        }
    };
    // (…a tick of the clock after its start at least, as it took time to answer — but a document's resource the memory
    // cache answered, in none: Chrome and Firefox)
    // (…and after the time its servers slept, which takes none on the clock beyond it)
    let slept = start + chain.redirected + chain.responded;
    if (end <= start || (end - slept).abs() < 1e-6) && !(memory_cached && cached.as_deref() == Some("cache")) {
        end = crate::agent_clock::perf_answered(crate::dom::dom(scope), cid, if end <= start { start } else { slept });
    }
    let facts = Facts {
        chain,
        opaque,
        document: navigation || matches!(initiator.as_str(), "iframe" | "frame" | "object" | "embed"),
        no_cors,
        start,
        end,
        cached,
        encoded,
        decoded,
        redirected,
        status,
        content_type,
        content_encoding: string_of(scope, resp, "contentEncoding", false).or(encoding_header),
        server_timing: string_of(scope, resp, "serverTiming", false).or(timing_header),
        render_blocking,
        failed,
        worker,
        answered,
        name,
    };
    let out = v8::Object::new(scope);
    let set = |scope: &mut v8::PinScope<'_, '_>, k: &str, value: v8::Local<'_, v8::Value>| {
        if let Some(k) = key(scope, k) {
            out.create_data_property(scope, k.into(), value);
        }
    };
    let (name, start) = (text(scope, &facts.name), v8::Number::new(scope, facts.start).into());
    set(scope, "name", name);
    set(scope, "startTime", start);
    let initiator = text(scope, &initiator);
    set(scope, "initiatorType", initiator);
    set_fields(scope, out, entry_fields(&facts));
    rv.set(out.into());
}

// The attributes `fields` of an entry set on `out`, the record the bindings make it of.
pub(crate) fn set_fields(scope: &mut v8::PinScope<'_, '_>, out: v8::Local<'_, v8::Object>, fields: Vec<(&'static str, Field)>) {
    for (k, field) in fields {
        let value: v8::Local<v8::Value> = match field {
            Field::Number(n) => v8::Number::new(scope, n).into(),
            Field::Text(t) => text(scope, &t),
            Field::Metrics(metrics) => {
                let mut items: Vec<v8::Local<v8::Value>> = Vec::new();
                for m in metrics {
                    items.push(text(scope, &m.name));
                    items.push(v8::Number::new(scope, m.duration).into());
                    items.push(text(scope, &m.description));
                }
                v8::Array::new_with_elements(scope, &items).into()
            }
        };
        if let Some(k) = key(scope, k) {
            out.create_data_property(scope, k.into(), value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts {
            name: "https://a.test/x.js".into(),
            chain: Chain { allowed: true, ..Chain::default() },
            opaque: false,
            document: false,
            no_cors: false,
            start: 10.0,
            end: 12.0,
            cached: None,
            encoded: 100.0,
            decoded: 400.0,
            redirected: false,
            status: 200.0,
            content_type: Some("text/javascript; charset=utf-8".into()),
            content_encoding: Some("gzip".into()),
            server_timing: Some("db;dur=5".into()),
            render_blocking: true,
            failed: false,
            worker: None,
            answered: None,
        }
    }
    fn number(fields: &[(&str, Field)], key: &str) -> f64 {
        match fields.iter().find(|(k, _)| *k == key) {
            Some((_, Field::Number(n))) => *n,
            _ => f64::NAN,
        }
    }
    fn string(fields: &[(&str, Field)], key: &str) -> String {
        match fields.iter().find(|(k, _)| *k == key) {
            Some((_, Field::Text(t))) => t.clone(),
            _ => "?".into(),
        }
    }

    #[test]
    fn an_entry_shows_what_its_fetch_lets_it() {
        let own = entry_fields(&facts());
        assert_eq!((number(&own, "transferSize"), number(&own, "secureConnectionStart"), number(&own, "responseStatus")), (400.0, 10.0, 200.0));
        assert_eq!((string(&own, "contentType"), string(&own, "contentEncoding"), string(&own, "renderBlockingStatus")), ("text/javascript".into(), "gzip".into(), "blocking".into()));
        let cross = entry_fields(&Facts { name: "https://b.test/x.js".into(), chain: Chain { crossed: true, ..Chain::default() }, ..facts() });
        assert_eq!((number(&cross, "transferSize"), number(&cross, "connectStart"), number(&cross, "responseStatus")), (0.0, 0.0, 200.0));
        // (…what its CORS lets the page read of its body shown all the same, and of an opaque one nothing)
        assert_eq!((string(&cross, "contentEncoding"), string(&cross, "nextHopProtocol"), number(&cross, "encodedBodySize")), ("gzip".into(), "".into(), 100.0));
        let opaque = entry_fields(&Facts { name: "https://b.test/x.js".into(), no_cors: true, chain: Chain { crossed: true, ..Chain::default() }, ..facts() });
        assert_eq!((string(&opaque, "contentEncoding"), number(&opaque, "encodedBodySize")), ("".into(), 0.0));
        let cached = entry_fields(&Facts { cached: Some("cache".into()), ..facts() });
        assert_eq!((number(&cached, "transferSize"), string(&cached, "deliveryType")), (0.0, "cache".into()));
        let validated = entry_fields(&Facts { cached: Some("validated".into()), ..facts() });
        assert_eq!((number(&validated, "transferSize"), string(&validated, "deliveryType")), (300.0, "cache".into()));
        let failed = entry_fields(&Facts { failed: true, ..facts() });
        assert_eq!((number(&failed, "fetchStart"), number(&failed, "responseEnd"), number(&failed, "requestStart")), (10.0, 12.0, 0.0));
    }

    #[test]
    fn an_entry_shows_its_time_with_a_service_worker() {
        let times = |f: Facts| {
            let fields = entry_fields(&f);
            ["workerStart", "redirectEnd", "fetchStart", "requestStart", "responseStart", "responseEnd", "transferSize"].map(|key| number(&fields, key))
        };
        let offered = |from, left, answered| Facts { worker: Some(WorkerLeg { from, left, gone: false, routed: None }), answered, end: 30.0, ..facts() };
        // (…its worker's answer from then, let go the network's from then)
        assert_eq!(times(offered(10.0, 15.0, Some(Answer::Made))), [10.0, 0.0, 10.0, 10.0, 15.0, 30.0, 0.0]);
        assert_eq!(times(offered(10.0, 15.0, Some(Answer::Relayed))), [10.0, 0.0, 10.0, 10.0, 15.0, 30.0, 400.0]);
        let answered = Chain { allowed: true, responded: 5.0, ..Chain::default() };
        assert_eq!(times(Facts { chain: answered.clone(), ..offered(10.0, 15.0, None) }), [10.0, 0.0, 10.0, 15.0, 20.1, 30.0, 400.0]);
        // (…waited for in vain, the network's from then all the same)
        let gone = Some(WorkerLeg { from: 10.0, left: 15.0, gone: true, routed: None });
        assert_eq!(times(Facts { chain: answered, worker: gone, ..offered(10.0, 15.0, None) }), [0.0, 0.0, 10.0, 15.0, 20.1, 30.0, 400.0]);
        // (…the last hop's)
        assert_eq!(times(Facts { redirected: true, ..offered(20.0, 25.0, Some(Answer::Made)) }), [20.0, 20.0, 20.0, 20.0, 25.0, 30.0, 0.0]);
        // (…a cross-origin one's too, but a frame's document's)
        let hidden = |document| Facts { chain: Chain { crossed: true, ..Chain::default() }, document, ..offered(10.0, 15.0, None) };
        assert_eq!((times(hidden(false))[0], times(hidden(true))[0], times(hidden(false))[4]), (10.0, 0.0, 0.0));
        assert_eq!(times(Facts { failed: true, ..offered(10.0, 15.0, None) })[0], 0.0);
    }

    #[test]
    fn an_entry_tells_how_a_service_workers_rules_routed_it() {
        let routed = |wire: &str, chain: Chain| {
            let worker = Some(WorkerLeg { from: 10.0, left: 15.0, gone: false, routed: Routed::of(wire) });
            let fields = entry_fields(&Facts { worker, chain, end: 30.0, ..facts() });
            (["workerStart", "workerRouterEvaluationStart", "workerCacheLookupStart"].map(|key| number(&fields, key)), ["workerMatchedSourceType", "workerFinalSourceType"].map(|key| string(&fields, key)))
        };
        let own = || facts().chain;
        let names = |matched: &str, answered: &str| [matched.to_owned(), answered.to_owned()];
        assert_eq!(routed("", own()), ([10.0, 0.0, 0.0], names("", "")));
        assert_eq!(routed(" ", own()), ([10.0, 10.0, 0.0], names("", "")));
        assert_eq!(routed("fetch-event network", own()), ([10.0, 10.0, 0.0], names("fetch-event", "network")));
        assert_eq!(routed("cache network", own()), ([0.0, 10.0, 10.0], names("cache", "network")));
        // (…one the page may not time tells none of it)
        assert_eq!(routed("network network", Chain { crossed: true, ..Chain::default() }), ([0.0, 0.0, 0.0], names("", "")));
    }

    #[test]
    fn a_chain_is_timed_where_every_response_that_has_to_lets_it() {
        let of = |hops: &[(&str, Option<&str>)]| {
            let urls: Vec<String> = hops.iter().map(|(url, _)| format!("https://{url}.test/")).collect();
            let allow: Vec<Option<String>> = hops.iter().map(|(_, tao)| tao.map(str::to_owned)).collect();
            let chain = Chain::of_navigation("https://a.test", &urls, &allow);
            (chain.allowed, chain.crossed)
        };
        let (any, own) = (Some("*"), Some("https://a.test"));
        assert_eq!(of(&[("a", None), ("a", None)]), (true, false));
        assert_eq!(of(&[("b", None)]), (false, true));
        assert_eq!(of(&[("a", None), ("b", own)]), (true, true));
        // (…back at its own origin from another, tainted: by a header still, and no longer by its name — Chrome and
        // Firefox)
        assert_eq!(of(&[("b", any), ("a", None)]), (false, true));
        assert_eq!(of(&[("a", None), ("b", None), ("a", any)]), (false, true));
        assert_eq!(of(&[("a", None), ("b", any), ("a", any)]), (true, true));
        assert_eq!(of(&[("a", None), ("b", own), ("a", own)]), (false, true));
        let answered = |final_url, tao| Chain::of_response("https://a.test/x", final_url, false, "https://a.test", tao);
        assert!(answered("https://a.test/x", None).allowed && !answered("https://b.test/y", None).allowed && answered("https://b.test/y", any).allowed);
    }

    #[test]
    fn an_entrys_times_are_those_its_servers_took() {
        let slow = Chain { allowed: true, redirected: 3.0, responded: 4.0, ..Chain::default() };
        let times = |f: Facts| {
            let fields = entry_fields(&f);
            ["redirectStart", "redirectEnd", "fetchStart", "requestStart", "responseStart", "responseEnd"].map(|k| number(&fields, k))
        };
        assert_eq!(times(Facts { chain: slow, redirected: true, end: 20.0, ..facts() }), [10.0, 13.0, 13.0, 13.0, 17.1, 20.0]);
        let interim = entry_fields(&Facts { chain: Chain { interim: Some(1.0), ..slow }, end: 20.0, ..facts() });
        assert_eq!(["firstInterimResponseStart", "responseStart", "finalResponseHeadersStart"].map(|k| number(&interim, k)), [11.1, 11.1, 14.1]);
        assert_eq!(times(Facts { chain: slow, redirected: true, ..facts() }), [10.0, 12.0, 12.0, 12.0, 12.0, 12.0]);
        assert_eq!(times(Facts { chain: Chain { allowed: false, ..slow }, redirected: true, end: 20.0, ..facts() }), [0.0, 0.0, 10.0, 0.0, 0.0, 20.0]);
    }

    fn st(value: &str) -> Vec<(String, f64, String)> {
        server_timing(value).into_iter().map(|m| (m.name, m.duration, m.description)).collect()
    }

    #[test]
    fn server_timing_parses_as_its_spec_says() {
        assert_eq!(st(r#"db;dur=53, app;dur=47.2;desc="a, b""#), vec![("db".into(), 53.0, "".into()), ("app".into(), 47.2, "a, b".into())]);
        assert_eq!(st("cache;desc=hit;desc=miss;dur=1;dur=2"), vec![("cache".into(), 1.0, "hit".into())]);
        assert_eq!(st(r#"x;desc="q\"q""#), vec![("x".into(), 0.0, "q\"q".into())]);
        // (…what the grammar cannot take ignored, not the metric — WPT server_timing_header-parsing 63, 65, 67, 69, 70)
        assert_eq!(st("bad junk, ok"), vec![("bad".into(), 0.0, "".into()), ("ok".into(), 0.0, "".into())]);
        assert_eq!(st("metric;desc=d1 d2;dur=123.4"), vec![("metric".into(), 123.4, "d1".into())]);
        assert_eq!(st(r#"metric==   ""foo;dur=123.4"#), vec![("metric".into(), 123.4, "".into())]);
        assert_eq!(st("metric;dur foo=12"), vec![("metric".into(), 0.0, "".into())]);
        assert_eq!(st(r#"metric;desc="\\"#), vec![("metric".into(), 0.0, "".into())]);
        assert_eq!(st("m;dur= 7"), vec![("m".into(), 7.0, "".into())]);
        assert_eq!(st(r#"m;dur=" 7""#), vec![("m".into(), 7.0, "".into())]);
        assert_eq!(st(";dur=1, ,y"), vec![("y".into(), 0.0, "".into())]);
    }

    #[test]
    fn mime_types_and_codings_minimize() {
        assert_eq!(minimize_mime("application/x-javascript; charset=utf-8"), "text/javascript");
        assert_eq!(minimize_mime("application/ld+json"), "application/json");
        assert_eq!(minimize_mime("image/svg+xml"), "image/svg+xml");
        assert_eq!(minimize_mime("application/atom+xml"), "application/xml");
        assert_eq!(minimize_mime("TEXT/HTML"), "text/html");
        assert_eq!(minimize_mime("nonsense"), "");
        assert_eq!(minimize_mime("text/plain, application/json"), "application/json");
        assert_eq!(content_encoding(" GZIP "), "gzip");
        assert_eq!(content_encoding("gzip, br"), "multiple");
        assert_eq!(content_encoding("identity"), "@unknown");
        assert!(timing_allowed(" https://a.test , *", "https://b.test"));
        assert!(!timing_allowed("https://a.test", "https://b.test"));
    }
}

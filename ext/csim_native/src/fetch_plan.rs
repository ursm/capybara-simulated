// A fetch the host makes, hop by hop (Fetch "main fetch" → "HTTP fetch" → "HTTP-network-or-cache fetch", with
// "HTTP-redirect fetch" between hops): the request as it stands — its method, URL, header list, whether its body is gone —
// and the chain's latches — whether it has been at another origin than its client's, its origin tainted, its referrer
// source and policy — and, at each hop, what comes next: an answer from the HTTP cache, the request to dispatch (and the
// CORS-preflight to send first), a network error, a redirect followed, or the response. The host keeps the transport — the Rack env, the dispatch, the bodies, the stored responses, the cookie
// store's writes — and asks this at each step (`begin_hop`, `request_facts`, `select`, `preflight_answer`, `response`).

use std::cell::RefCell;

use magnus::{function, method, prelude::*, Error, IntoValue, RArray, RHash, RModule, Ruby, TryConvert, Value};

use crate::fetch_chain::{Followed, Headers, Judged, RequestChain};
use crate::fetch_hop::{ClientFacts, FetchHops};
use crate::fetch_rules::{bad_port, redirect_status};
use crate::mixed_content::Verdict;
use crate::referrer::RedirectTaint;
// Request cache modes that never read the store, and those that serve a stored response however stale.
const SKIP_READ: [&str; 2] = ["no-store", "reload"];
const SERVE_STALE: [&str; 2] = ["force-cache", "only-if-cached"];
// An author's conditional header: the caller revalidates itself — an externally conditionalized request, whose validators
// and whose 304 are its own (RFC 9111 §4.3.2; Chrome's and Firefox's) — so the HTTP cache neither answers nor stores it,
// whatever its mode, and a request of the default cache mode is a no-store one (Fetch "HTTP-network-or-cache fetch";
// request-cache-default-conditional: "treated similarly to no-store").
const CONDITIONAL: [&str; 5] = ["if-none-match", "if-modified-since", "if-match", "if-unmodified-since", "if-range"];
// A request of a range of the resource: the network's to answer, a 206 of the bytes it asked for — the HTTP cache keeps
// whole responses and combines no ranges (http_cache.rs `CACHEABLE`), so it neither answers one with the whole response
// it has nor stores what comes of it (RFC 9111 §3.3; Firefox sends each to the network too, Chrome answers a 206 cut from
// what it stored) — not the whole resource a server answered one with either, which a cache may store: the one rule for
// a request of a range, whatever answers it.
const RANGE: &str = "range";
// The statuses whose response has no body (Fetch "null body status"), and a HEAD's response has none either.
const NULL_BODY: [u32; 3] = [204, 205, 304];
// What a redirect error raises as — the message the host has always warned a `redirect: "error"` fetch with.
const REDIRECT_ERROR: &str = "[capybara-simulated] fetch: redirect blocked by redirect=error mode";
const TOO_MANY: &str = "[capybara-simulated] fetch exceeded 20 redirects";

// The request as it stands (fetch_chain.rs: its origin as its hops send it the request's, 'null' once a redirect tainted
// it, none for a mode-less load), and the chain's latches.
struct State {
    chain: RequestChain,
    crossed: bool,
    tainted: bool,
    // The origin its response must let time it (Fetch "TAO check": the request's, serialized), from the first hop at
    // another origin than its client's on — none needed before — and whether every response so far that had to has: the
    // request's "timing allow failed" flag, unset.
    timed_as: Option<String>,
    timed: bool,
    // This hop's: the Referer it sent, whether it is a CORS hop to another origin, whether it sent cookies (its cookie
    // context), its Origin and Sec-Fetch, whether it drops its Content-Length, whether it revalidates a stored response,
    // whether it answered a challenge.
    referer: Option<String>,
    cross_origin: bool,
    send_cookies: bool,
    cookies: Option<u32>,
    origin_sent: Option<String>,
    sec: Option<(&'static str, String, String)>,
    drop_length: bool,
    revalidating: bool,
    answered: bool,
    // …and whether a 421 of its has had the request sent again.
    resent: bool,
}

#[magnus::wrap(class = "Capybara::Simulated::Native::FetchPlan", free_immediately)]
pub(crate) struct FetchPlan {
    hops: FetchHops,
    no_cors: bool,
    same_origin: bool,
    cors: bool,
    // The request's origin (none for a mode-less load), whatever a redirect made of how its hops send it.
    origin: Option<String>,
    doc_origin: Option<String>,
    client_origin: Option<String>,
    credentials: String,
    redirect_mode: String,
    cache_mode: String,
    conditional: bool,
    ranged: bool,
    // The credentials an XHR's `open()` brought, as an `Authorization` value, answering a Basic challenge.
    challenge: Option<String>,
    // The headers the user agent set itself where a CORS-preflight would not ask about them (lowercased names): an
    // EventSource reconnection's `Last-Event-ID` (`ua_headers`).
    ua_headers: Vec<String>,
    // What its client's Content Security Policy asks of the URLs it is redirected to, and the destination it asks by.
    csp: Option<std::sync::Arc<crate::csp::RequestCheck>>,
    destination: String,
    // Whether it is a navigation's; and the origins of its client and of the documents above it, where they are known, as
    // mixed content is judged by (mixed_content.rs).
    navigation: bool,
    contexts: Vec<String>,
    // The request's use-CORS-preflight flag (an XHR's whose upload has listeners): a preflight to another origin
    // whatever its method and headers (Fetch main fetch step 12).
    preflight: bool,
    // The URL the request was made for, where its URL list had more than one URL before the network took it: a service
    // worker's redirects before it fell through.
    followed_from: Option<String>,
    // The session's CORS-preflight cache and authentication entries (cors.rs, http_auth.rs).
    preflight_cache: u64,
    auth_entries: u64,
    st: RefCell<State>,
}

fn lower(name: &[u8]) -> String {
    String::from_utf8_lossy(name).to_ascii_lowercase()
}
fn header_pairs(value: RArray) -> Result<Headers, Error> {
    value
        .into_iter()
        .map(|pair| {
            let pair = RArray::try_convert(pair)?;
            Ok((crate::fetch_rules::ruby_bytes(pair.entry(0)?), crate::fetch_rules::ruby_bytes(pair.entry(1)?)))
        })
        .collect()
}
// (…each a UTF-8 string where its bytes are UTF-8, as the caller gave it, else a byte string)
fn pairs(ruby: &Ruby, headers: &Headers) -> RArray {
    let string = |b: &[u8]| std::str::from_utf8(b).map_or_else(|_| ruby.str_from_slice(b), |s| ruby.str_new(s));
    let out = ruby.ary_new_capa(headers.len());
    for (k, v) in headers {
        let _ = out.push((string(k), string(v)));
    }
    out
}
fn http_origin(url: &str) -> Option<String> {
    crate::referrer::http_origin(url)
}
// The URL and the origin a request's client is judged by: its URL where it is an HTTP(S) one, else the page's (`top_url`);
// its origin the one the client says (an opaque `null`, a worker's), else that URL's.
fn request_client(url: Option<String>, origin: Option<String>, top_url: Option<String>) -> (Option<String>, Option<String>) {
    let client = url.filter(|u| http_origin(u).is_some()).or(top_url);
    let origin = origin.filter(|o| !o.is_empty()).or_else(|| client.as_deref().and_then(http_origin));
    (client, origin)
}
fn port_blocked(url: &ada_url::Url) -> bool {
    url.port().parse::<u32>().is_ok_and(bad_port)
}
fn has_userinfo(url: &str) -> bool {
    ada_url::Url::parse(url, None).is_ok_and(|u| !u.username().is_empty() || !u.password().is_empty())
}
// (…a command and its payload, as the host reads it: `[name, *payload]`)
fn command(ruby: &Ruby, name: &str, payload: &[Value]) -> RArray {
    let out = ruby.ary_new_capa(payload.len() + 1);
    let _ = out.push(name);
    for v in payload {
        let _ = out.push(*v);
    }
    out
}

impl FetchPlan {
    // FetchPlan.new(request, sessions) -> the plan of the fetch `request` describes, or nil for a URL no fetch here goes
    // to (no HTTP(S) one; a blocked port — Fetch "port blocking": a network error before any connection). `request` is
    // the host's description, by name: `method`, `url` (resolved), `headers` (pairs), `body_empty`, `body_streamed` (its
    // body a stream's, which can't be sent again), `redirect`, `mode`
    // (nil a mode-less internal load's), `credentials`, `referrer_policy`, `referrer` (nil its client's URL, '' none),
    // `cache`, `initiator` (a worker re-issuing a navigation: the request's origin whatever its mode), `site_seed`,
    // `origin_null`, `redirect_taint` (the redirect-taint its URL list has so far, a network leg's after a service worker
    // answered a hop with a redirect: referrer.rs `RedirectTaint::name`, nil none), `redirected_from` (the first URL of a
    // list of more than one, nil of one), `redirects` (how many redirects it followed already, which count towards the 20 a chain
    // follows: nil none), `cors_preflight` (its use-CORS-preflight flag), `client_url`, `client_origin`,
    // `ancestors`, `cookie_cross_site`, `navigation_cross_site`, `nav_dest`, `dest`, `top_url` (the page's document's URL,
    // which a load whose `ancestors` are nil, not known, is under), `worker` ([its site for cookies], nil for none),
    // `csp` (the number of its client's CSP list's check of its redirects: csp.rs `RequestCheck`, nil none),
    // `ua_headers` (the names of headers the user agent set itself that no CORS-preflight asks about, nil for none);
    // `sessions` [preflight cache, authentication entries].
    fn new(ruby: &Ruby, request: RHash, sessions: (u64, u64)) -> Result<Option<Self>, Error> {
        let get = |key: &str| request.aref::<_, Value>(ruby.to_symbol(key));
        let text = |key: &str| -> Result<Option<String>, Error> { Option::<String>::try_convert(get(key)?) };
        let flag = |key: &str| -> Result<bool, Error> { Ok(get(key)?.to_bool()) };
        let target = text("url")?.unwrap_or_default();
        if !ada_url::Url::parse(&target, None).is_ok_and(|u| matches!(u.protocol(), "http:" | "https:") && !port_blocked(&u)) {
            return Ok(None);
        }
        let mode = text("mode")?;
        // (…a credentials, redirect and cache mode named '' its default, as none)
        let named = |key: &str| -> Result<Option<String>, Error> { Ok(text(key)?.filter(|v| !v.is_empty())) };
        let credentials = named("credentials")?.unwrap_or_else(|| "same-origin".to_owned());
        // The CLIENT: the realm that called fetch/XHR — its own document's URL, a service worker's script URL — and, where
        // that is no HTTP(S) URL (an about:blank / javascript: / data: realm's), the page's; its origin the realm's where
        // it says (a sandboxed document's opaque `null` its URL does not carry), else its URL's.
        let client_url = text("client_url")?;
        let (client, client_origin) = request_client(client_url.clone(), text("client_origin")?, text("top_url")?);
        // The request's origin for every mode — Fetch appends an Origin to every non-GET/HEAD request whatever its mode —
        // and the document origin a mode's response type is judged by; a mode-less internal load has none. A worker's
        // re-issued navigation (`initiator`) is of its initiator's whatever its mode, a document's own navigation request
        // of its document's.
        let moded = matches!(mode.as_deref(), Some("cors" | "no-cors" | "same-origin" | "websocket"));
        let initiator = text("initiator")?;
        let origin = initiator.clone().or_else(|| moded.then(|| client_origin.clone()).flatten());
        let doc_origin = moded.then(|| client_origin.clone()).flatten();
        // Its referrer: an explicit one, else its client's URL; '' none.
        let ref_source = if get("referrer")?.is_nil() { client.clone() } else { text("referrer")? };
        // The origin Sec-Fetch-Site measures from, whatever the referrer policy makes of the Referer: an explicit
        // initiator's, else the referrer's, else the client's (an about:blank document's: its creator's).
        let sec_initiator = initiator.or_else(|| ref_source.as_deref().and_then(http_origin)).or_else(|| client_origin.clone());
        let worker: Option<RArray> = Option::try_convert(get("worker")?)?;
        let worker_site = worker.map(|w| w.entry::<Option<String>>(0)).transpose()?;
        // (…its ancestors known, a pop-up's document with none among them, the page's document is none of them)
        let ancestors: Option<RArray> = Option::try_convert(get("ancestors")?)?;
        let top_document = if ancestors.is_some() { None } else { text("top_url")? };
        let ancestors = ancestors.map_or(Ok(Vec::new()), |a| a.into_iter().map(Option::<String>::try_convert).collect::<Result<Vec<_>, _>>())?;
        // (…a worker's its creator's too, by its site for cookies: a `data:` URL's worker has no other)
        let contexts = [&client_url, &client_origin, &top_document, &worker_site.clone().flatten()].into_iter().chain(&ancestors).flatten().cloned().collect();
        let mut headers = header_pairs(RArray::try_convert(get("headers")?)?)?;
        // (…an EventSource reconnection's `Last-Event-ID`, the one header a user agent sets that it sends cross-origin
        // with no preflight: HTML sets it in the request's header list and Fetch would preflight it, but Chrome sends
        // it without one (measured 2026-10-30: a reconnection to another origin, no OPTIONS) while Chrome and Firefox
        // preflight the same header on a page's fetch() and XHR; whatwg/fetch#1788 (open) would safelist it outright,
        // and WPT eventsource/request-credentials passes in all three engines only without the preflight)
        let ua_headers: Option<RArray> = Option::try_convert(get("ua_headers")?)?;
        let ua_headers = ua_headers.map_or(Ok(Vec::new()), |a| a.into_iter().map(|v| String::try_convert(v).map(|s| s.to_ascii_lowercase())).collect::<Result<Vec<_>, _>>())?;
        // (…the XHR's challenge credentials, which its marker header carries: never sent until a challenge asks for them)
        let challenge = headers
            .iter()
            .position(|(k, _)| k.eq_ignore_ascii_case(b"x-csim-auth-challenge"))
            .map(|i| format!("Basic {}", String::from_utf8_lossy(&headers.remove(i).1)));
        let conditional = headers.iter().any(|(k, _)| CONDITIONAL.contains(&lower(k).as_str()));
        let ranged = headers.iter().any(|(k, _)| lower(k) == RANGE);
        let mut cache_mode = named("cache")?.unwrap_or_else(|| "default".to_owned());
        if conditional && cache_mode == "default" {
            cache_mode = "no-store".to_owned();
        }
        let of_mode = |m: &str| mode.as_deref() == Some(m);
        let (cors, no_cors, same_origin) = (of_mode("cors"), of_mode("no-cors"), of_mode("same-origin"));
        let hops = FetchHops::new(ClientFacts {
            mode: mode.clone(),
            dest: text("dest")?,
            nav_dest: text("nav_dest")?,
            credentials: credentials.clone(),
            origin: origin.clone(),
            doc_origin: doc_origin.clone(),
            client_origin: client_origin.clone(),
            sec_initiator,
            client_url,
            top_document,
            ancestors,
            worker_site,
            cross_site_frame: flag("cookie_cross_site")?,
            navigation_cross_site: flag("navigation_cross_site")?,
        });
        hops.seed(text("site_seed")?);
        Ok(Some(FetchPlan {
            hops,
            no_cors,
            same_origin,
            cors,
            origin: origin.clone(),
            doc_origin,
            client_origin,
            credentials,
            redirect_mode: named("redirect")?.unwrap_or_else(|| "follow".to_owned()),
            cache_mode,
            conditional,
            ranged,
            challenge,
            ua_headers,
            csp: Option::<u64>::try_convert(get("csp")?)?.and_then(crate::csp::request_check),
            destination: text("nav_dest")?.or(text("dest")?).unwrap_or_default(),
            navigation: !get("nav_dest")?.is_nil(),
            contexts,
            followed_from: text("redirected_from")?,
            preflight: flag("cors_preflight")?,
            preflight_cache: sessions.0,
            auth_entries: sessions.1,
            st: RefCell::new(State {
                chain: RequestChain {
                    method: text("method")?.unwrap_or_else(|| "GET".to_owned()),
                    target,
                    headers,
                    body_empty: flag("body_empty")?,
                    // (…none where a worker's redirect made it a bodyless GET)
                    body_streamed: flag("body_streamed")? && text("method")?.is_some_and(|m| m != "GET"),
                    effective_origin: if flag("origin_null")? { Some("null".to_owned()) } else { origin },
                    taint: RedirectTaint::named(text("redirect_taint")?.as_deref()),
                    ref_policy: text("referrer_policy")?,
                    ref_source,
                    passed: Vec::new(),
                    dispatches: Option::<u32>::try_convert(get("redirects")?)?.unwrap_or(0),
                },
                crossed: false,
                tainted: false,
                timed_as: None,
                timed: true,
                referer: None,
                cross_origin: false,
                send_cookies: false,
                cookies: None,
                origin_sent: None,
                sec: None,
                drop_length: false,
                revalidating: false,
                answered: false,
                resent: false,
            }),
        }))
    }

    // #target / #request_method / #redirected? / #url_list: the request as it stands.
    fn target(&self) -> String {
        self.st.borrow().chain.target.clone()
    }
    fn request_method(&self) -> String {
        self.st.borrow().chain.method.clone()
    }
    fn redirected(&self) -> bool {
        self.followed_from.is_some() || self.st.borrow().chain.redirected()
    }
    fn url_list(&self) -> Vec<String> {
        self.st.borrow().chain.url_list()
    }
    // Whether the HTTP cache may be read for this hop: a GET of the whole resource, no author conditional, a mode that
    // reads it, and the chain at its client's origin still (a cross-origin hop always goes to the network, so the mode
    // filtering runs).
    fn reads_cache(st: &State, plan: &FetchPlan) -> bool {
        st.chain.method == "GET" && !plan.conditional && !plan.ranged && !st.crossed && !SKIP_READ.contains(&plan.cache_mode.as_str())
    }
    // …and written with its response: a GET of the whole resource, not `no-store`, no author conditional.
    fn writes_cache(&self, method: &str) -> bool {
        method == "GET" && self.cache_mode != "no-store" && !self.conditional && !self.ranged
    }
    // The header list a hop sends: the request's, and what its cache mode appends where the request has none of its own
    // (Fetch "HTTP-network-or-cache fetch", to the hop's copy alone — the request's own is what a CORS-preflight is
    // judged by): a no-cache request asks every cache on the way to revalidate, a no-store or reload one to step aside.
    fn sent_headers<'h>(&self, headers: &'h Headers) -> std::borrow::Cow<'h, Headers> {
        if !matches!(self.cache_mode.as_str(), "no-cache" | "no-store" | "reload") {
            return std::borrow::Cow::Borrowed(headers);
        }
        let mut sent = headers.clone();
        let mut append = |name: &[u8], value: &[u8]| {
            if !sent.iter().any(|(k, _)| k.eq_ignore_ascii_case(name)) {
                sent.push((name.to_vec(), value.to_vec()));
            }
        };
        match self.cache_mode.as_str() {
            "no-cache" => append(b"Cache-Control", b"max-age=0"),
            "no-store" | "reload" => {
                append(b"Pragma", b"no-cache");
                append(b"Cache-Control", b"no-cache");
            }
            _ => {}
        }
        std::borrow::Cow::Owned(sent)
    }
    // Whether the request is CORS-unsafe — no safelisted method, or a header no CORS-safelisted one: its CORS-preflight's
    // method and header names, None for a safe one.
    fn unsafe_request(&self, st: &State) -> Option<Vec<String>> {
        let mut names = crate::cors::unsafe_header_names(&st.chain.headers);
        names.retain(|n| !self.ua_headers.contains(n));
        let safe = crate::fetch_rules::cors_safelisted_method(st.chain.method.to_ascii_uppercase().as_bytes()) && names.is_empty();
        (self.preflight || !safe).then_some(names)
    }

    // #begin_hop -> the next hop of the chain, as Fetch "HTTP-network-or-cache fetch" makes its request before it asks
    // the HTTP cache — whose stored response for it is the one that request matches (RFC 9111 §4.1: what its `Vary`
    // nominates), the host's to look up and `select` by: nil, or ['error', message] for a network error (`message` one
    // the host raises with, nil for none). The request itself the host asks for where it needs it (`request_facts`): to
    // match a stored response that varies, and to send it — not to answer from one that does not.
    fn begin_hop(ruby: &Ruby, rb_self: &Self) -> Option<RArray> {
        let plan = rb_self;
        let mut st = plan.st.borrow_mut();
        if st.chain.dispatch().is_none() {
            return Some(command(ruby, "error", &[TOO_MANY.into_value_with(ruby)]));
        }
        // (…its first hop checked as the request was made, before any leg of it)
        if let Some(csp) = plan.csp.as_ref().filter(|_| plan.followed_from.is_some() || st.chain.redirected()) {
            let made_for = plan.followed_from.as_ref().or(st.chain.passed.first()).unwrap_or(&st.chain.target);
            if csp.blocks_redirect(made_for, &st.chain.target, &plan.destination) {
                return Some(command(ruby, "error", &[ruby.qnil().as_value()]));
            }
        }
        // (…mixed content by the URL that policy was asked of, as Fetch "main fetch" has it — a navigation's never here: a
        // frame's is judged as its navigation makes it, navigate.rs `mixed_content`)
        if !plan.navigation {
            let upgrades = plan.csp.as_ref().and_then(|csp| csp.upgrades);
            match crate::mixed_content::judge(&st.chain.target, &plan.destination, plan.contexts.iter().map(String::as_str), upgrades) {
                Verdict::Allowed => {}
                Verdict::Upgraded(url) => st.chain.target = url,
                Verdict::Blocked => return Some(command(ruby, "error", &[ruby.qnil().as_value()])),
            }
        }
        // (…cross-origin-ness for the request's mode and its response's type, latched: a tainted origin is of none)
        let target_origin = http_origin(&st.chain.target);
        let tainted_origin = st.chain.effective_origin.as_deref() == Some("null");
        st.crossed |= plan.doc_origin.as_deref().is_some_and(|d| tainted_origin || target_origin.as_deref() != Some(d));
        st.tainted |= plan.client_origin.as_deref() == Some("null") || target_origin.as_deref() != plan.client_origin.as_deref();
        if st.tainted {
            let origin = plan.client_origin.as_ref().filter(|_| !st.chain.taint.origin_tainted());
            st.timed_as = Some(origin.cloned().unwrap_or_else(|| "null".to_owned()));
        }
        if plan.same_origin && st.crossed {
            return Some(command(ruby, "error", &[ruby.qnil().as_value()]));
        }
        // Fetch "fetch" step 12-13 / "HTTP-network-or-cache fetch": a bodyless request sends Content-Length: 0 only where
        // its method is POST or PUT (send-entity-body-none, request-headers custom-method).
        let upper = st.chain.method.to_ascii_uppercase();
        st.drop_length = st.chain.body_empty && upper != "POST" && upper != "PUT";
        st.referer = st.chain.referer();
        let (cross_origin, origin, sec, cookies) =
            plan.hops.hop(st.chain.target.clone(), st.chain.method.clone(), st.chain.effective_origin.clone(), st.chain.ref_policy.clone(), st.chain.taint);
        st.cross_origin = cross_origin;
        st.send_cookies = cookies.is_some();
        st.cookies = cookies;
        st.origin_sent = origin;
        st.sec = sec;
        (st.answered, st.resent) = (false, false);
        None
    }

    // #request_facts -> the hop's request: [method, target, header pairs, drop Content-Length, Referer, cookie context
    // (nil: no credentials included — no `Cookie` sent, no `Set-Cookie` stored; fetch_hop.rs), pre-emptive Authorization,
    // Origin, Sec-Fetch [site, mode, dest]].
    fn request_facts(ruby: &Ruby, rb_self: &Self) -> RArray {
        let plan = rb_self;
        let st = plan.st.borrow();
        // (…an authentication entry sent ahead of a challenge, where the request includes credentials, sent no
        // Authorization of its own and brought none to answer one with)
        let sent_authorization = st.chain.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(b"authorization"));
        let preemptive = if st.send_cookies && !sent_authorization && plan.challenge.is_none() {
            crate::http_auth::entry(plan.auth_entries, st.chain.target.clone())
        } else {
            None
        };
        ruby.ary_from_iter([
            st.chain.method.clone().into_value_with(ruby),
            st.chain.target.clone().into_value_with(ruby),
            pairs(ruby, &plan.sent_headers(&st.chain.headers)).as_value(),
            st.drop_length.into_value_with(ruby),
            st.referer.clone().into_value_with(ruby),
            st.cookies.into_value_with(ruby),
            preemptive.into_value_with(ruby),
            st.origin_sent.clone().into_value_with(ruby),
            st.sec.clone().into_value_with(ruby),
        ])
    }

    // #select(cache, now) -> how the hop's request is answered, the stored response it matches being `cache` ([status,
    // fresh, age, location fields] or nil; the host keeps the store), `now` the window's clock, in seconds, which the preflight cache
    // runs on:
    // - ['error', message] — a network error (`message` one the host raises with, nil for none);
    // - ['serve_cache', tainted] — the stored response is the answer;
    // - ['cache_follow', from] — a stored redirect followed from the cache (`from` the hop it was of, for the trace);
    // - ['opaque_redirect_cached'] — a stored redirect, its request's redirect mode "manual";
    // - ['dispatch', revalidate, preflight] — the request to send, conditional on the stored response's validators
    //   where `revalidate` says so, the CORS-preflight first where `preflight` [unsafe names, Origin] says so.
    fn select(ruby: &Ruby, rb_self: &Self, cache: Option<(u32, bool, f64, RArray)>, now: f64) -> Result<RArray, Error> {
        let plan = rb_self;
        let mut st = plan.st.borrow_mut();
        let read = Self::reads_cache(&st, plan);
        let stored = cache.filter(|_| read);
        st.revalidating = stored.is_some();
        if let Some((status, fresh, age, locations)) = &stored {
            if SERVE_STALE.contains(&plan.cache_mode.as_str()) || (*fresh && plan.cache_mode != "no-cache" && crate::http_cache::taken_as_is(&st.chain.headers, *age)) {
                if redirect_status(*status) {
                    match plan.redirect_mode.as_str() {
                        "error" => return Ok(command(ruby, "error", &[REDIRECT_ERROR.into_value_with(ruby)])),
                        "follow" => {}
                        _ => return Ok(command(ruby, "opaque_redirect_cached", &[])),
                    }
                    match plan.follow(&mut st, *status, *locations)? {
                        Followed::Answer => {}
                        Followed::Fail => return Ok(command(ruby, "error", &[ruby.qnil().as_value()])),
                        Followed::Follow(from, _) => return Ok(command(ruby, "cache_follow", &[from.into_value_with(ruby)])),
                    }
                }
                let tainted = st.tainted && !st.crossed;
                return Ok(command(ruby, "serve_cache", &[tainted.into_value_with(ruby)]));
            }
        }
        if plan.cache_mode == "only-if-cached" {
            return Ok(command(ruby, "error", &[ruby.qnil().as_value()]));
        }
        // A CORS request to a URL with credentials is a network error (access-control-and-redirects "user info").
        if st.cross_origin && has_userinfo(&st.chain.target) {
            return Ok(command(ruby, "error", &[ruby.qnil().as_value()]));
        }
        // The CORS-preflight, judged at every hop: a cross-origin CORS-unsafe request's, unless the cache covers it.
        let origin_sent = st.chain.effective_origin.clone().unwrap_or_default();
        let preflight = if st.cross_origin {
            plan.unsafe_request(&st)
                .filter(|names| !crate::cors::covers_request(plan.preflight_cache, origin_sent.clone(), st.chain.target.clone(), plan.credentials == "include", st.chain.method.clone(), names.clone(), now, plan.preflight))
                .map(|names| (names, origin_sent))
        } else {
            None
        };
        Ok(command(ruby, "dispatch", &[st.revalidating.into_value_with(ruby), preflight.into_value_with(ruby)]))
    }

    // #preflight_answer(response, now) -> whether the CORS-preflight's response ([status, its Access-Control-Allow-*
    // and -Max-Age values]) grants the request — its grant stored in the preflight cache; a refusal lets
    // the cache's entries for the request's origin and URL go (Fetch "clear cache entries").
    fn preflight_answer(&self, response: (u32, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>), now: f64) -> bool {
        let st = self.st.borrow();
        let (status, acao, acac, methods, headers, max_age) = response;
        let origin = st.chain.effective_origin.clone().unwrap_or_default();
        let names = self.unsafe_request(&st).unwrap_or_default();
        let granted = crate::cors::grant_preflight(
            self.preflight_cache,
            (status, acao, acac, methods, headers, max_age),
            origin.clone(),
            st.chain.target.clone(),
            self.credentials == "include",
            st.chain.method.clone(),
            names,
            now,
            self.preflight,
        );
        if !granted {
            crate::cors::forget(self.preflight_cache, origin, st.chain.target.clone());
        }
        granted
    }

    // #response(status, fields, sent_authorization) -> what the hop's response makes of the chain, its `fields`
    // [WWW-Authenticate, Access-Control-Allow-Origin, -Credentials, Referrer-Policy (parsed), Location fields]:
    // - ['resend', authorization] — the host sends the request again, and asks again: with `authorization`, a Basic
    //   challenge answered, or nil as it was, one the server said it was no server for (a 421);
    // - ['revalidated', expose, tainted] — a 304 that revalidates the stored response, the host's to refresh and answer
    //   with (`expose` whether credentialed, where its headers are a CORS response's to filter; nil where not);
    // - ['error', message] — a network error;
    // - ['opaque_redirect'] — a redirect, its request's mode "manual";
    // - ['follow', store, to_get] — the next hop (`store` whether the redirect response is stored first, `to_get`
    //   whether the request's body goes);
    // - ['error', nil, store] — a redirect that fails to be followed (`store` whether it is stored all the same);
    // - ['final', type, null body, store, expose, tainted] — the response.
    fn response(ruby: &Ruby, rb_self: &Self, status: u32, fields: RArray, sent_authorization: bool) -> Result<RArray, Error> {
        let plan = rb_self;
        let mut st = plan.st.borrow_mut();
        let (www, acao, acac, policy, locations): (Option<String>, Option<String>, Option<String>, Option<String>, RArray) = TryConvert::try_convert(fields.as_value())?;
        // Transparent HTTP Basic authentication (http_auth.rs `answers_challenge`): answered once.
        if !st.answered && crate::http_auth::answers_challenge(status, plan.challenge.is_some(), plan.cors && st.crossed, st.send_cookies, sent_authorization, www.as_deref()) {
            st.answered = true;
            return Ok(command(ruby, "resend", &[plan.challenge.clone().into_value_with(ruby)]));
        }
        // …which a body that is a stream's can't be sent again for (step 14.2), nor after a 421 ("Misdirected Request"),
        // which has the request sent once more on a new connection (step 16).
        if st.chain.body_streamed && status == 401 && !(plan.cors && st.crossed) && st.send_cookies {
            return Ok(command(ruby, "error", &[ruby.qnil().as_value()]));
        }
        if status == 421 && !st.resent && !st.chain.body_streamed {
            st.resent = true;
            return Ok(command(ruby, "resend", &[ruby.qnil().as_value()]));
        }
        // (…the credentials an answered challenge brought kept for the origin that did not refuse them again)
        if let Some(challenge) = plan.challenge.as_ref().filter(|_| st.answered && status != 401) {
            crate::http_auth::accepted(plan.auth_entries, st.chain.target.clone(), challenge.clone());
        }
        let credentialed = plan.credentials == "include";
        let expose = st.cross_origin.then_some(credentialed);
        if status == 304 && st.revalidating {
            let tainted = st.tainted && !st.crossed;
            return Ok(command(ruby, "revalidated", &[expose.into_value_with(ruby), tainted.into_value_with(ruby)]));
        }
        // Fetch "CORS check", on every cross-origin response — a redirect's too; a request that took the preflight path
        // failing it lets the preflight cache's entries for its origin and URL go.
        if st.cross_origin {
            let origin = st.chain.effective_origin.clone();
            if !crate::cors::check(acao.as_deref(), acac.as_deref(), origin.as_deref(), credentialed) {
                if plan.unsafe_request(&st).is_some() {
                    crate::cors::forget(plan.preflight_cache, origin.unwrap_or_default(), st.chain.target.clone());
                }
                return Ok(command(ruby, "error", &[ruby.qnil().as_value()]));
            }
        }
        // A redirect in a mode that does not follow it, its status alone: `error` a network error; `manual` an
        // opaque-redirect, but none of another origin for a no-cors request.
        if redirect_status(status) && plan.redirect_mode != "follow" {
            if plan.redirect_mode == "error" {
                return Ok(command(ruby, "error", &[REDIRECT_ERROR.into_value_with(ruby)]));
            }
            if plan.no_cors && st.crossed {
                return Ok(command(ruby, "error", &[ruby.qnil().as_value()]));
            }
            return Ok(command(ruby, "opaque_redirect", &[]));
        }
        let store = plan.writes_cache(&st.chain.method);
        if redirect_status(status) {
            let referer = st.referer.clone();
            match plan.follow(&mut st, status, locations)? {
                Followed::Answer => {}
                Followed::Fail => return Ok(command(ruby, "error", &[ruby.qnil().as_value(), store.into_value_with(ruby)])),
                Followed::Follow(_, to_get) => {
                    st.chain.refer_on(referer, policy);
                    return Ok(command(ruby, "follow", &[store.into_value_with(ruby), to_get.into_value_with(ruby)]));
                }
            }
        }
        let null_body = st.chain.method.eq_ignore_ascii_case("HEAD") || NULL_BODY.contains(&status);
        let kind = if plan.no_cors && st.crossed {
            "opaque"
        } else if st.crossed {
            "cors"
        } else {
            "basic"
        };
        let tainted = st.tainted && !st.crossed;
        Ok(command(
            ruby,
            "final",
            &[
                kind.into_value_with(ruby),
                null_body.into_value_with(ruby),
                store.into_value_with(ruby),
                expose.into_value_with(ruby),
                tainted.into_value_with(ruby),
            ],
        ))
    }

    // #time_hop(headers) -> whether the hops so far let its client time them, the last one's response headers
    // `headers`: Fetch's "TAO check", each response's.
    fn time_hop(&self, headers: Value) -> Result<bool, Error> {
        let mut st = self.st.borrow_mut();
        if let Some(origin) = st.timed_as.clone().filter(|_| st.timed) {
            let tao = crate::response_headers::ResponseFields::read(Some(headers))?.timing_allow_origin;
            st.timed = tao.is_some_and(|tao| crate::resource_timing::timing_allowed(&tao, &origin));
        }
        Ok(st.timed)
    }
    // #timing(headers, redirected, responded, interim) -> what the entry of the fetch is told of its chain of hops, ended in the
    // response whose headers are `headers` (resource_timing.rs `Chain`): [whether its client may time it, whether it
    // left its client's origin, whether it was redirected, how long its redirects took its servers and how long its
    // last response's headers did after them, in milliseconds, and the first interim response ahead of it, nil for none].
    fn timing(&self, headers: Value, redirected: f64, responded: f64, interim: Option<f64>) -> Result<(bool, bool, bool, f64, f64, Option<f64>), Error> {
        let timed = self.time_hop(headers)?;
        Ok((timed, self.st.borrow().tainted, self.redirected(), redirected, responded, interim))
    }

    // Fetch "HTTP-redirect fetch" (fetch_chain.rs `follow`), the request judged as this fetch's mode has it.
    fn follow(&self, st: &mut State, status: u32, locations: RArray) -> Result<Followed, Error> {
        let locations = locations.into_iter().map(|l| magnus::RString::try_convert(l).map(crate::fetch_rules::ruby_bytes)).collect::<Result<Vec<_>, _>>()?;
        // (…a mode-less load's origin its client's, for the redirect-taint: Fetch has every request one)
        let origin = self.origin.as_deref().or(self.client_origin.as_deref()).unwrap_or("");
        let judged = Judged { cors: self.cors, origin, tainting_cors: self.cors && st.crossed };
        Ok(st.chain.follow(status, &locations, &judged))
    }
}

pub(crate) fn define(native: RModule, ruby: &Ruby) -> Result<(), Error> {
    let class = native.define_class("FetchPlan", ruby.class_object())?;
    class.define_singleton_method("new", function!(FetchPlan::new, 2))?;
    class.define_method("target", method!(FetchPlan::target, 0))?;
    class.define_method("request_method", method!(FetchPlan::request_method, 0))?;
    class.define_method("redirected?", method!(FetchPlan::redirected, 0))?;
    class.define_method("url_list", method!(FetchPlan::url_list, 0))?;
    class.define_method("begin_hop", method!(FetchPlan::begin_hop, 0))?;
    class.define_method("request_facts", method!(FetchPlan::request_facts, 0))?;
    class.define_method("select", method!(FetchPlan::select, 2))?;
    class.define_method("preflight_answer", method!(FetchPlan::preflight_answer, 2))?;
    class.define_method("response", method!(FetchPlan::response, 3))?;
    class.define_method("time_hop", method!(FetchPlan::time_hop, 1))?;
    class.define_method("timing", method!(FetchPlan::timing, 4))?;
    // Native.client_origin(client_url, client_origin, top_url) -> the origin a request of that client is made as, as a
    // plan judges it (`request_client`); nil for none.
    native.define_module_function("client_origin", function!(|url: Option<String>, origin: Option<String>, top: Option<String>| request_client(url, origin, top).1, 3))?;
    Ok(())
}

// The HTTP cache (RFC 9111) of the host's fetches: its policy — whether a response may be stored and for how long it is
// fresh, and what a 304 that revalidates a stored one makes of it — and its store (`HttpCache`), the responses it keeps.
// A private cache's view: this is a browser's, one profile's — a session's, its windows' and workers', never another
// session's (the host owns one per driver).

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

use magnus::value::Opaque;
use magnus::{gc, prelude::*, DataTypeFunctions, Error, RArray, RHash, RString, Ruby, TypedData, Value};

use crate::civil::{civil_from_days, days_from_civil};

// RFC 9111 §3 / §4.2.2: the statuses stored with a validator alone, or a heuristic lifetime — 302 and 307 with none (a
// temporary redirect served stale is a redirect that has moved on). A response of any other final status is stored with
// explicit freshness, an error's too (§3; Chrome 159, where Firefox 162 stores none). No 206: the store keeps whole
// responses and combines no ranges, and §3.3 has it that "a cache MUST NOT store incomplete or partial-content responses if
// it does not support the Range and Content-Range header fields" — one stored by its URL answered the next request of the
// whole. Nor a 304, which is no response of its own.
const CACHEABLE: [u32; 13] = [200, 203, 204, 300, 301, 302, 307, 308, 404, 405, 410, 414, 501];
const HEURISTIC: [u32; 11] = [200, 203, 204, 300, 301, 308, 404, 405, 410, 414, 501];
// RFC 9110 §9.2.1: the methods that are safe; a request of any other is unsafe.
const SAFE_METHODS: [&[u8]; 4] = [b"GET", b"HEAD", b"OPTIONS", b"TRACE"];
// The heuristic lifetime: a tenth of the time since the response's Last-Modified (§4.2.2's suggestion, as browsers use
// it), at most a day.
const HEURISTIC_CAP: f64 = 24.0 * 60.0 * 60.0;
// §1.2.2: a delta-seconds too great to hold.
const DELTA_SECONDS_MAX: f64 = 2_147_483_648.0;
// `Vary` fields a stored response answers whatever the request said: none the host ever sends — kept with none of the
// request's values (`Kept::varied_of`), so a response varying on these alone answers any request, by its URL.
const SAFE_VARY: [&str; 1] = ["accept-encoding"];

// The fields of a response the policy reads, each its field lines combined ("a, b"), None for none.
#[derive(Default)]
pub(crate) struct Fields<'a> {
    pub(crate) cache_control: Option<&'a str>,
    pub(crate) pragma: Option<&'a str>,
    pub(crate) expires: Option<&'a str>,
    pub(crate) date: Option<&'a str>,
    pub(crate) last_modified: Option<&'a str>,
    pub(crate) etag: Option<&'a str>,
    pub(crate) vary: Option<&'a str>,
    pub(crate) age: Option<&'a str>,
}

// What a stored response is kept with: the seconds it stays fresh for from the moment it was stored (`max_age`, its
// freshness lifetime less its age then — none for a response with none, revalidated each use; ≤ 0 stale already) and whether
// every use revalidates it (`no-cache`).
#[derive(Debug, PartialEq)]
pub(crate) struct Policy {
    pub(crate) max_age: Option<f64>,
    pub(crate) no_cache: bool,
}

#[derive(Default)]
struct Directives {
    no_store: bool,
    no_cache: bool,
    immutable: bool,
    max_age: Option<f64>,
}

// §5.2: a Cache-Control's directives, case-insensitive, a value in token or quoted-string form. A directive given more
// than once is read where it is first given (§4.2.1 lets a cache use the first). A max-age that is no delta-seconds makes
// the response stale (a lifetime of 0) rather than be ignored, so no ill-formed one lends it freshness.
fn directives(value: Option<&str>) -> Directives {
    let mut d = Directives::default();
    let mut seen_max_age = false;
    for part in list_members(value.unwrap_or("")) {
        let (key, val) = match part.split_once('=') {
            Some((k, v)) => (k.trim(), Some(v.trim().trim_matches('"'))),
            None => (part.trim(), None),
        };
        match key.to_ascii_lowercase().as_str() {
            "no-store" => d.no_store = true,
            "no-cache" => d.no_cache = true,
            "immutable" => d.immutable = true,
            // (…`s-maxage` and `private` a shared cache's alone: a browser's cache ignores the one and may store what the
            // other keeps from a shared one, §5.2.2.7)
            "max-age" if !seen_max_age => {
                seen_max_age = true;
                d.max_age = Some(val.map_or(0.0, delta_seconds));
            }
            _ => {}
        }
    }
    d
}
// A list's members (RFC 9110 §5.6.1), split at the commas outside a quoted-string — `no-cache="a, no-store"` one member,
// whose quoted commas name no directive.
fn list_members(value: &str) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    let mut escaped = false;
    value.split(move |c: char| {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ',' if !quoted => return true,
            _ => {}
        }
        false
    })
}
// §1.2.2 "delta-seconds": digits alone; one past what a cache can hold is the greatest it can; anything else 0.
fn delta_seconds(v: &str) -> f64 {
    if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
        return 0.0;
    }
    v.parse::<f64>().map_or(DELTA_SECONDS_MAX, |s| s.min(DELTA_SECONDS_MAX))
}

// §5.3 / RFC 9110 §5.6.7 "HTTP-date", as seconds since the epoch: IMF-fixdate, and the obsolete RFC 850 and asctime
// forms a recipient must accept — robustly, as the section encourages: the weekday unread, the month and zone in any case,
// the whitespace between fields any run of it. Its year four digits (RFC 850's two, read as the most recent year with
// them not more than 50 years past `now`, as the section requires); its clock two digits each. None for anything else.
pub(crate) fn http_date(value: &str, now: f64) -> Option<f64> {
    let parts: Vec<&str> = value.split_ascii_whitespace().collect();
    let digits = |s: &str, n: std::ops::RangeInclusive<usize>| (n.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<i64>().ok()).flatten();
    let month = |m: &str| ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"].iter().position(|n| n.eq_ignore_ascii_case(m)).map(|i| i as i64 + 1);
    let clock = |t: &str| -> Option<i64> {
        let mut it = t.split(':').map(|n| digits(n, 2..=2));
        let (h, m, s) = (it.next()??, it.next()??, it.next()??);
        (it.next().is_none() && h < 24 && m < 60 && s < 61).then_some(h * 3600 + m * 60 + s)
    };
    let gmt = |z: &str| z.eq_ignore_ascii_case("GMT");
    let (year, mon, day, time) = match parts.as_slice() {
        // Sun, 06 Nov 1994 08:49:37 GMT
        [_, d, m, y, t, z] if gmt(z) => (digits(y, 4..=4)?, month(m)?, digits(d, 1..=2)?, clock(t)?),
        // Sunday, 06-Nov-94 08:49:37 GMT
        [_, dmy, t, z] if gmt(z) => {
            let mut it = dmy.split('-');
            let (d, m, y) = (it.next()?, it.next()?, it.next()?);
            if it.next().is_some() {
                return None;
            }
            let (mon, day, time) = (month(m)?, digits(d, 1..=2)?, clock(t)?);
            // (…in this century, else the last: a timestamp more than 50 years ahead of now is the one 100 years before)
            let (today, secs) = ((now / 86_400.0).floor() as i64, now.rem_euclid(86_400.0) as i64);
            let (this_year, this_month, this_day) = civil_from_days(today);
            let limit = days_from_civil(this_year + 50, this_month, this_day) * 86_400 + secs;
            let year = this_year - this_year.rem_euclid(100) + digits(y, 2..=2)?;
            let year = if days_from_civil(year, mon, day) * 86_400 + time > limit { year - 100 } else { year };
            (year, mon, day, time)
        }
        // Sun Nov  6 08:49:37 1994
        [_, m, d, t, y] => (digits(y, 4..=4)?, month(m)?, digits(d, 1..=2)?, clock(t)?),
        _ => return None,
    };
    if !(1..=31).contains(&day) {
        return None;
    }
    Some((days_from_civil(year, mon, day) * 86_400 + time) as f64)
}
// §4.2.1 the freshness lifetime — max-age, else Expires less Date (an invalid Expires, "0" the common one, in the past:
// §5.3), else, for a status heuristically cacheable, a tenth of the time since Last-Modified — less §4.2.3's age the
// response had when it came (`now`): the greater of how long it was since its Date and its Age.
fn lifetime(d: &Directives, f: &Fields<'_>, heuristic: bool, now: f64) -> Option<f64> {
    let date = f.date.and_then(|d| http_date(d, now));
    let explicit = d.max_age.or_else(|| f.expires.map(|e| http_date(e, now).map_or(0.0, |exp| (exp - date.unwrap_or(now)).clamp(0.0, DELTA_SECONDS_MAX))));
    let lifetime = explicit.or_else(|| {
        let modified = f.last_modified.and_then(|m| http_date(m, now))?;
        let age = date.unwrap_or(now) - modified;
        (heuristic && age > 0.0).then(|| (age * 0.1).floor().min(HEURISTIC_CAP))
    })?;
    let apparent = date.map_or(0.0, |d| (now - d).max(0.0));
    let age = f.age.map_or(0.0, |a| delta_seconds(a.trim()));
    Some(lifetime - apparent.max(age))
}

// The request header fields a `Vary` value nominates (RFC 9111 §4.1), each name lowercased, once.
fn nominated(vary: Option<&str>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in vary.unwrap_or("").split(',').map(|f| f.trim().to_ascii_lowercase()) {
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

// §3 "Storing Responses in Caches": what a response of `status` with `fields`, come at `now`, is stored with — None where
// it may not be: a partial response, one of a status not cacheable by default without explicit freshness, `no-store`, a `Vary: *` (§4.1: it matches no request), and nothing
// to go on (no freshness, no validator).
pub(crate) fn storable(status: u32, f: &Fields<'_>, now: f64) -> Option<Policy> {
    if status < 200 || matches!(status, 206 | 304) {
        return None;
    }
    let policy = kept(status, f, now)?;
    if !CACHEABLE.contains(&status) {
        return policy.max_age.is_some().then_some(policy);
    }
    (policy.max_age.is_some() || f.etag.is_some() || f.last_modified.is_some()).then_some(policy)
}
// §4.3.4: what a stored response of `status` is kept with once a 304 updated its fields to `f` — None where they now
// forbid keeping it (the request is answered from it all the same).
pub(crate) fn refreshed(status: u32, f: &Fields<'_>, now: f64) -> Option<Policy> {
    kept(status, f, now)
}
fn kept(status: u32, f: &Fields<'_>, now: f64) -> Option<Policy> {
    let d = directives(f.cache_control);
    if d.no_store || nominated(f.vary).iter().any(|name| name == "*") {
        return None;
    }
    Some(Policy { max_age: lifetime(&d, f, HEURISTIC.contains(&status), now), no_cache: d.no_cache || !d.immutable && pragma_no_cache(f.pragma) })
}
// A response's `Pragma: no-cache`: its Cache-Control's `no-cache`, whatever that field says beside it. §5.4 specifies the
// field for requests alone ("the meaning of 'Pragma: no-cache' in responses was never specified"); Chrome and Firefox
// both read a response's so — a member of its list, in any case, with a `max-age` or an Expires or neither — and
// revalidate what they stored of it at every use (measured 2026-12-18, Chrome 159 and Firefox). But beside an `immutable`
// (RFC 8246), which Chrome 159 revalidates all the same and Firefox 162 doesn't, that field's word stands.
fn pragma_no_cache(value: Option<&str>) -> bool {
    list_members(value.unwrap_or("")).any(|member| member.trim().eq_ignore_ascii_case("no-cache"))
}
// §4.4 "Invalidating Stored Responses": whether a response of `status` to a request of `method` invalidates what is
// stored for the request's URL — "a cache MUST invalidate the target URI when it receives a non-error status code in
// response to an unsafe request method", a non-error status one of 200 to 399 (Fetch "HTTP-network-or-cache fetch":
// "in the range 200 to 399, inclusive").
pub(crate) fn invalidates(method: &[u8], status: u32) -> bool {
    !SAFE_METHODS.contains(&method) && (200..400).contains(&status)
}
// …and the URLs of `url`'s origin its Location and Content-Location name, which it invalidates too: a cache MAY, "MUST NOT"
// another origin's. Firefox 162 does and Chrome 159 doesn't; the WPT asks for it, and the page a form's POST redirects to is
// what the POST changed.
fn invalidated_with(url: &str, headers: &[(String, Vec<u8>)]) -> Vec<String> {
    let Ok(target) = ada_url::Url::parse(url, None) else { return Vec::new() };
    let named = headers.iter().filter(|(name, _)| matches!(name.as_str(), "location" | "content-location"));
    let named = named.filter_map(|(_, value)| ada_url::Url::parse(String::from_utf8_lossy(value), Some(url)).ok());
    named.filter(|named| named.origin() == target.origin()).map(|named| named.href().to_owned()).collect()
}
// §4.2: whether a response stored at `stored_at` with `policy`'s fields is fresh at `now` — never one every use
// revalidates.
pub(crate) fn fresh(stored_at: f64, max_age: Option<f64>, no_cache: bool, now: f64) -> bool {
    !no_cache && max_age.is_some_and(|m| m > 0.0 && now - stored_at < m)
}
// §5.2.1: whether a request of the header fields `sent` takes a fresh response `age` seconds old as it is, or has it
// validated first: its `Cache-Control`'s `no-cache`, a `max-age` it has reached — `Pragma: no-cache` read where there
// is no `Cache-Control` (§5.4). (…Chrome 159 and Firefox 162 both have `max-age=0` and `no-cache` go to the network and
// serve `max-age=5` and `only-if-cached` from the cache; its `min-fresh`, a preference, Firefox honours and Chrome
// doesn't)
pub(crate) fn taken_as_is<K: AsRef<[u8]>, V: AsRef<[u8]>>(sent: &[(K, V)], age: f64) -> bool {
    let field = |name: &str| {
        let values = sent.iter().filter(|(k, _)| k.as_ref().eq_ignore_ascii_case(name.as_bytes()));
        values.map(|(_, v)| String::from_utf8_lossy(v.as_ref())).reduce(|a, b| format!("{a}, {b}").into())
    };
    match field("cache-control") {
        Some(control) => {
            let asked = directives(Some(&control));
            !asked.no_cache && asked.max_age.is_none_or(|most| age < most)
        }
        None => !pragma_no_cache(field("pragma").as_deref()),
    }
}
// §4.3.4: a field a 304 does not update in the stored response — one describing the content it carries none of, its
// cookies (a stored response keeps none), and the host's own `x-csim-*`.
pub(crate) fn unrefreshed(name: &str) -> bool {
    matches!(name, "content-encoding" | "content-length" | "content-range" | "transfer-encoding" | "set-cookie") || name.starts_with("x-csim-")
}

// — the store —

// What a response is stored by: its request's target URI — the URL without its fragment, which no request sends (RFC 9110
// §7.1), so `/a.svg#one` and `/a.svg#two` are one resource's, and an unsafe request of either invalidates it.
fn target_uri(url: RString) -> Vec<u8> {
    without_fragment(crate::fetch_rules::ruby_bytes(url))
}
fn without_fragment(mut uri: Vec<u8>) -> Vec<u8> {
    if let Some(fragment) = uri.iter().position(|&b| b == b'#') {
        uri.truncate(fragment);
    }
    uri
}

// The fields a stored response's policy reads, by name (`Fields`).
const POLICY_FIELDS: [&str; 8] = ["cache-control", "pragma", "expires", "date", "last-modified", "etag", "vary", "age"];
// What it keeps at most — a session's store outlives every reset, and a long app suite mints fresh URLs per example
// (Discourse's per-test themes and colour schemes, a JSON per record): so many responses, and so many bytes of them
// (their bodies, URLs and fields, and the sources made of them: `Stored::size`), as a browser's disk cache keeps a size. Past either, the least recently used go —
// down to three quarters of it, so a full store is not swept at every store — and with each, what was made of it. A
// response of more than an eighth of the bytes is not stored at all, as Chrome's disk cache refuses one (Firefox: 50 MB):
// an app's bundled script runs to megabytes, and one the store refused is fetched and compiled again at every visit
// (Discourse's 18.7 MB chunk, past the 16 MB a 64 MB store took, cost its suite 6% of its instructions).
const MAX_ENTRIES: usize = 4096;
const MAX_BYTES: usize = 256 << 20;
const MAX_ENTRY_BYTES: usize = MAX_BYTES / 8;
// …and of what an app renders per request — its pages and JSON (`Stored::rendered`) — that are
// asked of the app again at each use but a fetch's that says otherwise (`force-cache`, `only-if-cached`), so many bytes past
// a reset: a suite makes them by the example, a record's page at a URL of its own (some 25 MB in Avo's 396), and no
// navigation after the reset takes one (`lookup_page`).
const MAX_RENDERED_BYTES: usize = 16 << 20;

// A stored response's header fields — each name lowercased, its field lines combined as one value (`combine`) — and what
// it is kept with: when it was stored or refreshed, the policy its fields give (`Policy`), and what the request it
// answered presented of the fields its `Vary` nominates (`Varied`).
struct Kept {
    headers: Vec<(String, Vec<u8>)>,
    stored_at: f64,
    // …and how many resets the session had had as the request it answered was made (`HttpCache::resets`).
    resets: u64,
    policy: Policy,
    varied: Varied,
}

// The values a request presents of the header fields a `Vary` nominates, by name — None where it has none of one — which
// a later request must present alike to be answered by the response stored with them (RFC 9111 §4.1: Chrome and Firefox
// keep them so, one response per URL). Read off the Rack env the request is sent with, as `combine` reads a field: its
// `HTTP_*` keys, Content-Type and Content-Length Rack's own.
type Varied = Vec<(String, Option<Vec<u8>>)>;

// …those of them the host may send (`SAFE_VARY`).
fn nominated_sent(vary: Option<&str>) -> Vec<String> {
    let mut names = nominated(vary);
    names.retain(|name| !SAFE_VARY.contains(&name.as_str()));
    names
}

// A header list's `Vary`, None for none.
fn vary_field(headers: &[(String, Vec<u8>)]) -> Option<String> {
    headers.iter().find(|(k, _)| k == "vary").map(|(_, v)| String::from_utf8_lossy(v).into_owned())
}

fn presented(names: Vec<String>, request: RHash) -> Result<Varied, Error> {
    names
        .into_iter()
        .map(|name| {
            let key = match name.as_str() {
                "content-type" => "CONTENT_TYPE".to_owned(),
                "content-length" => "CONTENT_LENGTH".to_owned(),
                _ => format!("HTTP_{}", name.to_ascii_uppercase().replace('-', "_")),
            };
            let value = match request.get(key) {
                Some(value) => combine(value)?,
                None => None,
            };
            Ok((name, value))
        })
        .collect()
}

impl Kept {
    fn field(&self, name: &str) -> Option<&[u8]> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_slice())
    }
    // …the fields its policy reads.
    fn policy_of(headers: &[(String, Vec<u8>)], rule: impl FnOnce(&Fields<'_>) -> Option<Policy>) -> Option<Policy> {
        let [cache_control, pragma, expires, date, last_modified, etag, vary, age] =
            POLICY_FIELDS.map(|name| headers.iter().find(|(k, _)| k == name).map(|(_, v)| String::from_utf8_lossy(v).into_owned()));
        rule(&Fields {
            cache_control: cache_control.as_deref(),
            pragma: pragma.as_deref(),
            expires: expires.as_deref(),
            date: date.as_deref(),
            last_modified: last_modified.as_deref(),
            etag: etag.as_deref(),
            vary: vary.as_deref(),
            age: age.as_deref(),
        })
    }
    // …and what `request` presents of the fields its `Vary` nominates.
    // (…but those the host never sends: `SAFE_VARY`)
    fn varied_of(headers: &[(String, Vec<u8>)], request: RHash) -> Result<Varied, Error> {
        presented(nominated_sent(vary_field(headers).as_deref()), request)
    }
    // Whether `request` presents the fields its `Vary` nominates as the request it answered did (§4.1).
    fn answers(&self, request: RHash) -> Result<bool, Error> {
        let names = self.varied.iter().map(|(name, _)| name.clone()).collect();
        Ok(presented(names, request)? == self.varied)
    }
}

// A stored response: its status, its body — decoded, as the page reads it: the String the host stored, frozen, which
// every hit is handed (a multi-MB bundle copied per hit cost the GC more than the fetch; marked by whatever holds it) —
// the size that body had on the wire (what a hit's Resource Timing entry reports as `encodedBodySize`), and what it is
// kept with, which a 304 replaces whole (`refresh`) so a thread reading it reads one of them.
struct Stored {
    status: u32,
    // (…the reason phrase its status line gave, where it came with one: its status message, as a hit's is)
    status_text: Option<Vec<u8>>,
    body: Opaque<RString>,
    encoded: Option<u64>,
    // Whether a document of another origin than its own asked for it, as a script, a prefetch …, or a page of another
    // site for a frame of it: it answers no navigation but such a frame's, which nothing else answers — a browser's
    // cache is partitioned by the site of the page, and gives a page none of what its opaque response blocking held
    // back (WPT preload/prefetch-document)
    embedded: bool,
    // Whether it is what an app renders per request rather than a file it serves: a page or JSON, by its type.
    rendered: bool,
    kept: RwLock<Arc<Kept>>,
    // (…the bytes it counts against `MAX_BYTES` — its URL's, body's and fields', as a 304 leaves them, and those of the
    // sources made of it (`Source::size`) — and when it was last used — stored, looked up, or answered from by what was
    // made of it — by the store's own clock)
    size: AtomicUsize,
    used: AtomicU64,
}

impl Stored {
    fn kept(&self) -> Arc<Kept> {
        self.kept.read().unwrap_or_else(PoisonError::into_inner).clone()
    }
    fn size(&self) -> usize {
        self.size.load(Ordering::Relaxed)
    }
}
// Whether a response of `headers` is a page or JSON (`Stored::rendered`).
fn is_rendered(headers: &[(String, Vec<u8>)]) -> bool {
    headers.iter().find(|(name, _)| name == "content-type").is_some_and(|(_, value)| {
        let essence = crate::mime::essence_of(&String::from_utf8_lossy(value));
        essence == "text/html" || crate::mime::is_json(&essence)
    })
}
// The bytes of a response's fields.
fn fields_size(headers: &[(String, Vec<u8>)]) -> usize {
    headers.iter().map(|(name, value)| name.len() + value.len()).sum()
}
// Whether what is made of `stored` answers by its URL at the time `at`: it is served without revalidation then (RFC 9111
// §4.2), and whatever a request presents — it varies on no field the host sends.
fn derivable(stored: &Stored, at: f64) -> bool {
    let kept = stored.kept();
    fresh(kept.stored_at, kept.policy.max_age, kept.policy.no_cache, at) && kept.varied.is_empty()
}

// A header value as one: each of its fields — a Rack 3 app may give an Array of them — without the HTTP whitespace
// around it, as an HTTP stack reads a field (Chrome and Firefox: ` 5 ` is `5`), combined with ", " as an HTTP response's
// header list combines them — as bytes, whatever encoding each is tagged with; None for none.
pub(crate) fn combine(value: Value) -> Result<Option<Vec<u8>>, Error> {
    if value.is_nil() {
        return Ok(None);
    }
    let fields: Vec<Value> = match RArray::from_value(value) {
        Some(list) => list.into_iter().collect(),
        None => vec![value],
    };
    let mut out = Vec::new();
    for (i, field) in fields.into_iter().enumerate() {
        if i > 0 {
            out.extend_from_slice(b", ");
        }
        let text: RString = field.funcall("to_s", ())?;
        let bytes = crate::fetch_rules::ruby_bytes(text);
        let start = bytes.iter().position(|b| !matches!(b, b'\t' | b' ')).unwrap_or(bytes.len());
        let end = bytes.iter().rposition(|b| !matches!(b, b'\t' | b' ')).map_or(start, |i| i + 1);
        out.extend_from_slice(&bytes[start..end]);
    }
    Ok(Some(out))
}
// Native.combined_field(value) -> `combine`'s, a binary String (nil for none).
pub(crate) fn combined_field_for_ruby(ruby: &Ruby, value: Value) -> Result<Option<RString>, Error> {
    Ok(combine(value)?.map(|v| ruby.str_from_slice(&v)))
}

// Native.http_no_store(headers) -> whether a response of header map `headers` forbids being stored at all: its
// Cache-Control's `no-store` (§5.2.2.5), read as the cache reads it (`directives`).
pub(crate) fn no_store_for_ruby(headers: Value) -> Result<bool, Error> {
    let fields = header_fields(headers)?;
    let control = fields.iter().find(|(name, _)| name == "cache-control").map(|(_, v)| String::from_utf8_lossy(v).into_owned());
    Ok(directives(control.as_deref()).no_store)
}

// Native.http_fresh(status, headers) -> whether a response of `status` and header map `headers` come now is one the
// cache stores and answers from without asking again: a document's kept for the next navigation to it (browser.rb).
pub(crate) fn fresh_for_ruby(status: u32, headers: Value) -> Result<bool, Error> {
    let at = now();
    let policy = Kept::policy_of(&header_fields(headers)?, |f| storable(status, f, at));
    Ok(policy.is_some_and(|p| fresh(at, p.max_age, p.no_cache, at)))
}

// A POST's response as its session history entry keeps it (session_history.rs `Data`), for a traversal back to it,
// which posts none again: its status, its fields but its cookies — set as it came — and its body, decoded. (…any
// status's, whatever its Cache-Control has a cache revalidate, but for a `no-store` or a `Vary: *`: Chrome 159 and
// Firefox 162 alike, a traversal to a response they have not an error document)
#[derive(Debug, PartialEq)]
pub(crate) struct Posted {
    pub(crate) status: u32,
    pub(crate) headers: Vec<(String, Vec<u8>)>,
    pub(crate) body: Vec<u8>,
}
impl Posted {
    // …of a response's status and header map, its body to come; none for one not to be kept.
    pub(crate) fn of(status: u32, headers: Value) -> Result<Option<Self>, Error> {
        let mut headers = header_fields(headers)?;
        let kept = Kept::policy_of(&headers, |f| kept(status, f, now())).is_some();
        headers.retain(|(name, _)| name != "set-cookie");
        Ok(kept.then_some(Posted { status, headers, body: Vec::new() }))
    }
    pub(crate) fn headers_for_ruby(&self, ruby: &Ruby) -> Result<RHash, Error> {
        let hash = ruby.hash_new_capa(self.headers.len());
        for (name, value) in &self.headers {
            hash.aset(name.as_str(), ruby.str_from_slice(value))?;
        }
        Ok(hash)
    }
}

// The fields of a response's headers, by `combine`, each name lowercased (a Rack 2 app's may be mixed-case) — a Hash,
// or the pairs a Rack 2 app may answer with.
fn header_fields(headers: Value) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    let mut add = |k: Value, v: Value| -> Result<(), Error> {
        let Some(value) = combine(v)? else { return Ok(()) };
        // (…a name's bytes lowercased as an HTTP token's are, ASCII alone — whatever else it holds kept)
        let name = String::from_utf8_lossy(&crate::fetch_rules::ruby_bytes(k.funcall("to_s", ())?)).to_ascii_lowercase();
        // (…a name given twice in two cases — a Rack 2 app's `Vary` and `vary` — its field lines combined, as an HTTP
        // response's header list combines them)
        match out.iter_mut().find(|(n, _)| *n == name) {
            Some(slot) => {
                slot.1.extend_from_slice(b", ");
                slot.1.extend_from_slice(&value);
            }
            None => out.push((name, value)),
        }
        Ok(())
    };
    match RArray::from_value(headers) {
        Some(pairs) => pairs.into_iter().try_for_each(|pair| <(Value, Value)>::try_convert(pair).and_then(|(k, v)| add(k, v)))?,
        None => RHash::try_convert(headers)?.foreach(|k: Value, v: Value| add(k, v).map(|()| magnus::r_hash::ForEach::Continue))?,
    }
    Ok(out)
}

// The wall clock, in seconds since the epoch: what an HTTP-date is read against (`http_date`).
pub(crate) fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

// What the host made of stored responses and keeps beside them, for the next document that asks: a script's or a style
// sheet's source — its text decoded, the facts of the response it came from, its bytes where the text is not them — by
// the request it answers (its destination, mode and credentials, its URL and its client's origin: whether a response is
// one its client may read is that origin's); and a downloaded font's file — its bytes decoded to an SFNT, on disk, where
// the text engine reads a face by its path — with the facts of the fetch that brought it, by its URL and the origin of
// the client it was fetched as, whose CORS check it passed (CSS Fonts 4 §4.9.1: another origin's request of it is a
// fetch of its own). Each is of the responses it was derived FROM (`Hops`) and is answered only while they are the
// store's: it has no lifetime of its own that could outlast theirs.
// (…a source's bytes — its text's and its bytes' — counted with the response it was made of, the last of its hops)
struct Source {
    text: Opaque<Value>,
    meta: Opaque<Value>,
    bytes: Opaque<Value>,
    hops: Hops,
    size: usize,
}
struct FontFile {
    path: Opaque<Value>,
    meta: Opaque<Value>,
    hops: Hops,
}
// The stored responses a fetch was answered through: each redirect's and the last one's, by its URL.
type Hops = Vec<(Vec<u8>, Arc<Stored>)>;
#[derive(Default)]
struct Derived {
    sources: HashMap<Vec<u8>, Source>,
    fonts: HashMap<Vec<u8>, FontFile>,
}

// The host's HTTP cache: the responses `rack_fetch` stored, by URL (its bytes) — a session's, kept across its resets as a
// browser profile keeps its cache, GET-only, shared by every thread that fetches (an image load, a keepalive fetch, the
// page's own) — and what was made of them (`Derived`). No Ruby
// code runs, and no Ruby object is made, while a lock of its is held, so the GC that marks what it holds (which runs on
// the thread holding the GVL) never waits on one. Where both locks are held, `derived` is taken first.
#[derive(TypedData)]
#[magnus(class = "Capybara::Simulated::Native::HttpCache", free_immediately, mark)]
pub(crate) struct HttpCache {
    entries: Mutex<HashMap<Vec<u8>, Arc<Stored>>>,
    derived: Mutex<Derived>,
    // The bytes its entries count (`Stored::size`), written with `entries` locked; the clock their uses are told by.
    // (…a font's file is on disk, no bytes of the store's)
    bytes: AtomicUsize,
    clock: AtomicU64,
    // How often its session was reset, which parts what may answer a navigation from what may not (`lookup_page`).
    resets: AtomicU64,
}

impl DataTypeFunctions for HttpCache {
    fn mark(&self, marker: &gc::Marker) {
        for stored in self.lock().values() {
            marker.mark(stored.body);
        }
        let derived = self.derived();
        for source in derived.sources.values() {
            marker.mark(source.text);
            marker.mark(source.meta);
            marker.mark(source.bytes);
        }
        for font in derived.fonts.values() {
            marker.mark(font.path);
            marker.mark(font.meta);
        }
    }
}

// One of its stored responses, as the host has it from a `lookup`: the one it was then, a later `store` of its URL
// another — a `refresh` of it this one's. (…its body marked by it too, which outlives the cache's dropping it)
#[derive(TypedData)]
#[magnus(class = "Capybara::Simulated::Native::HttpCache::Entry", free_immediately, mark)]
pub(crate) struct Entry(Arc<Stored>);

impl DataTypeFunctions for Entry {
    fn mark(&self, marker: &gc::Marker) {
        marker.mark(self.0.body);
    }
}

impl HttpCache {
    fn new() -> Self {
        HttpCache { entries: Mutex::default(), derived: Mutex::default(), bytes: AtomicUsize::new(0), clock: AtomicU64::new(0), resets: AtomicU64::new(0) }
    }
    fn lock(&self) -> MutexGuard<'_, HashMap<Vec<u8>, Arc<Stored>>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn derived(&self) -> MutexGuard<'_, Derived> {
        self.derived.lock().unwrap_or_else(PoisonError::into_inner)
    }
    // `stored` used now.
    fn touch(&self, stored: &Stored) {
        stored.used.store(self.clock.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
    }
    // `stored`'s size moved by `delta` bytes, and the store's with it where it is still the entry of `url` (`entries`
    // locked).
    fn resize(&self, entries: &HashMap<Vec<u8>, Arc<Stored>>, url: &[u8], stored: &Arc<Stored>, delta: isize) {
        stored.size.store(stored.size().wrapping_add_signed(delta), Ordering::Relaxed);
        if entries.get(url).is_some_and(|e| Arc::ptr_eq(e, stored)) {
            self.bytes.store(self.bytes.load(Ordering::Relaxed).wrapping_add_signed(delta), Ordering::Relaxed);
        }
    }
    // …a source's bytes taken off the response it was counted with, as it goes.
    fn forget_source(&self, entries: &HashMap<Vec<u8>, Arc<Stored>>, source: &Source) {
        if let Some((url, owner)) = source.hops.last() {
            self.resize(entries, url, owner, -(source.size as isize));
        }
    }
    // #lookup(url) -> its stored response, or nil: one that varies (`Entry#varies?`) the host's to ask whether it
    // answers the request (`Entry#answers?`).
    fn lookup(&self, url: RString) -> Option<Entry> {
        let url = target_uri(url);
        let stored = self.lock().get(&url).cloned()?;
        self.touch(&stored);
        Some(Entry(stored))
    }
    // #lookup_page(url) -> …for a navigation, of the page or of a frame: none stored, nor refreshed by a 304, before
    // the session's last reset, whatever asked for it then. Chrome 159 and Firefox 162 keep a fresh page across
    // Capybara's reset, and show it; here it would have what an example sees go by which ran before it, of rows rolled
    // back since. What a page loads and a script fetches stays — assets, the app's to version — but for what `session_reset` sheds.
    fn lookup_page(&self, url: RString) -> Option<Entry> {
        self.lookup(url).filter(|entry| entry.0.kept().resets == self.resets())
    }
    // #resets -> how often the session was reset: read as a request is made, and handed to `store` or `refresh` with its
    // response, which may come after a reset the request was made before.
    fn resets(&self) -> u64 {
        self.resets.load(Ordering::Relaxed)
    }
    // #session_reset: what it has is of before the session's last reset from here on — and of the rendered responses that
    // are asked for again at each use, `MAX_RENDERED_BYTES` at most.
    fn session_reset(&self) {
        self.resets.fetch_add(1, Ordering::Relaxed);
        let at = now();
        let asked_again = |stored: &Stored| {
            stored.rendered && {
                let kept = stored.kept();
                !fresh(kept.stored_at, kept.policy.max_age, kept.policy.no_cache, at)
            }
        };
        let shed = self.shed(&mut self.lock(), asked_again, MAX_RENDERED_BYTES, MAX_ENTRIES);
        if shed {
            self.prune();
        }
    }
    // The stored responses a fetch through `url_list` was answered by, where each is there and answers by its URL
    // (`derivable`) — the hops what is derived from that fetch is kept with. None where one is not: an uncacheable
    // redirect, a response with no lifetime, one varying on a field the host sends.
    fn hops(&self, url_list: RArray) -> Result<Option<Hops>, Error> {
        let urls = url_list.into_iter().map(|u| RString::try_convert(u).map(target_uri)).collect::<Result<Vec<_>, _>>()?;
        let entries = self.lock();
        let at = now();
        Ok(urls.into_iter().map(|url| entries.get(&url).filter(|stored| derivable(stored, at)).cloned().map(|stored| (url, stored))).collect())
    }
    // Whether what was derived from `hops` may still be answered: each is still the response the store has for its URL
    // — none replaced by a later fetch, dropped by a reset or a `clear`, or refused by a revalidation — and answers by
    // it. None at all is no response to answer from.
    fn live(entries: &HashMap<Vec<u8>, Arc<Stored>>, hops: &Hops, at: f64) -> bool {
        !hops.is_empty() && hops.iter().all(|(url, stored)| entries.get(url).is_some_and(|e| Arc::ptr_eq(e, stored)) && derivable(stored, at))
    }
    // #clear: every response gone, and what was made of them (a font's file itself kept: `FontFiles`).
    fn clear(&self) {
        let mut derived = self.derived();
        let mut entries = self.lock();
        entries.clear();
        self.bytes.store(0, Ordering::Relaxed);
        drop(entries);
        derived.sources.clear();
        derived.fonts.clear();
    }
    // #source(key) -> [text, meta, bytes]: the source kept for the request `key` names, while the responses it was
    // derived from are the store's and fresh — nil for none, or one whose responses are not, which is dropped.
    fn source(ruby: &Ruby, rb_self: &Self, key: RString) -> Option<(Value, Value, Value)> {
        let key = crate::fetch_rules::ruby_bytes(key);
        let mut derived = rb_self.derived();
        let source = derived.sources.get(&key)?;
        let entries = rb_self.lock();
        if Self::live(&entries, &source.hops, now()) {
            source.hops.iter().for_each(|(_, stored)| rb_self.touch(stored));
            return Some((ruby.get_inner(source.text), ruby.get_inner(source.meta), ruby.get_inner(source.bytes)));
        }
        if let Some(gone) = derived.sources.remove(&key) {
            rb_self.forget_source(&entries, &gone);
        }
        None
    }
    // #keep_source(key, text, meta, bytes, url_list) -> whether it was kept: …kept with the responses stored for
    // `url_list`, the URLs its fetch went through — not at all where one of them is not stored and fresh — its bytes
    // counted with the last of them, which may go past `MAX_BYTES` as a stored response's do. As many as the responses
    // the store keeps (`MAX_ENTRIES`), a full table starting again empty.
    fn keep_source(&self, key: RString, text: Value, meta: Value, bytes: Value, url_list: RArray) -> Result<bool, Error> {
        let key = crate::fetch_rules::ruby_bytes(key);
        let Some(hops) = self.hops(url_list)?.filter(|hops| !hops.is_empty()) else { return Ok(false) };
        let size = [text, bytes].into_iter().filter_map(RString::from_value).map(|s| s.len()).sum();
        let source = Source { text: text.into(), meta: meta.into(), bytes: bytes.into(), hops, size };
        let mut derived = self.derived();
        let mut entries = self.lock();
        if derived.sources.len() >= MAX_ENTRIES && !derived.sources.contains_key(&key) {
            derived.sources.drain().for_each(|(_, gone)| self.forget_source(&entries, &gone));
        }
        if let Some((url, owner)) = source.hops.last() {
            self.resize(&entries, url, owner, size as isize);
        }
        if let Some(gone) = derived.sources.insert(key, source) {
            self.forget_source(&entries, &gone);
        }
        if self.bytes.load(Ordering::Relaxed) > MAX_BYTES {
            self.evict(&mut entries);
            self.prune_locked(&mut derived, &entries);
        }
        Ok(true)
    }
    // #font(key) -> [path, meta]: the font file kept under `key`, as a source is kept, with the facts of the fetch that
    // brought it as one served from the cache reports them (Chrome files a cached font with a `transferSize` of 0) — nil
    // for none.
    fn font(ruby: &Ruby, rb_self: &Self, key: RString) -> Result<Option<(Value, Value)>, Error> {
        let key = crate::fetch_rules::ruby_bytes(key);
        let found = {
            let mut derived = rb_self.derived();
            let Some(font) = derived.fonts.get(&key) else { return Ok(None) };
            if !Self::live(&rb_self.lock(), &font.hops, now()) {
                derived.fonts.remove(&key);
                return Ok(None);
            }
            font.hops.iter().for_each(|(_, stored)| rb_self.touch(stored));
            (ruby.get_inner(font.path), ruby.get_inner(font.meta))
        };
        let (path, meta) = found;
        if meta.is_nil() {
            return Ok(Some((path, meta)));
        }
        let served = ruby.hash_new();
        served.aset("cached", "cache")?;
        Ok(Some((path, meta.funcall("merge", (served,))?)))
    }
    // #keep_font(key, path, meta, url_list) -> whether it was kept: the font file at `path` kept under `key` with
    // `meta`, the facts of its fetch, and the responses stored for `url_list` — as `keep_source` keeps a source.
    fn keep_font(&self, key: RString, path: RString, meta: Value, url_list: RArray) -> Result<bool, Error> {
        let key = crate::fetch_rules::ruby_bytes(key);
        let Some(hops) = self.hops(url_list)?.filter(|hops| !hops.is_empty()) else { return Ok(false) };
        let font = FontFile { path: path.as_value().into(), meta: meta.into(), hops };
        let mut derived = self.derived();
        if derived.fonts.len() >= MAX_ENTRIES && !derived.fonts.contains_key(&key) {
            derived.fonts.clear();
        }
        derived.fonts.insert(key, font);
        Ok(true)
    }
    // #store(url, status, status_text, headers, body, encoded, request, embedded, resets) -> whether it was stored: the
    // response `rack_fetch` got for `url` (`status_text` its reason phrase's bytes, nil for none), its
    // cookies not kept (they were set as it came, and a replay is no response that sets them), where its fields allow it
    // (`storable`); `encoded` its body's size on the wire, `request` the Rack env of the request it answers,
    // `embedded` whether a document of another origin asked for it (`Stored::embedded`), `resets` the session's as it
    // was made (`resets`).
    #[allow(clippy::too_many_arguments)]
    fn store(&self, url: RString, status: u32, status_text: Option<RString>, headers: Value, body: RString, encoded: Option<u64>, request: RHash, embedded: bool, resets: u64) -> Result<bool, Error> {
        let url = target_uri(url);
        let mut headers = header_fields(headers)?;
        headers.retain(|(k, _)| k != "set-cookie");
        let stored_at = now();
        let Some(policy) = Kept::policy_of(&headers, |f| storable(status, f, stored_at)) else { return Ok(false) };
        let varied = Kept::varied_of(&headers, request)?;
        let size = url.len() + body.len() + fields_size(&headers);
        if size > MAX_ENTRY_BYTES {
            return Ok(false);
        }
        let stored = Arc::new(Stored {
            status,
            status_text: status_text.map(crate::fetch_rules::ruby_bytes),
            body: RString::new_frozen(body).into(),
            encoded,
            embedded,
            rendered: is_rendered(&headers),
            kept: RwLock::new(Arc::new(Kept { headers, stored_at, resets, policy, varied })),
            size: AtomicUsize::new(size),
            used: AtomicU64::new(0),
        });
        self.touch(&stored);
        let full = {
            let mut entries = self.lock();
            let replaced = entries.insert(url, stored).map_or(0, |old| old.size());
            let bytes = self.bytes.load(Ordering::Relaxed) + size - replaced;
            self.bytes.store(bytes, Ordering::Relaxed);
            (bytes > MAX_BYTES || entries.len() > MAX_ENTRIES) && {
                self.evict(&mut entries);
                true
            }
        };
        if full {
            self.prune();
        }
        Ok(true)
    }
    // The least recently used entries dropped, where the store is past `MAX_BYTES` or `MAX_ENTRIES`.
    fn evict(&self, entries: &mut HashMap<Vec<u8>, Arc<Stored>>) {
        self.shed(entries, |_| true, MAX_BYTES, MAX_ENTRIES);
    }
    // Of the entries `of` picks, the least recently used dropped — down to three quarters of `most_bytes` and of
    // `most_entries`, where they are past either — and whether any was.
    fn shed(&self, entries: &mut HashMap<Vec<u8>, Arc<Stored>>, of: impl Fn(&Stored) -> bool, most_bytes: usize, most_entries: usize) -> bool {
        let picked = || entries.iter().filter(|(_, stored)| of(stored));
        let (mut count, mut bytes) = picked().fold((0, 0), |(count, bytes), (_, stored)| (count + 1, bytes + stored.size()));
        if bytes <= most_bytes && count <= most_entries {
            return false;
        }
        let mut by_use: Vec<(u64, Vec<u8>)> = picked().map(|(url, stored)| (stored.used.load(Ordering::Relaxed), url.clone())).collect();
        by_use.sort_unstable();
        for (_, url) in by_use {
            if bytes <= most_bytes / 4 * 3 && count <= most_entries / 4 * 3 {
                break;
            }
            if let Some(gone) = entries.remove(&url) {
                bytes -= gone.size();
                count -= 1;
                self.bytes.store(self.bytes.load(Ordering::Relaxed) - gone.size(), Ordering::Relaxed);
            }
        }
        true
    }
    // What was made of responses the store no longer has, dropped with them.
    fn prune(&self) {
        let mut derived = self.derived();
        let entries = self.lock();
        self.prune_locked(&mut derived, &entries);
    }
    fn prune_locked(&self, derived: &mut Derived, entries: &HashMap<Vec<u8>, Arc<Stored>>) {
        let held = |hops: &Hops| hops.iter().all(|(url, stored)| entries.get(url).is_some_and(|e| Arc::ptr_eq(e, stored)));
        derived.sources.retain(|_, source| {
            let kept = held(&source.hops);
            if !kept {
                self.forget_source(entries, source);
            }
            kept
        });
        derived.fonts.retain(|_, font| held(&font.hops));
    }
    // The entry stored for `url` dropped, where it is still `stored`.
    fn drop_entry(&self, url: &[u8], stored: &Arc<Stored>) {
        let mut entries = self.lock();
        if entries.get(url).is_some_and(|e| Arc::ptr_eq(e, stored)) {
            entries.remove(url);
            self.bytes.store(self.bytes.load(Ordering::Relaxed) - stored.size(), Ordering::Relaxed);
        }
    }
    // #invalidate(url, method, status, headers): the responses stored for `url`, and for what `headers` names with it
    // (`invalidated_with`), let go (`forget`) where a response of `status` and `headers` to a request of `method` for it
    // invalidates it (`invalidates`) — the next request of it the network's.
    fn invalidate(&self, url: RString, method: RString, status: u32, headers: Value) -> Result<(), Error> {
        if !invalidates(&crate::fetch_rules::ruby_bytes(method), status) {
            return Ok(());
        }
        let bytes = crate::fetch_rules::ruby_bytes(url);
        for named in invalidated_with(&String::from_utf8_lossy(&bytes), &header_fields(headers)?) {
            self.forget_uri(without_fragment(named.into_bytes()));
        }
        self.forget(url);
        Ok(())
    }
    // #forget(url): the response stored for `url` let go, and what was made of it.
    fn forget(&self, url: RString) {
        self.forget_uri(target_uri(url));
    }
    fn forget_uri(&self, url: Vec<u8>) {
        let gone = {
            let mut entries = self.lock();
            let gone = entries.remove(&url);
            if let Some(gone) = &gone {
                self.bytes.store(self.bytes.load(Ordering::Relaxed) - gone.size(), Ordering::Relaxed);
            }
            gone
        };
        if gone.is_some() {
            self.prune();
        }
    }
    // #refresh(url, entry, headers, request, resets): RFC 9111 §4.3.4 — a 304 that revalidates the response stored for
    // `url` refreshes it without replacing its body: its header fields updated with the ones the 304 carries — a rotated
    // ETag or Last-Modified what the next revalidation sends — but for those it does not update (`unrefreshed`), its
    // freshness and no-cache read again off the fields as they now are (a bare 304 keeps the stored Cache-Control, a new
    // Date shortens an Expires), and what it varies on now presented as `request`, the Rack env of the request that
    // revalidated it, presents it. Where they now forbid storing it — `no-store`, `Vary: *` — it is
    // dropped, though this request is still answered from it.
    // (…the 304's fields read before the entry is locked, so two refreshing it at once each merge into the other's — and
    // the request's, read off the fields as they stand then)
    fn refresh(&self, url: RString, entry: &Entry, headers: Value, request: RHash, resets: u64) -> Result<(), Error> {
        let url = target_uri(url);
        let fresh_fields = header_fields(headers)?;
        let (dropped, grown) = loop {
            // (…what it varies on as the merge below makes it — the 304's Vary where it carries one — read again where a
            // refresh between this and the lock changed the stored one's)
            let vary = vary_field(&fresh_fields).or_else(|| vary_field(&entry.0.kept().headers));
            let varied = presented(nominated_sent(vary.as_deref()), request)?;
            let mut kept = entry.0.kept.write().unwrap_or_else(PoisonError::into_inner);
            if vary_field(&fresh_fields).is_none() && vary_field(&kept.headers) != vary {
                continue;
            }
            let mut merged = kept.headers.clone();
            for (name, value) in &fresh_fields {
                if unrefreshed(name) {
                    continue;
                }
                match merged.iter_mut().find(|(n, _)| n == name) {
                    Some(slot) => slot.1 = value.clone(),
                    None => merged.push((name.clone(), value.clone())),
                }
            }
            let stored_at = now();
            let policy = Kept::policy_of(&merged, |f| refreshed(entry.0.status, f, stored_at));
            let dropped = policy.is_none();
            let policy = policy.unwrap_or(Policy { max_age: None, no_cache: false });
            let grown = fields_size(&merged) as isize - fields_size(&kept.headers) as isize;
            *kept = Arc::new(Kept { headers: merged, stored_at, resets, policy, varied });
            break (dropped, grown);
        };
        if dropped {
            self.drop_entry(&url, &entry.0);
        } else {
            self.resize(&self.lock(), &url, &entry.0, grown);
        }
        Ok(())
    }
}

impl Entry {
    // #status / #encoded / #body: its status, its body's size on the wire (nil, its size), its body.
    fn status(&self) -> u32 {
        self.0.status
    }
    // #status_text: the reason phrase it came with, nil for none.
    fn status_text(ruby: &Ruby, rb_self: &Self) -> Option<RString> {
        rb_self.0.status_text.as_deref().map(|bytes| ruby.str_from_slice(bytes))
    }
    fn encoded(&self) -> Option<u64> {
        self.0.encoded
    }
    fn body(ruby: &Ruby, rb_self: &Self) -> RString {
        ruby.get_inner(rb_self.0.body)
    }
    // #headers -> its header fields as they stand, a Hash of lowercase name => binary String.
    fn headers(ruby: &Ruby, rb_self: &Self) -> Result<RHash, Error> {
        let kept = rb_self.0.kept();
        let hash = ruby.hash_new_capa(kept.headers.len());
        for (name, value) in &kept.headers {
            hash.aset(name.as_str(), ruby.str_from_slice(value))?;
        }
        Ok(hash)
    }
    // #fresh?(now = the time) -> whether it is fresh then (`fresh`): `now` a Time.
    fn is_fresh(&self, args: &[Value]) -> Result<bool, Error> {
        let args = magnus::scan_args::scan_args::<(), (Option<Value>,), (), (), (), ()>(args)?;
        let at = match args.optional.0 {
            Some(time) => time.funcall::<_, _, f64>("to_f", ())?,
            None => now(),
        };
        let kept = self.0.kept();
        Ok(fresh(kept.stored_at, kept.policy.max_age, kept.policy.no_cache, at))
    }
    // #fresh_until -> when it is fresh no more, in seconds since the epoch: 0 for one every use revalidates.
    fn fresh_until(&self) -> f64 {
        let kept = self.0.kept();
        kept.policy.max_age.filter(|_| !kept.policy.no_cache).map_or(0.0, |age| kept.stored_at + age)
    }
    // #age -> how long ago it was stored, in seconds, its age as it came added (§4.2.3's `Age` field).
    fn age(&self) -> f64 {
        let kept = self.0.kept();
        let came = kept.field("age").map_or(0.0, |v| delta_seconds(String::from_utf8_lossy(v).trim()));
        (now() - kept.stored_at).max(0.0) + came
    }
    // #varies? -> whether its `Vary` nominates any field the host sends; #answers?(request) -> whether `request`, the Rack env of a request
    // about to be sent, presents them as the request it answered did (`Kept::answers`).
    fn varies(&self) -> bool {
        !self.0.kept().varied.is_empty()
    }
    fn answers(&self, request: RHash) -> Result<bool, Error> {
        self.0.kept().answers(request)
    }
    // #embedded? -> whether a document of another origin asked for it (`Stored::embedded`).
    fn embedded(&self) -> bool {
        self.0.embedded
    }
    // #no_cache? -> whether every use revalidates it.
    fn no_cache(&self) -> bool {
        self.0.kept().policy.no_cache
    }
    // #revalidation_headers -> the conditional request header fields a revalidation of it sends: its validators.
    fn revalidation_headers(ruby: &Ruby, rb_self: &Self) -> Result<RHash, Error> {
        let kept = rb_self.0.kept();
        let hash = ruby.hash_new();
        for (field, header) in [("etag", "If-None-Match"), ("last-modified", "If-Modified-Since")] {
            if let Some(v) = kept.field(field) {
                hash.aset(header, ruby.str_from_slice(v))?;
            }
        }
        Ok(hash)
    }
}

// Every font file the host made, by the digest of the bytes it was decoded from — its handle of it (which unlinks it as
// it is collected) and its path: one file for one font however often, and by whichever session, it is fetched, kept for
// the process, past every cache's `clear` — a live document may still be shaping text with it, and what bytes decode to
// cannot go stale. As many as the fonts the process met.
#[derive(TypedData)]
#[magnus(class = "Capybara::Simulated::Native::FontFiles", free_immediately, mark)]
pub(crate) struct FontFiles(Mutex<HashMap<Vec<u8>, (Opaque<Value>, Opaque<Value>)>>);

impl DataTypeFunctions for FontFiles {
    fn mark(&self, marker: &gc::Marker) {
        for (file, path) in self.lock().values() {
            marker.mark(*file);
            marker.mark(*path);
        }
    }
}

impl FontFiles {
    fn new() -> Self {
        FontFiles(Mutex::default())
    }
    fn lock(&self) -> MutexGuard<'_, HashMap<Vec<u8>, (Opaque<Value>, Opaque<Value>)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    // #[](digest) -> the path of the font file made of the bytes of that digest, or nil.
    fn get(ruby: &Ruby, rb_self: &Self, digest: RString) -> Option<Value> {
        let digest = crate::fetch_rules::ruby_bytes(digest);
        rb_self.lock().get(&digest).map(|(_, path)| ruby.get_inner(*path))
    }
    // #keep(digest, file) -> its path: `file` — the host's handle of a file it wrote, which answers `path` — kept as the
    // one made of the bytes of `digest`; the path of the one already kept for them, where there is one.
    fn keep(ruby: &Ruby, rb_self: &Self, digest: RString, file: Value) -> Result<Value, Error> {
        let digest = crate::fetch_rules::ruby_bytes(digest);
        let path: Value = RString::new_frozen(file.funcall("path", ())?).as_value();
        let mut files = rb_self.lock();
        let (_, kept) = files.entry(digest).or_insert((file.into(), path.into()));
        Ok(ruby.get_inner(*kept))
    }
}

// A window's memory cache: what its last `DOCUMENTS` documents fetched, each a memo of its own by its token — the page's,
// a frame's, an auxiliary window's (the bridge's `loadDocument` asks for one as it begins: handles.js `docToken`), so a
// page's survives the frames it builds while it loads — one fetch per request per document, whatever the response's
// freshness says (the cascade fetches a `<link>`'s sheet and its load task asks again; a response with no cache headers,
// every asset of a Rails app in test, crossed Rack twice per page). What it keeps is the host's — `[text, meta, bytes]`
// — by the host's key of the request (its destination, its mode, its credentials, its URL).
const DOCUMENTS: usize = 16;
#[derive(TypedData)]
#[magnus(class = "Capybara::Simulated::Native::DocumentMemos", free_immediately, mark)]
pub(crate) struct DocumentMemos(Mutex<Memos>);
#[derive(Default)]
struct Memos {
    last: u64,
    documents: VecDeque<Document>,
}
// A document's memo, and the fetches of its requests under way: each request's key, the slot of the fetch made for it
// (the host's number: Browser#script_fetch_start), which another request of the same key takes its answer from — one
// fetch, as the module map's entry being fetched is one, whoever asks next — until it lands (`landed`).
struct Document {
    token: u64,
    memo: HashMap<Vec<u8>, Opaque<Value>>,
    flights: HashMap<Vec<u8>, i64>,
}

impl DataTypeFunctions for DocumentMemos {
    fn mark(&self, marker: &gc::Marker) {
        for document in &self.lock().documents {
            document.memo.values().for_each(|kept| marker.mark(*kept));
        }
    }
}

impl Memos {
    fn document(&mut self, token: u64) -> Option<&mut Document> {
        self.documents.iter_mut().find(|d| d.token == token)
    }
    fn start(&mut self) -> u64 {
        while self.documents.len() >= DOCUMENTS {
            self.documents.pop_front();
        }
        self.last += 1;
        self.documents.push_back(Document { token: self.last, memo: HashMap::new(), flights: HashMap::new() });
        self.last
    }
    fn flight(&mut self, document: u64, key: &[u8]) -> Option<i64> {
        self.document(document).and_then(|d| d.flights.get(key).copied())
    }
    fn fly(&mut self, document: u64, key: Vec<u8>, slot: i64) {
        if let Some(d) = self.document(document) {
            d.flights.insert(key, slot);
        }
    }
    fn landed(&mut self, document: u64, key: &[u8], slot: i64) {
        if let Some(d) = self.document(document) {
            if d.flights.get(key) == Some(&slot) {
                d.flights.remove(key);
            }
        }
    }
}

impl DocumentMemos {
    fn new() -> Self {
        DocumentMemos(Mutex::default())
    }
    fn lock(&self) -> MutexGuard<'_, Memos> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    // #start -> the token of a document that starts loading, a memo of its own begun — the oldest let go of past
    // `DOCUMENTS`, the fetches it had under way with it.
    fn start(&self) -> u64 {
        self.lock().start()
    }
    // #[](document, key) -> what document `document`'s memo keeps for request `key`: nil for nothing, false where the memo
    // itself is let go of (an asker then neither kept by it nor joined to a fetch of its document's).
    fn get(ruby: &Ruby, rb_self: &Self, document: u64, key: RString) -> Value {
        let key = crate::fetch_rules::ruby_bytes(key);
        let mut memos = rb_self.lock();
        match memos.document(document) {
            None => ruby.qfalse().as_value(),
            Some(d) => d.memo.get(&key).map_or_else(|| ruby.qnil().as_value(), |kept| ruby.get_inner(*kept)),
        }
    }
    // #keep(document, key, answer) — `answer` kept for request `key` by document `document`'s memo, while it is kept.
    fn keep(&self, document: u64, key: RString, answer: Value) {
        let key = crate::fetch_rules::ruby_bytes(key);
        if let Some(d) = self.lock().document(document) {
            d.memo.insert(key, answer.into());
        }
    }
    // #forget(document, key) — document `document`'s memo keeps nothing for request `key` any more.
    fn forget(&self, document: u64, key: RString) {
        let key = crate::fetch_rules::ruby_bytes(key);
        if let Some(d) = self.lock().document(document) {
            d.memo.remove(&key);
        }
    }
    // DocumentMemos.key(dest, mode, credentials, url) -> the key of a request of `url` a memo keeps its answer by: its
    // destination — a preload of one `as` is no other's response, HTML's map of preloaded resources — and a CORS
    // request's mode and credentials mode, which its response was checked by (none for a no-cors one, `mode` nil).
    fn key(dest: Option<String>, mode: Option<String>, credentials: String, url: String) -> String {
        let dest = dest.unwrap_or_default();
        match mode {
            Some(mode) => format!("{dest} {mode} {credentials} {url}"),
            None => format!("{dest} {url}"),
        }
    }
    // #flight(document, key) -> the slot of the fetch under way of document `document`'s request `key`, nil for none.
    fn flight(&self, document: u64, key: RString) -> Option<i64> {
        self.lock().flight(document, &crate::fetch_rules::ruby_bytes(key))
    }
    // #fly(document, key, slot) — the fetch of slot `slot` made for document `document`'s request `key`, under way.
    fn fly(&self, document: u64, key: RString, slot: i64) {
        self.lock().fly(document, crate::fetch_rules::ruby_bytes(key), slot);
    }
    // #landed(document, key, slot) — …landed, or let go of unanswered: none under way of the key from then on, what it
    // answered the memo's (another slot's of the key since, which `slot` is not, left as it is).
    fn landed(&self, document: u64, key: RString, slot: i64) {
        self.lock().landed(document, &crate::fetch_rules::ruby_bytes(key), slot);
    }
    // #clear_flights — every fetch under way let go of (a session's reset: no slot left to land them).
    fn clear_flights(&self) {
        self.lock().documents.iter_mut().for_each(|d| d.flights.clear());
    }
}

pub(crate) fn define(native: magnus::RModule, ruby: &Ruby) -> Result<(), Error> {
    use magnus::{function, method, Module, Object};
    native.define_module_function("combined_field", function!(combined_field_for_ruby, 1))?;
    native.define_module_function("http_no_store", function!(no_store_for_ruby, 1))?;
    native.define_module_function("http_fresh", function!(fresh_for_ruby, 2))?;
    let memos = native.define_class("DocumentMemos", ruby.class_object())?;
    memos.define_singleton_method("new", function!(DocumentMemos::new, 0))?;
    memos.define_singleton_method("key", function!(DocumentMemos::key, 4))?;
    memos.define_method("start", method!(DocumentMemos::start, 0))?;
    memos.define_method("[]", method!(DocumentMemos::get, 2))?;
    memos.define_method("keep", method!(DocumentMemos::keep, 3))?;
    memos.define_method("forget", method!(DocumentMemos::forget, 2))?;
    memos.define_method("flight", method!(DocumentMemos::flight, 2))?;
    memos.define_method("fly", method!(DocumentMemos::fly, 3))?;
    memos.define_method("landed", method!(DocumentMemos::landed, 3))?;
    memos.define_method("clear_flights", method!(DocumentMemos::clear_flights, 0))?;
    let class = native.define_class("HttpCache", ruby.class_object())?;
    class.define_singleton_method("new", function!(HttpCache::new, 0))?;
    class.define_method("lookup", method!(HttpCache::lookup, 1))?;
    class.define_method("lookup_page", method!(HttpCache::lookup_page, 1))?;
    class.define_method("resets", method!(HttpCache::resets, 0))?;
    class.define_method("session_reset", method!(HttpCache::session_reset, 0))?;
    class.define_method("clear", method!(HttpCache::clear, 0))?;
    class.define_method("source", method!(HttpCache::source, 1))?;
    class.define_method("keep_source", method!(HttpCache::keep_source, 5))?;
    class.define_method("font", method!(HttpCache::font, 1))?;
    class.define_method("keep_font", method!(HttpCache::keep_font, 4))?;
    class.define_method("store", method!(HttpCache::store, 9))?;
    class.define_method("invalidate", method!(HttpCache::invalidate, 4))?;
    class.define_method("forget", method!(HttpCache::forget, 1))?;
    class.define_method("refresh", method!(HttpCache::refresh, 5))?;
    let font_files = native.define_class("FontFiles", ruby.class_object())?;
    font_files.define_singleton_method("new", function!(FontFiles::new, 0))?;
    font_files.define_method("[]", method!(FontFiles::get, 1))?;
    font_files.define_method("keep", method!(FontFiles::keep, 2))?;
    let entry = class.define_class("Entry", ruby.class_object())?;
    entry.define_method("varies?", method!(Entry::varies, 0))?;
    entry.define_method("answers?", method!(Entry::answers, 1))?;
    entry.define_method("embedded?", method!(Entry::embedded, 0))?;
    entry.define_method("status", method!(Entry::status, 0))?;
    entry.define_method("status_text", method!(Entry::status_text, 0))?;
    entry.define_method("encoded", method!(Entry::encoded, 0))?;
    entry.define_method("body", method!(Entry::body, 0))?;
    entry.define_method("headers", method!(Entry::headers, 0))?;
    entry.define_method("fresh?", method!(Entry::is_fresh, -1))?;
    entry.define_method("fresh_until", method!(Entry::fresh_until, 0))?;
    entry.define_method("age", method!(Entry::age, 0))?;
    entry.define_method("no_cache?", method!(Entry::no_cache, 0))?;
    entry.define_method("revalidation_headers", method!(Entry::revalidation_headers, 0))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_keys_a_memo_by_its_destination_and_a_cors_one_by_its_modes_too() {
        assert_eq!(DocumentMemos::key(Some("script".into()), None, "same-origin".into(), "http://a.test/a.js".into()), "script http://a.test/a.js");
        assert_eq!(DocumentMemos::key(Some("script".into()), Some("cors".into()), "omit".into(), "http://a.test/a.js".into()), "script cors omit http://a.test/a.js");
        assert_eq!(DocumentMemos::key(None, None, "same-origin".into(), "http://a.test/a".into()), " http://a.test/a");
    }

    #[test]
    fn a_fetch_under_way_is_its_documents_until_it_lands_or_the_document_goes() {
        let mut memos = Memos::default();
        let page = memos.start();
        let frame = memos.start();
        memos.fly(page, b"script a".to_vec(), 7);
        assert_eq!(memos.flight(page, b"script a"), Some(7));
        assert_eq!(memos.flight(frame, b"script a"), None);
        // (…another slot's landing of the key leaves it; its own lets it go)
        memos.landed(page, b"script a", 8);
        assert_eq!(memos.flight(page, b"script a"), Some(7));
        memos.landed(page, b"script a", 7);
        assert_eq!(memos.flight(page, b"script a"), None);
        // (…and a document let go of past the last DOCUMENTS, with what it had under way)
        memos.fly(page, b"script b".to_vec(), 9);
        for _ in 0..DOCUMENTS - 1 {
            memos.start();
        }
        assert_eq!(memos.flight(page, b"script b"), None);
        assert_eq!(memos.flight(frame, b"script a"), None);
    }

    // (…2026-10-29, a "now" for the dates read against it)
    const NOW: f64 = 1_793_232_000.0;

    #[test]
    fn an_http_date_is_any_of_its_three_forms() {
        assert_eq!(http_date("Sun, 06 Nov 1994 08:49:37 GMT", NOW), Some(784_111_777.0));
        assert_eq!(http_date("Sunday, 06-Nov-94 08:49:37 GMT", NOW), Some(784_111_777.0));
        assert_eq!(http_date("Sun Nov  6 08:49:37 1994", NOW), Some(784_111_777.0));
        // (…read robustly: the zone and month in any case, a one-digit day, the weekday unread)
        assert_eq!(http_date("sun, 6 nov 1994 08:49:37 gmt", NOW), Some(784_111_777.0));
        assert_eq!(http_date("0", NOW), None);
        assert_eq!(http_date("Sun, 06 Nov 1994 25:49:37 GMT", NOW), None);
        assert_eq!(http_date("Sun, 06 Nov 1994 +8:49:37 GMT", NOW), None);
        // (…a year of four digits alone: one too great to hold no date, not a wrapped one)
        assert_eq!(http_date("Sun Nov  6 08:49:37 -99999999999999999", NOW), None);
        assert_eq!(http_date("Sun, 06 Nov 99999 08:49:37 GMT", NOW), None);
    }

    #[test]
    fn a_two_digit_year_is_the_latest_not_more_than_fifty_years_ahead() {
        let year = |date: &str| http_date(&format!("Thursday, {date} 00:00:00 GMT"), NOW).map(|t| civil_from_days((t / 86_400.0) as i64).0);
        assert_eq!(year("01-Jan-26"), Some(2026));
        assert_eq!(year("01-Jan-76"), Some(2076));
        assert_eq!(year("01-Jan-77"), Some(1977));
        assert_eq!(year("01-Jan-70"), Some(2070));
        // (…the timestamp measured, not its year: the last day of the fiftieth year ahead is past the limit)
        assert_eq!(year("29-Oct-76"), Some(2076));
        assert_eq!(year("30-Oct-76"), Some(1976));
        assert_eq!(year("31-Dec-76"), Some(1976));
    }

    #[test]
    fn a_directive_is_read_off_the_list_outside_its_quoted_strings() {
        assert!(directives(Some("no-cache, No-Store")).no_store);
        assert!(!directives(Some(r#"no-cache="a, no-store", max-age=5"#)).no_store);
        assert_eq!(directives(Some(r#"private="x\", no-store", max-age=5"#)).max_age, Some(5.0));
    }

    #[test]
    fn a_partial_response_is_not_stored() {
        let f = Fields { cache_control: Some("max-age=60"), ..Default::default() };
        assert_eq!(storable(206, &f, 1_000_000.0), None);
        assert!(storable(200, &f, 1_000_000.0).is_some());
    }

    #[test]
    fn a_response_pragma_no_cache_is_revalidated_at_every_use() {
        let now = 1_000_000.0;
        let f = |pragma| Fields { cache_control: Some("max-age=60"), pragma: Some(pragma), ..Default::default() };
        assert_eq!(storable(200, &f("no-cache"), now), Some(Policy { max_age: Some(60.0), no_cache: true }));
        assert_eq!(storable(200, &f("foo, No-Cache"), now), Some(Policy { max_age: Some(60.0), no_cache: true }));
        assert_eq!(storable(200, &f("foo"), now), Some(Policy { max_age: Some(60.0), no_cache: false }));
        let immutable = Fields { cache_control: Some("max-age=60, immutable"), pragma: Some("no-cache"), ..Default::default() };
        assert_eq!(storable(200, &immutable, now), Some(Policy { max_age: Some(60.0), no_cache: false }));
        assert_eq!(storable(200, &f(r#"foo="no-cache""#), now), Some(Policy { max_age: Some(60.0), no_cache: false }));
        // (…and what a 304 makes of a stored one, by the fields as they then are)
        assert_eq!(refreshed(200, &f("no-cache"), now), Some(Policy { max_age: Some(60.0), no_cache: true }));
    }

    #[test]
    fn an_unsafe_request_answered_without_error_invalidates() {
        for method in ["POST", "PUT", "PATCH", "DELETE", "get", "FOO"] {
            assert!(invalidates(method.as_bytes(), 200), "{method}");
        }
        for method in ["GET", "HEAD", "OPTIONS", "TRACE"] {
            assert!(!invalidates(method.as_bytes(), 200), "{method}");
        }
        assert!(invalidates(b"POST", 204) && invalidates(b"POST", 303) && invalidates(b"POST", 399));
        assert!(!invalidates(b"POST", 199) && !invalidates(b"POST", 400) && !invalidates(b"POST", 404) && !invalidates(b"POST", 500));
    }

    #[test]
    fn what_its_response_names_of_its_origin_is_invalidated_with_it() {
        let headers = [("location", "/posts/1#x"), ("content-location", "2"), ("x-location", "/no")].map(|(k, v)| (k.to_owned(), v.as_bytes().to_vec()));
        assert_eq!(invalidated_with("http://app/posts/new", &headers), ["http://app/posts/1#x", "http://app/posts/2"]);
        assert!(invalidated_with("http://app/posts", &[("location".to_owned(), b"http://other/posts".to_vec())]).is_empty());
    }

    #[test]
    fn a_response_is_stored_as_its_fields_allow() {
        let now = 1_000_000.0;
        let f = |cc| Fields { cache_control: Some(cc), ..Default::default() };
        assert_eq!(storable(200, &f("public, max-age=60, immutable"), now), Some(Policy { max_age: Some(60.0), no_cache: false }));
        assert_eq!(storable(200, &f("no-store, max-age=60"), now), None);
        assert_eq!(storable(200, &f("private, max-age=60"), now), Some(Policy { max_age: Some(60.0), no_cache: false }));
        // (…of any final status, with explicit freshness; one not cacheable by default by nothing else)
        for status in [201, 299, 400, 500, 599] {
            assert!(storable(status, &f("max-age=60"), now).is_some_and(|p| p.max_age == Some(60.0)), "{status}");
            assert_eq!(storable(status, &Fields { etag: Some("\"e\""), last_modified: Some("Sun, 06 Nov 1960 08:49:37 GMT"), ..Default::default() }, now), None);
        }
        assert_eq!(storable(304, &f("max-age=60"), now), None);
        // (…the first max-age read, a quoted one too; an ill-formed one stale; s-maxage none of a browser's)
        assert_eq!(storable(200, &f("max-age=60, max-age=5"), now).unwrap().max_age, Some(60.0));
        assert_eq!(storable(200, &f("max-age=\"30\""), now).unwrap().max_age, Some(30.0));
        assert_eq!(storable(200, &Fields { cache_control: Some("max-age=x"), etag: Some("\"e\""), ..Default::default() }, now).unwrap().max_age, Some(0.0));
        assert_eq!(storable(200, &f("s-maxage=60"), now), None);
        // (…a Vary of named fields, which a request is matched by; one of `*`, which matches none; nothing to go on)
        assert!(storable(200, &Fields { vary: Some("Accept-Encoding"), ..f("max-age=1") }, now).is_some());
        assert!(storable(200, &Fields { vary: Some("Origin, Cookie"), ..f("max-age=1") }, now).is_some());
        assert_eq!(storable(200, &Fields { vary: Some("Origin, *"), ..f("max-age=1") }, now), None);
        assert_eq!(storable(200, &Fields::default(), now), None);
    }

    #[test]
    fn its_lifetime_is_less_its_age() {
        let now = http_date("Sun, 06 Nov 1994 08:49:37 GMT", NOW).unwrap();
        let lifetime = |f: Fields<'_>| storable(200, &f, now).and_then(|p| p.max_age);
        assert_eq!(lifetime(Fields { cache_control: Some("max-age=60"), age: Some("10"), ..Default::default() }), Some(50.0));
        assert_eq!(lifetime(Fields { cache_control: Some("max-age=60"), date: Some("Sun, 06 Nov 1994 08:49:07 GMT"), ..Default::default() }), Some(30.0));
        // (…Expires less Date; an invalid one in the past)
        let expires = Fields { expires: Some("Sun, 06 Nov 1994 08:50:37 GMT"), date: Some("Sun, 06 Nov 1994 08:49:37 GMT"), ..Default::default() };
        assert_eq!(lifetime(expires), Some(60.0));
        assert_eq!(lifetime(Fields { expires: Some("0"), etag: Some("\"e\""), ..Default::default() }), Some(0.0));
        // (…heuristic: a tenth of the time since Last-Modified, at most a day; none for a temporary redirect)
        let modified = Fields { last_modified: Some("Sun, 06 Nov 1994 07:49:37 GMT"), ..Default::default() };
        assert_eq!(lifetime(modified), Some(360.0));
        let old = Fields { last_modified: Some("Sun, 06 Nov 1980 07:49:37 GMT"), ..Default::default() };
        assert_eq!(lifetime(old), Some(HEURISTIC_CAP));
        let redirect = Fields { last_modified: Some("Sun, 06 Nov 1994 07:49:37 GMT"), ..Default::default() };
        assert_eq!(storable(307, &redirect, now).map(|p| p.max_age), Some(None));
    }

    #[test]
    fn a_refreshed_response_keeps_what_its_fields_now_allow() {
        let now = 1_000_000.0;
        // (…no cacheable status or validator asked of it; no-cache kept; forbidden now, dropped)
        let no_cache = Fields { cache_control: Some("no-cache"), ..Default::default() };
        assert_eq!(refreshed(201, &no_cache, now), Some(Policy { max_age: None, no_cache: true }));
        assert_eq!(refreshed(200, &Fields { cache_control: Some("no-store"), ..Default::default() }, now), None);
        // (…an empty Vary varies on nothing; an Expires with no Date against the clock, at most 2^31 seconds)
        assert!(storable(200, &Fields { vary: Some(""), cache_control: Some("max-age=1"), ..Default::default() }, now).is_some());
        let until = |e, now| storable(200, &Fields { expires: Some(e), ..Default::default() }, now).and_then(|p| p.max_age);
        assert_eq!(until("Thu, 01 Jan 1970 00:16:50 GMT", 1000.0), Some(10.0));
        assert_eq!(until("Thu, 01 Jan 1970 00:16:50 GMT", 2000.0), Some(0.0));
        assert_eq!(until("Fri, 31 Dec 9999 23:59:59 GMT", 1000.0), Some(DELTA_SECONDS_MAX));
        // (…a heuristic lifetime from Date where there is one, else from the clock)
        let dated = Fields { last_modified: Some("Thu, 01 Jan 1970 00:00:00 GMT"), date: Some("Thu, 01 Jan 1970 00:16:40 GMT"), ..Default::default() };
        assert_eq!(storable(200, &dated, 1000.0).and_then(|p| p.max_age), Some(100.0));
        let undated = Fields { last_modified: Some("Thu, 01 Jan 1970 00:00:00 GMT"), ..Default::default() };
        assert_eq!(storable(200, &undated, 2000.0).and_then(|p| p.max_age), Some(200.0));
    }

    #[test]
    fn a_stored_response_is_fresh_within_its_lifetime() {
        assert!(fresh(100.0, Some(60.0), false, 159.0));
        assert!(!fresh(100.0, Some(60.0), false, 160.0));
        assert!(!fresh(100.0, Some(60.0), true, 101.0));
        assert!(!fresh(100.0, Some(0.0), false, 100.0));
        assert!(!fresh(100.0, None, false, 100.0));
        assert!(unrefreshed("content-length") && !unrefreshed("etag"));
    }

    #[test]
    fn a_request_may_have_a_fresh_response_validated() {
        let taken = |name: &str, value: &str, age| taken_as_is(&[(name, value)], age);
        assert!(taken_as_is::<&str, &str>(&[], 9.0) && taken("Accept", "no-cache", 9.0));
        assert!(!taken("cache-control", "max-age=0", 0.0) && !taken("Cache-Control", "No-Cache", 0.0));
        assert_eq!([4.0, 5.0].map(|age| taken("Cache-Control", "max-age=5", age)), [true, false]);
        assert!(taken("Cache-Control", "only-if-cached", 9.0) && taken("Cache-Control", "no-store", 9.0));
        assert!(!taken("Pragma", "no-cache", 0.0));
        assert!(taken_as_is(&[("Pragma", "no-cache"), ("Cache-Control", "max-age=60")], 9.0));
    }
}

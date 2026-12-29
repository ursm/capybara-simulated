// The fields of a navigation's response a navigation reads (navigation_fetch.rs `response`) and the document it makes
// is made with (`Native.document_response`, document_init.rs), read off the host's header map in one pass: a Rack app's
// — its names in any case (a Rack 2 app's may be mixed-case), a value a String or, Rack 3's form, an Array of fields;
// several fields of a name a Rack 2 app joins with newlines — or a service worker's response's, its fields combined
// already.

use magnus::{prelude::*, r_hash::ForEach, Error, RArray, RHash, RString, Ruby, Value};

use crate::fetch_rules::ruby_bytes;
use crate::http_cache::combine;
// (…a header value as script reads it: each byte the code point it is)
use crate::isomorphic::decode as isomorphic_decode;

#[derive(Clone, Debug, Default)]
pub(crate) struct ResponseFields {
    // The first Location header's fields as they came, distinct — none for no header (an empty Array too).
    pub(crate) locations: Vec<Vec<u8>>,
    pub(crate) referrer_policy: Option<&'static str>,
    pub(crate) content_disposition: Option<Vec<u8>>,
    pub(crate) coop: Option<String>,
    pub(crate) coep: Option<String>,
    // The CSP list its Content-Security-Policy and Content-Security-Policy-Report-Only headers deliver (csp.rs
    // `header_list`).
    pub(crate) csp: Option<String>,
    pub(crate) x_frame_options: Option<String>,
    pub(crate) content_type: Option<String>,
    // The Refresh header's fields joined by ", ", as Fetch's "get a header" combines them — each as it came.
    pub(crate) refresh: Option<String>,
    // The Link header's fields, combined (link_header.rs).
    pub(crate) link: Option<String>,
    // The first Set-Cookie header's set-cookie-strings as they came: Rack 3's Array of them, Rack 2's one String of them
    // joined by newlines — none for an empty one.
    pub(crate) set_cookie: Vec<Vec<u8>>,
    // Whether the Origin-Agent-Cluster header asks for an origin-keyed agent cluster (HTML "create and initialize a
    // Document object"): its fields, combined, a structured field Item whose value is the Boolean true, `?1`
    // (structured_field.rs `is_true`).
    pub(crate) origin_agent_cluster: bool,
    // Its Last-Modified time, in milliseconds since the epoch (`last_modified`): none for no header, or one that is no
    // HTTP-date.
    pub(crate) last_modified: Option<f64>,
    // The one language its Content-Language header names (language.rs `language_of_header`): none for no header, or
    // one naming none or more than one.
    pub(crate) language: Option<String>,
    // The Reporting-Endpoints header's fields, combined (reporting.rs).
    pub(crate) reporting_endpoints: Option<String>,
    // What a navigation's timing reads of it (navigation_timing.rs): its Timing-Allow-Origin, Content-Encoding and
    // Server-Timing fields, each combined.
    pub(crate) timing_allow_origin: Option<String>,
    pub(crate) content_encoding: Option<String>,
    pub(crate) server_timing: Option<String>,
    // The status of the response a document is made of, where the host says it (`document_response`).
    pub(crate) status: Option<u32>,
}

// A Last-Modified header's time (HTML "initialize the document object": the document's last modified time is the one
// its response's header gives), in milliseconds since the epoch: its first field a date — none for anything else, the
// document's time then the current one (`document.lastModified`). HTML says nothing of how the header is read; Chrome
// 158 and Firefox 162 agree (measured 2026-12-10) on reading it more widely than RFC 9110's HTTP-date (http_cache.rs
// `http_date`, its three forms), as §5.6.7 asks a recipient to: the weekday optional and unread, the day and the hour
// one digit or two, an hour past 23 the next day's, a zone `GMT` / `UT` / `UTC` / `Z`, a numeric one (`+0100`,
// `GMT+0100`) or a North American one (`PST`), none at all GMT — the first of two combined fields, a date of its own
// holding a comma. (Chrome reads an ISO 8601 one too, Firefox doesn't: neither does this.)
pub(crate) fn last_modified(value: &str) -> Option<f64> {
    let now = crate::http_cache::now();
    let ends = value.match_indices(',').map(|(i, _)| i).chain([value.len()]);
    ends.filter_map(|end| lenient_date(&value[..end], now)).next().map(|secs| secs * 1000.0)
}
// …a date so read, in seconds since the epoch, a two-digit year the most recent with them not more than 50 years past
// `now` (RFC 9110 §5.6.7's rule for RFC 850's).
fn lenient_date(value: &str, now: f64) -> Option<f64> {
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
    const ZONES: [(&str, i64); 12] = [
        ("gmt", 0),
        ("ut", 0),
        ("utc", 0),
        ("z", 0),
        ("est", -5),
        ("edt", -4),
        ("cst", -6),
        ("cdt", -5),
        ("mst", -7),
        ("mdt", -6),
        ("pst", -8),
        ("pdt", -7)
    ];
    let number = |s: &str, n: std::ops::RangeInclusive<usize>| (n.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<i64>().ok()).flatten();
    // (…its letters ASCII before its first three are sliced off: a byte past 0x7F is a character of two, `Ã©` for `é`)
    let month = |s: &str| (s.len() >= 3 && s.bytes().all(|b| b.is_ascii_alphabetic())).then(|| MONTHS.iter().position(|m| s[..3].eq_ignore_ascii_case(m))).flatten().map(|i| i as i64 + 1);
    let (mut day, mut mon, mut year, mut clock, mut zone) = (None, None, None, None, None);
    for token in value.split(|c: char| c.is_ascii_whitespace() || c == ',').filter(|t| !t.is_empty()) {
        let lower = token.to_ascii_lowercase();
        if let Some(m) = month(token).filter(|_| mon.is_none()) {
            mon = Some(m);
        } else if DAYS.iter().any(|d| lower.starts_with(d) && lower.bytes().all(|b| b.is_ascii_alphabetic())) {
            // (…a weekday, unread)
        } else if token.contains(':') {
            let mut it = token.split(':').map(|n| number(n, 1..=2));
            let (h, m, s) = (it.next()??, it.next()??, it.next().unwrap_or(Some(0))?);
            if it.next().is_some() || m > 59 || s > 60 || clock.is_some() {
                return None;
            }
            clock = Some(h * 3600 + m * 60 + s);
        } else if let Some((_, hours)) = ZONES.iter().find(|(z, _)| *z == lower) {
            zone = Some(hours * 3600);
        } else if let Some(at) = token.find(['+', '-']).filter(|&at| zone.is_none() && ["", "gmt", "ut", "utc"].contains(&&lower[..at])) {
            // (…a numeric zone, a `GMT` / `UT` / `UTC` before it or none: `+0100`, `GMT+0100`)
            let hhmm = number(&token[at + 1..], 4..=4)?;
            let offset = (hhmm / 100) * 3600 + (hhmm % 100) * 60;
            zone = Some(if token[at..].starts_with('-') { -offset } else { offset });
        } else if token.contains('-') {
            // (…RFC 850's day-month-year)
            let mut it = token.split('-');
            let (d, m, y) = (it.next()?, it.next()?, it.next()?);
            if it.next().is_some() || day.is_some() {
                return None;
            }
            (day, mon, year) = (Some(number(d, 1..=2)?), Some(month(m)?), Some(number(y, 2..=4)?));
        } else if let Some(n) = number(token, 1..=4) {
            if day.is_none() && token.len() <= 2 {
                day = Some(n);
            } else if year.is_none() {
                year = Some(n);
            } else {
                return None;
            }
        } else {
            return None;
        }
    }
    let (day, mon, year, clock) = (day?, mon?, year?, clock?);
    if !(1..=31).contains(&day) {
        return None;
    }
    let year = if year < 100 {
        let this_year = crate::civil::civil_from_days((now / 86_400.0).floor() as i64).0;
        let year = this_year - this_year.rem_euclid(100) + year;
        if year > this_year + 50 { year - 100 } else { year }
    } else {
        year
    };
    Some((crate::civil::days_from_civil(year, mon, day) * 86_400 + clock - zone.unwrap_or(0)) as f64)
}


// A Rack 2 value's fields: its String split at newlines as Ruby's `String#split` splits it — the empty fields it ends in
// dropped.
fn lines(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = bytes.split(|&b| b == b'\n').map(<[u8]>::to_vec).collect();
    while out.last().is_some_and(Vec::is_empty) {
        out.pop();
    }
    out
}

// …and Location's fields as a navigation reads them: Rack 3's Array of them, or Rack 2's one String of them joined by
// newlines — an empty one a field all the same — each as it came, distinct.
fn location_fields(value: Value) -> Result<Vec<Vec<u8>>, Error> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    let mut add = |field: Vec<u8>| {
        if !out.contains(&field) {
            out.push(field);
        }
    };
    match RArray::from_value(value) {
        Some(list) => {
            for field in list {
                add(ruby_bytes(field.funcall::<_, _, RString>("to_s", ())?));
            }
        }
        None => {
            let bytes = ruby_bytes(value.funcall::<_, _, RString>("to_s", ())?);
            if bytes.is_empty() {
                add(bytes);
            } else {
                lines(&bytes).into_iter().for_each(add);
            }
        }
    }
    Ok(out)
}

// …and Set-Cookie's, each set-cookie-string as it came.
fn set_cookie_lines(value: Value) -> Result<Vec<Vec<u8>>, Error> {
    if value.is_nil() {
        return Ok(Vec::new());
    }
    Ok(match RArray::from_value(value) {
        Some(list) => list.into_iter().map(|line| line.funcall::<_, _, RString>("to_s", ()).map(ruby_bytes)).collect::<Result<_, _>>()?,
        None => {
            let bytes = ruby_bytes(value.funcall::<_, _, RString>("to_s", ())?);
            lines(&bytes)
        }
    })
}

// A header map of `headers`: a Hash as it is, else — anything whose `to_a` gives [name, value] pairs: a Rack 2 app's
// Array of them, a service worker's response's header list — a new Hash of them, a name given more than once a new Array
// of all its fields, as Rack 3 gives them (a value that is an Array of fields itself spread into it, never changed): so a
// header list's two Location, Set-Cookie or Content-Security-Policy fields stay two, end to end.
pub(crate) fn header_map(ruby: &Ruby, headers: Value) -> Result<RHash, Error> {
    if let Some(hash) = RHash::from_value(headers) {
        return Ok(hash);
    }
    // (…a name's fields grouped by the name ASCII-lowercased, as header names compare (Fetch "header list"), under the
    // first spelling it came in — every lookup of the host's is ASCII case-insensitive)
    let mut names: Vec<(Vec<u8>, Value, Vec<Value>)> = Vec::new();
    for pair in headers.funcall::<_, _, RArray>("to_a", ())? {
        let pair = RArray::try_convert(pair)?;
        let (k, v): (Value, Value) = (pair.entry(0)?, pair.entry(1)?);
        let fields: Vec<Value> = RArray::from_value(v).map_or_else(|| vec![v], |list| list.into_iter().collect());
        let key = ruby_bytes(k.funcall("to_s", ())?).to_ascii_lowercase();
        match names.iter_mut().find(|(name, ..)| *name == key) {
            Some((.., seen)) => seen.extend(fields),
            None => names.push((key, k, fields)),
        }
    }
    let hash = ruby.hash_new();
    for (_, k, fields) in names {
        match fields.as_slice() {
            [one] => hash.aset(k, *one)?,
            _ => hash.aset(k, ruby.ary_from_iter(fields))?,
        }
    }
    Ok(hash)
}
// Native.header_map(headers) -> `header_map`'s, nil for nil.
pub(crate) fn header_map_for_ruby(ruby: &Ruby, headers: Option<Value>) -> Result<Option<RHash>, Error> {
    headers.map(|h| header_map(ruby, h)).transpose()
}

impl ResponseFields {
    // (…`headers` a Hash, or anything else whose `to_a` gives [name, value] pairs: a Rack 2 app's Array of them, a
    // service worker's response's header list)
    pub(crate) fn read(headers: Option<Value>) -> Result<Self, Error> {
        let mut out = ResponseFields::default();
        let Some(headers) = headers else { return Ok(out) };
        let headers = header_map(&Ruby::get_with(headers), headers)?;
        let (mut location, mut policy, mut disposition, mut coop, mut coep, mut content_type, mut refresh, mut cookie) = (false, false, false, false, false, false, false, false);
        let (mut origin_agent_cluster, mut last_modified, mut language, mut x_frame_options, mut reporting) = (false, false, false, false, false);
        let (mut csp, mut csp_report): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
        headers.foreach(|k: Value, v: Value| {
            let name = ruby_bytes(k.funcall("to_s", ())?);
            let is = |n: &str| name.eq_ignore_ascii_case(n.as_bytes());
            let text = |v: Value| -> Result<Option<String>, Error> { Ok(combine(v)?.map(|b| isomorphic_decode(&b))) };
            // (…the first header of a name, as the host's `header_field` reads one — but every Content-Security-Policy)
            if is("location") && !location {
                location = true;
                if !v.is_nil() {
                    out.locations = location_fields(v)?;
                }
            } else if is("referrer-policy") && !policy {
                policy = true;
                out.referrer_policy = text(v)?.as_deref().and_then(crate::url_ops::policy_of_header);
            } else if is("content-disposition") && !disposition {
                disposition = true;
                out.content_disposition = combine(v)?;
            } else if is("cross-origin-opener-policy") && !coop {
                coop = true;
                out.coop = text(v)?;
            } else if is("cross-origin-embedder-policy") && !coep {
                coep = true;
                out.coep = text(v)?;
            } else if is("content-type") && !content_type {
                content_type = true;
                out.content_type = text(v)?;
            } else if is("refresh") && !refresh {
                refresh = true;
                if !v.is_nil() {
                    let bytes = match RArray::from_value(v) {
                        Some(list) => list.into_iter().map(|f| f.funcall::<_, _, RString>("to_s", ()).map(ruby_bytes)).collect::<Result<Vec<_>, _>>()?.join(&b", "[..]),
                        None => ruby_bytes(v.funcall("to_s", ())?),
                    };
                    // (…as the app gave it, a UTF-8 one's text: a URL in it is parsed as the document's)
                    out.refresh = Some(String::from_utf8(bytes).unwrap_or_else(|e| isomorphic_decode(e.as_bytes())));
                }
            } else if is("link") && out.link.is_none() {
                out.link = text(v)?;
            } else if is("origin-agent-cluster") && !origin_agent_cluster {
                origin_agent_cluster = true;
                out.origin_agent_cluster = text(v)?.is_some_and(|value| crate::structured_field::is_true(&value));
            } else if is("last-modified") && !last_modified {
                last_modified = true;
                out.last_modified = text(v)?.as_deref().and_then(self::last_modified);
            } else if is("content-language") && !language {
                language = true;
                out.language = text(v)?.as_deref().and_then(crate::language::language_of_header);
            } else if is("set-cookie") && !cookie {
                cookie = true;
                out.set_cookie = set_cookie_lines(v)?;
            } else if is("x-frame-options") && !x_frame_options {
                x_frame_options = true;
                out.x_frame_options = text(v)?;
            } else if is("reporting-endpoints") && !reporting {
                reporting = true;
                out.reporting_endpoints = text(v)?;
            } else if is("timing-allow-origin") && out.timing_allow_origin.is_none() {
                out.timing_allow_origin = text(v)?;
            } else if is("content-encoding") && out.content_encoding.is_none() {
                out.content_encoding = text(v)?;
            } else if is("server-timing") && out.server_timing.is_none() {
                out.server_timing = text(v)?;
            } else if is("content-security-policy") {
                csp.extend(text(v)?);
            } else if is("content-security-policy-report-only") {
                csp_report.extend(text(v)?);
            }
            Ok(ForEach::Continue)
        })?;
        out.csp = crate::csp::header_list(&csp, &csp_report);
        Ok(out)
    }

    // …the fields a document is made of — its type, its policy container's CSP list and referrer policy, its Refresh, its Link,
    // whether it asks for an origin-keyed agent cluster, its last modified time, its language — of a response whose headers `header` reads by name, each its
    // combined value: the one parse of them `read` makes too, for a frame's build that holds its response as a script
    // value (frame_response.rs) rather than the host's map.
    pub(crate) fn of_document(mut header: impl FnMut(&str) -> Option<String>) -> Self {
        ResponseFields {
            csp: crate::csp::header_list(&Vec::from_iter(header("content-security-policy")), &Vec::from_iter(header("content-security-policy-report-only"))),
            referrer_policy: header("referrer-policy").as_deref().and_then(crate::url_ops::policy_of_header),
            refresh: header("refresh"),
            link: header("link"),
            origin_agent_cluster: header("origin-agent-cluster").is_some_and(|v| crate::structured_field::is_true(&v)),
            content_type: header("content-type").filter(|s| !s.is_empty()),
            last_modified: header("last-modified").as_deref().and_then(last_modified),
            language: header("content-language").as_deref().and_then(crate::language::language_of_header),
            reporting_endpoints: header("reporting-endpoints"),
            ..ResponseFields::default()
        }
    }

    // A navigation's redirect, where `status` is a redirect status: its Location fields — more than one a network error
    // as the redirect is followed (fetch_chain.rs `follow`: "extract header list values"; Chrome's
    // ERR_RESPONSE_HEADERS_MULTIPLE_LOCATION) — none where it has none or one empty one, the response then made a
    // document as it is (an empty Location parses back to the URL it came from).
    pub(crate) fn redirect_locations(&self, status: u32) -> Option<&[Vec<u8>]> {
        if !crate::fetch_rules::redirect_status(status) {
            return None;
        }
        match self.locations.as_slice() {
            [] => None,
            [one] if one.is_empty() => None,
            all => Some(all),
        }
    }

    // Whether the response downloads: its Content-Disposition says so (downloads.rs `is_download`), or its Content-Type is
    // of no document (mime.rs `load`) — where that needs no body (`sniffs`).
    pub(crate) fn downloads(&self) -> bool {
        self.content_disposition.as_deref().is_some_and(crate::downloads::is_download) || self.unsupported()
    }
    // …its Content-Type of no document.
    pub(crate) fn unsupported(&self) -> bool {
        self.loads(crate::mime::Load::Download)
    }
    // …whether it is a PDF viewer's inline content (mime.rs `Load::Inline`).
    pub(crate) fn inline(&self) -> bool {
        self.loads(crate::mime::Load::Inline)
    }
    fn loads(&self, what: crate::mime::Load) -> bool {
        let ct = self.content_type.as_deref();
        !crate::mime::needs_body(ct) && crate::mime::load(ct, b"") == what
    }
    // …whether it does — and the type of the document it makes — is for its body to say: MIME Sniffing's computed
    // MIME type of one of no type to go by, or of an Apache-bug `text/plain` (mime.rs `needs_body`).
    pub(crate) fn sniffs(&self) -> bool {
        crate::mime::needs_body(self.content_type.as_deref())
    }

    // Whether it may not be the document of a frame, its URL `url`, whose ancestors' origins are `ancestors` (its
    // container's document's first; None or `null` one not known or opaque): its frame-ancestors directives say so (csp.rs
    // `ancestors_blocked`), or, where none is enforced, its X-Frame-Options (HTML §7.7 "check a navigation response's
    // adherence to X-Frame-Options").
    // (…`sameorigin` asked of the response's URL's origin, where HTML names its document's, which is opaque in a frame
    // sandboxed without `allow-same-origin`: Chrome 159 and Firefox 162 both show the page there, measured 2026-12-22)
    pub(crate) fn refuses_ancestors(&self, url: &str, ancestors: &[Option<String>]) -> bool {
        if let Some(blocked) = self.csp.as_deref().and_then(|list| crate::csp::ancestors_blocked(list, url, ancestors)) {
            return blocked;
        }
        let Some(options) = &self.x_frame_options else { return false };
        let mut options: Vec<String> = crate::headers::decode_split(options).iter().map(|v| v.to_ascii_lowercase()).collect();
        options.sort_unstable();
        options.dedup();
        match options.as_slice() {
            [one] if one == "deny" => true,
            [one] if one == "sameorigin" => {
                let origin = crate::referrer::http_origin(url);
                ancestors.iter().any(|ancestor| *ancestor != origin)
            }
            [_] | [] => false,
            several => several.iter().any(|v| matches!(v.as_str(), "deny" | "allowall" | "sameorigin")),
        }
    }

    // The opener policy of the document it would make at `url` (coop.rs `obtain`), of the secure context that URL is or is not.
    pub(crate) fn opener_policy(&self, url: &str, stand_in: bool) -> crate::coop::Value {
        crate::coop::obtain(self.coop.as_deref(), self.coep.as_deref(), crate::url_ops::secure_top_level(url, stand_in))
    }
}

// Native.document_response(status, headers) -> [Content-Type, Content-Security-Policy, referrer policy, Refresh, origin-keyed,
// Cross-Origin-Opener-Policy, Cross-Origin-Embedder-Policy, Last-Modified time, Content-Language, Reporting-Endpoints, status, Link]: the
// fields of a response of status `status` and header map `headers` (nil none) the document it makes is made of (HTML "create and initialize a Document
// object": its MIME type and charset, its policy container's CSP list and referrer policy, its declarative refresh,
// whether it asks for an origin-keyed agent cluster, its last modified time; "obtain an opener policy"; "the language of
// a node": its language from the higher-level protocol; its reporting endpoints; "process link headers") — nil each it has none of — as the
// engine's decision of that reads them, in the isolate
// (document_init.rs `documentInit`'s `response`).
pub(crate) fn document_response(ruby: &Ruby, status: Option<u32>, headers: Option<Value>) -> Result<RArray, Error> {
    let fields = ResponseFields::read(headers)?;
    let out = ruby.ary_new_capa(12);
    out.push(fields.content_type.filter(|t| !t.is_empty()))?;
    out.push(fields.csp)?;
    out.push(fields.referrer_policy)?;
    out.push(fields.refresh)?;
    out.push(fields.origin_agent_cluster)?;
    out.push(fields.coop)?;
    out.push(fields.coep)?;
    out.push(fields.last_modified)?;
    out.push(fields.language)?;
    out.push(fields.reporting_endpoints)?;
    out.push(status)?;
    out.push(fields.link)?;
    Ok(out)
}

// Native.location_fields(headers) -> a response's distinct Location fields as they came (`ResponseFields::locations`) —
// none for no header; more than one a network error as a redirect is followed (fetch_chain.rs `follow`).
pub(crate) fn location_fields_for_ruby(ruby: &Ruby, headers: Option<Value>) -> Result<RArray, Error> {
    let out = ruby.ary_new();
    for field in ResponseFields::read(headers)?.locations {
        out.push(field_text(ruby, &field))?;
    }
    Ok(out)
}
// Native.redirect_locations(status, headers) -> the Location fields a navigation follows a response of status `status`
// to (`ResponseFields::redirect_locations`), nil where it follows none.
pub(crate) fn redirect_locations_for_ruby(ruby: &Ruby, status: u32, headers: Option<Value>) -> Result<Option<RArray>, Error> {
    let fields = ResponseFields::read(headers)?;
    let Some(locations) = fields.redirect_locations(status) else { return Ok(None) };
    let out = ruby.ary_new();
    for field in locations {
        out.push(field_text(ruby, field))?;
    }
    Ok(Some(out))
}
// (…a field as the host's Strings have it: a UTF-8 one where its bytes are UTF-8 — a binary String crosses into V8 as
// bytes, not text — else its bytes as they came, a binary String, which the URL parser percent-encodes byte by byte as a
// redirect is followed (Chrome: `/x\xFF` → `/x%FF`); a host that hands such a field to script decodes it first)
pub(crate) fn field_text(ruby: &Ruby, field: &[u8]) -> RString {
    std::str::from_utf8(field).map_or_else(|_| ruby.str_from_slice(field), |s| ruby.str_new(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_last_modified_time_is_its_first_fields_date_as_browsers_read_it() {
        let time = Some(784_111_777_000.0);
        assert_eq!(last_modified("Sun, 06 Nov 1994 08:49:37 GMT"), time);
        assert_eq!(last_modified("Sunday, 06-Nov-94 08:49:37 GMT"), time);
        assert_eq!(last_modified("Sun Nov  6 08:49:37 1994"), time);
        // (…of two combined, the first — whose own comma is no field's end)
        assert_eq!(last_modified("Sun, 06 Nov 1994 08:49:37 GMT, Mon, 07 Nov 1994 08:49:37 GMT"), time);
        assert_eq!(last_modified("Sun Nov  6 08:49:37 1994, garbage"), time);
        // (…read as Chrome and Firefox read it: a numeric or a named zone, none at all, no weekday, one-digit fields, an
        // hour past 23)
        assert_eq!(last_modified("Sun, 06 Nov 1994 09:49:37 +0100"), time);
        assert_eq!(last_modified("Sun, 06 Nov 1994 09:49:37 GMT+0100"), time);
        assert_eq!(last_modified("Sun, 06 Nov 1994 07:49:37 UTC-0100"), time);
        assert_eq!(last_modified("Sun, 06 Nov 1994 00:49:37 PST"), time);
        assert_eq!(last_modified("06 Nov 1994 08:49:37"), time);
        assert_eq!(last_modified("sun, 6 nov 1994 8:49:37 gmt"), time);
        assert_eq!(last_modified("Sat, 05 Nov 1994 32:49:37 GMT"), time);
        assert_eq!(last_modified("Sunday, 06-Nov-49 08:49:37 GMT").map(|t| t > 2_000_000_000_000.0), Some(true));
        // (…none for anything else: a first field no date, an ISO 8601 one — Firefox's — no clock, no year)
        assert_eq!(last_modified("garbage, Sun, 06 Nov 1994 08:49:37 GMT"), None);
        assert_eq!(last_modified("1994-11-06T08:49:37Z"), None);
        assert_eq!(last_modified("Sun, 06 Nov 1994"), None);
        assert_eq!(last_modified("Sun, 06 Nov 08:49:37 GMT"), None);
        assert_eq!(last_modified("yesterday"), None);
        assert_eq!(last_modified(""), None);
        // (…nor a token of characters past ASCII, its third byte inside one: none, not a panic)
        assert_eq!(last_modified("\u{e9}\u{e9}"), None);
        assert_eq!(last_modified("\u{c3}\u{a9}\u{c3}\u{a9}"), None);
        assert_eq!(last_modified("06-\u{e9}\u{e9}-94 08:49:37"), None);
    }
}

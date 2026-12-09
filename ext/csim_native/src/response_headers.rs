// The fields of a navigation's response a navigation reads (navigation_fetch.rs `response`) and the document it makes is
// made with (`Native.document_response`, document_init.rs), read off the host's header map in one pass: a Rack app's — its names in any case
// (a Rack 2 app's may be mixed-case), a value a String or, Rack 3's form, an Array of fields; several fields of a name a
// Rack 2 app joins with newlines — or a service worker's response's, its fields combined already.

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
    // Every Content-Security-Policy header's value, joined by ",": as script reads the policy.
    pub(crate) csp: Option<String>,
    pub(crate) content_type: Option<String>,
    // The Refresh header's fields joined by ", ", as Fetch's "get a header" combines them — each as it came.
    pub(crate) refresh: Option<String>,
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
}

// A Last-Modified header's time (HTML "initialize the document object": the document's last modified time is the one
// its response's header gives), in milliseconds since the epoch: its first field an HTTP-date (RFC 9110 §5.6.7,
// http_cache.rs `http_date`) — the one Chrome and Firefox read of two, a date of its own holding a comma — none for
// anything else, the document's time then the current one (`document.lastModified`).
pub(crate) fn last_modified(value: &str) -> Option<f64> {
    let now = crate::http_cache::now();
    let ends = value.match_indices(',').map(|(i, _)| i).chain([value.len()]);
    ends.filter_map(|end| crate::http_cache::http_date(&value[..end], now)).next().map(|secs| secs * 1000.0)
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
        let (mut origin_agent_cluster, mut last_modified) = (false, false);
        let mut csp: Vec<String> = Vec::new();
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
            } else if is("origin-agent-cluster") && !origin_agent_cluster {
                origin_agent_cluster = true;
                out.origin_agent_cluster = text(v)?.is_some_and(|value| crate::structured_field::is_true(&value));
            } else if is("last-modified") && !last_modified {
                last_modified = true;
                out.last_modified = text(v)?.as_deref().and_then(self::last_modified);
            } else if is("set-cookie") && !cookie {
                cookie = true;
                out.set_cookie = set_cookie_lines(v)?;
            } else if is("content-security-policy") {
                if let Some(value) = text(v)? {
                    csp.push(value);
                }
            }
            Ok(ForEach::Continue)
        })?;
        out.csp = (!csp.is_empty()).then(|| csp.join(","));
        Ok(out)
    }

    // …the fields a document is made of — its type, its policy container's CSP list and referrer policy, its Refresh,
    // whether it asks for an origin-keyed agent cluster — of a response whose headers `header` reads by name, each its
    // combined value: the one parse of them `read` makes too, for a frame's build that holds its response as a script
    // value (frame_response.rs) rather than the host's map.
    pub(crate) fn of_document(mut header: impl FnMut(&str) -> Option<String>) -> Self {
        ResponseFields {
            csp: header("content-security-policy").filter(|s| !s.is_empty()),
            referrer_policy: header("referrer-policy").as_deref().and_then(crate::url_ops::policy_of_header),
            refresh: header("refresh"),
            origin_agent_cluster: header("origin-agent-cluster").is_some_and(|v| crate::structured_field::is_true(&v)),
            content_type: header("content-type").filter(|s| !s.is_empty()),
            last_modified: header("last-modified").as_deref().and_then(last_modified),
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
        self.content_disposition.as_deref().is_some_and(crate::downloads::is_download) || self.loads(crate::mime::Load::Download)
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

    // The opener policy of the document it would make at `url` (coop.rs `obtain`), of the secure context that URL is or is not.
    pub(crate) fn opener_policy(&self, url: &str, stand_in: bool) -> crate::coop::Value {
        crate::coop::obtain(self.coop.as_deref(), self.coep.as_deref(), crate::url_ops::secure_top_level(url, stand_in))
    }
}

// Native.document_response(headers) -> [Content-Type, Content-Security-Policy, referrer policy, Refresh, origin-keyed,
// Cross-Origin-Opener-Policy, Cross-Origin-Embedder-Policy, Last-Modified time]: the fields of a response of header map `headers` (nil none)
// the document it makes is made of (HTML "create and initialize a Document object": its MIME type and charset, its policy
// container's CSP list and referrer policy, its declarative refresh, whether it asks for an origin-keyed agent cluster,
// its last modified time; "obtain an opener policy") — nil each it has none of — as the engine's decision of that reads them, in the isolate
// (document_init.rs `documentInit`'s `response`).
pub(crate) fn document_response(ruby: &Ruby, headers: Option<Value>) -> Result<RArray, Error> {
    let fields = ResponseFields::read(headers)?;
    let out = ruby.ary_new_capa(8);
    out.push(fields.content_type.filter(|t| !t.is_empty()))?;
    out.push(fields.csp)?;
    out.push(fields.referrer_policy)?;
    out.push(fields.refresh)?;
    out.push(fields.origin_agent_cluster)?;
    out.push(fields.coop)?;
    out.push(fields.coep)?;
    out.push(fields.last_modified)?;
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
    fn a_last_modified_time_is_its_first_fields_http_date() {
        let time = Some(784_111_777_000.0);
        assert_eq!(last_modified("Sun, 06 Nov 1994 08:49:37 GMT"), time);
        assert_eq!(last_modified("Sunday, 06-Nov-94 08:49:37 GMT"), time);
        assert_eq!(last_modified("Sun Nov  6 08:49:37 1994"), time);
        // (…of two combined, the first — whose own comma is no field's end)
        assert_eq!(last_modified("Sun, 06 Nov 1994 08:49:37 GMT, Mon, 07 Nov 1994 08:49:37 GMT"), time);
        assert_eq!(last_modified("Sun Nov  6 08:49:37 1994, garbage"), time);
        // (…none for anything else: a first field no HTTP-date, a zone other than GMT, a time of no clock)
        assert_eq!(last_modified("garbage, Sun, 06 Nov 1994 08:49:37 GMT"), None);
        assert_eq!(last_modified("Sun, 06 Nov 1994 08:49:37 +0100"), None);
        assert_eq!(last_modified("1994-11-06T08:49:37Z"), None);
        assert_eq!(last_modified(""), None);
    }
}

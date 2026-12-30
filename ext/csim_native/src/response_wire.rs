// A response as the host hands it to the realm that asked for it (browser.rb `rack_fetch`): what the network or the
// HTTP cache answered — a status, a header map, the body's bytes, already filtered for its response type — shaped into
// the record the bindings make a Response, an XMLHttpRequest's or a resource's load of (response-wire.js, fetch.js,
// xhr.js). Its header list as script reads it (each value's fields combined, each byte the code point it is: Fetch's
// header list, isomorphic-decoded); its status message; its body as text — UTF-8 decoded, a byte-order mark followed
// (Encoding's "decode") where its Content-Type is a text one — beside its bytes where the text is not them; and the
// figures its Resource Timing entry reports. A header value holding a NUL is no HTTP message a server can put on the
// wire: the response is a network error.

use magnus::{encoding::EncodingCapable, prelude::*, r_hash::ForEach, Error, RArray, RHash, RString, Ruby, Value};

use crate::fetch_rules::ruby_bytes;
use crate::http_cache::combine;
use crate::isomorphic::decode as isomorphic_decode;

// The reason phrase an HTTP/1.1 server gives a status code (RFC 9110 §15, IANA's HTTP Status Code Registry): what the
// status message of an in-process app's response is — Rack's has a status and no status line, so the host answers as
// the server in front of it would. A response that came with a status line of its own has that line's reason (`Shape::status_text`).
const REASON_PHRASES: [(i64, &str); 60] = [
    (100, "Continue"),
    (101, "Switching Protocols"),
    (102, "Processing"),
    (103, "Early Hints"),
    (200, "OK"),
    (201, "Created"),
    (202, "Accepted"),
    (203, "Non-Authoritative Information"),
    (204, "No Content"),
    (205, "Reset Content"),
    (206, "Partial Content"),
    (207, "Multi-Status"),
    (208, "Already Reported"),
    (226, "IM Used"),
    (300, "Multiple Choices"),
    (301, "Moved Permanently"),
    (302, "Found"),
    (303, "See Other"),
    (304, "Not Modified"),
    (305, "Use Proxy"),
    (307, "Temporary Redirect"),
    (308, "Permanent Redirect"),
    (400, "Bad Request"),
    (401, "Unauthorized"),
    (402, "Payment Required"),
    (403, "Forbidden"),
    (404, "Not Found"),
    (405, "Method Not Allowed"),
    (406, "Not Acceptable"),
    (407, "Proxy Authentication Required"),
    (408, "Request Timeout"),
    (409, "Conflict"),
    (410, "Gone"),
    (411, "Length Required"),
    (412, "Precondition Failed"),
    (413, "Content Too Large"),
    (414, "URI Too Long"),
    (415, "Unsupported Media Type"),
    (416, "Range Not Satisfiable"),
    (417, "Expectation Failed"),
    (421, "Misdirected Request"),
    (422, "Unprocessable Content"),
    (423, "Locked"),
    (424, "Failed Dependency"),
    (425, "Too Early"),
    (426, "Upgrade Required"),
    (428, "Precondition Required"),
    (429, "Too Many Requests"),
    (431, "Request Header Fields Too Large"),
    (451, "Unavailable For Legal Reasons"),
    (500, "Internal Server Error"),
    (501, "Not Implemented"),
    (502, "Bad Gateway"),
    (503, "Service Unavailable"),
    (504, "Gateway Timeout"),
    (505, "HTTP Version Not Supported"),
    (506, "Variant Also Negotiates"),
    (507, "Insufficient Storage"),
    (508, "Loop Detected"),
    (511, "Network Authentication Required"),
];
// The status message of a response of `status` that carried the reason phrase `own` (none where it carried no status
// line at all). An empty one says the response came with none: HTTP/2 and HTTP/3 have no reason phrase (RFC 9113
// §8.3.1), so their status message is the empty string.
fn status_message(status: i64, own: Option<String>) -> String {
    own.unwrap_or_else(|| REASON_PHRASES.iter().find(|(code, _)| *code == status).map_or("", |(_, phrase)| phrase).to_owned())
}

// The Content-Types whose pure-ASCII bytes ARE the UTF-8 `body` text that ships to the realm, so the bytes are left off
// beside it — the dominant app JSON / HTML traffic. Anything else (images, octet-stream, a non-ASCII text body) carries
// its bytes; the bindings fall back to the text where they are absent.
const TEXT_TYPES: [&str; 6] = ["text/", "application/json", "application/javascript", "application/ecmascript", "application/xml", "image/svg+xml"];
fn text_type(content_type: &str) -> bool {
    let lower = content_type.to_ascii_lowercase();
    TEXT_TYPES.iter().any(|prefix| lower.starts_with(prefix))
}

// A text body's text: UTF-8 with its invalid sequences replaced — after a UTF-8 byte-order mark, which is removed; a
// UTF-16 one's code units in the order its mark gives (a UTF-32LE mark, FF FE 00 00, read as UTF-16LE's, as browsers
// read it: UTF-32 is no encoding of theirs), a malformed unit replaced. One mark is consumed; any further ones are
// ordinary U+FEFF characters of the text.
fn decoded(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest),
        [0xFF, 0xFE, rest @ ..] => encoding_rs::UTF_16LE.decode_without_bom_handling(rest).0,
        [0xFE, 0xFF, rest @ ..] => encoding_rs::UTF_16BE.decode_without_bom_handling(rest).0,
        _ => String::from_utf8_lossy(bytes),
    }
}

// What a response is shaped with beside its status, headers, body and URL.
#[derive(Default)]
struct Shape {
    // Its response type (Fetch §2.2.6): `basic`, `cors`, `opaque`, `opaqueredirect`.
    kind: Option<String>,
    redirected: bool,
    // A null-body status's, a HEAD's: its body null.
    body_null: bool,
    // A body the wire cut short: what came, and then a network error as the page reads it.
    body_cut_short: bool,
    // A host-side consumer of the bytes' (an image's, a font's, which decodes them and never shows them to script): its
    // bytes alone, no text made of them.
    body_raw: bool,
    // How the HTTP cache served it: `cache` (fresh: nothing crossed the wire) or `validated` (after a 304) — none where
    // the network did.
    cached: Option<String>,
    // The body's size on the wire, before a Content-Encoding was undone: its own size where none was.
    encoded: Option<u64>,
    // The response's headers unfiltered, where the ones script sees were filtered: what its Resource Timing checks read
    // (a cross-origin fetch exposes only the CORS-safelisted headers to script, and none of these is one).
    raw_headers: Option<Value>,
    // The reason phrase of its status line, where it came with one — read off a wire by the host (its HTTP client, a
    // hijacked response's reader), kept by the HTTP cache with the response, or what a test server says its status
    // line would read (browser.rb `REASON_PHRASE_ENV`) — its bytes, which script reads isomorphic-decoded, as a header's
    // value. A NUL in it fails the response, as one in a header does.
    status_text: Option<Vec<u8>>,
}

impl Shape {
    fn read(ruby: &Ruby, options: RHash) -> Result<Shape, Error> {
        let get = |name: &str| options.get(ruby.to_symbol(name));
        let flag = |name: &str| get(name).is_some_and(|v| v.to_bool());
        let text = |name: &str| get(name).filter(|v| !v.is_nil()).map(|v| v.funcall::<_, _, String>("to_s", ())).transpose();
        Ok(Shape {
            kind: text("type")?,
            redirected: flag("redirected"),
            body_null: flag("body_null"),
            body_cut_short: flag("body_cut_short"),
            body_raw: flag("body_raw"),
            cached: text("cached")?,
            encoded: get("encoded").filter(|v| !v.is_nil()).map(u64::try_convert).transpose()?,
            raw_headers: get("raw_headers").filter(|v| !v.is_nil()),
            status_text: get("status_text").filter(|v| !v.is_nil()).map(|v| v.funcall::<_, _, RString>("to_s", ()).map(ruby_bytes)).transpose()?,
        })
    }
}

// A header value as script reads it: its fields combined, each byte the code point it is (Native.header_text, the
// host's reading too).
pub(crate) fn header_text(value: Value) -> Result<String, Error> {
    Ok(combine(value)?.map_or_else(String::new, |bytes| isomorphic_decode(&bytes)))
}

// Capybara::Simulated::Native.response_wire(status, headers, body, url, options) -> the record (see the top of the
// file), or nil for a network error — `headers` a Hash or a list of pairs (response_headers.rs `header_map`), `options`
// what `Shape` reads, by name.
pub(crate) fn response_wire(ruby: &Ruby, status: i64, headers: Value, body: RString, url: Value, options: RHash) -> Result<Option<RHash>, Error> {
    shaped(ruby, status, headers, body, url, Shape::read(ruby, options)?)
}
fn shaped(ruby: &Ruby, status: i64, headers: Value, body: RString, url: Value, shape: Shape) -> Result<Option<RHash>, Error> {
    let headers = crate::response_headers::header_map(ruby, headers)?;
    let out = ruby.hash_new();
    let (mut content_type, mut network_error) = (None, shape.status_text.as_deref().is_some_and(|reason| reason.contains(&0)));
    let shown = ruby.hash_new();
    headers.foreach(|name: Value, value: Value| {
        let name: RString = name.funcall("to_s", ())?;
        let text = header_text(value)?;
        network_error |= text.contains('\0');
        let bytes = ruby_bytes(name);
        if bytes.eq_ignore_ascii_case(b"content-type") && content_type.is_none() {
            content_type = Some(text.clone());
        }
        shown.aset(name, text)?;
        Ok(ForEach::Continue)
    })?;
    if network_error {
        return Ok(None);
    }
    // SAFETY: `body` is on this stack, so the collector neither frees nor moves it, and nothing below writes to it.
    let bytes = unsafe { body.as_slice() };
    out.aset("bytes", bytes.len())?;
    out.aset("encoded", shape.encoded.unwrap_or(bytes.len() as u64))?;
    out.aset("cached", shape.cached)?;
    if shape.body_cut_short {
        out.aset("body_error", true)?;
    }
    let timing = match shape.raw_headers {
        Some(raw) => crate::response_headers::header_map(ruby, raw)?,
        None => headers,
    };
    timing.foreach(|name: Value, value: Value| {
        let name = ruby_bytes(name.funcall("to_s", ())?).to_ascii_lowercase();
        let field = match name.as_slice() {
            b"timing-allow-origin" => "tao",
            b"server-timing" => "serverTiming",
            b"content-encoding" => "contentEncoding",
            b"referrer-policy" => "referrerPolicy",
            _ => return Ok(ForEach::Continue),
        };
        out.aset(field, header_text(value)?)?;
        Ok(ForEach::Continue)
    })?;
    out.aset("status", status)?;
    out.aset("headers", shown)?;
    out.aset("url", url)?;
    out.aset("redirected", shape.redirected)?;
    out.aset("type", shape.kind.as_deref().unwrap_or("basic"))?;
    if shape.body_raw {
        out.aset("statusText", "")?;
        out.aset("body", "")?;
        out.aset("body_raw", tagged(body, ruby.ascii8bit_encindex())?)?;
        return Ok(Some(out));
    }
    let is_text = content_type.as_deref().is_some_and(text_type);
    out.aset("statusText", status_message(status, shape.status_text.map(|reason| isomorphic_decode(&reason))))?;
    let ascii = bytes.is_ascii();
    out.aset("body", body_text(ruby, body, bytes, ascii, is_text)?)?;
    if shape.body_null {
        out.aset("body_null", true)?;
    }
    // The bytes go beside the text UNLESS the response is pure-ASCII text. ASCII decodes identically under every
    // encoding — so the text is already right, and it round-trips byte-for-byte as an ArrayBuffer or a Blob. Any other
    // body needs the bytes: a non-UTF-8 charset's or an XML-prolog / `<meta charset>`-sniffed encoding's text, or
    // multibyte UTF-8 read as bytes — the client decodes them with the final encoding.
    if !(is_text && ascii) {
        out.aset("body_bytes", tagged(body, ruby.ascii8bit_encindex())?)?;
    }
    Ok(Some(out))
}
// …its text (`decoded` for a text type, UTF-8 for any other): `body` itself, UTF-8-tagged, where its bytes already are
// that text — ASCII (`ascii`), or valid UTF-8 with no byte-order mark — its buffer shared, not copied; a decoded copy
// where they are not.
fn body_text(ruby: &Ruby, body: RString, bytes: &[u8], ascii: bool, is_text: bool) -> Result<RString, Error> {
    let marked = is_text && matches!(bytes, [0xEF, 0xBB, 0xBF, ..] | [0xFF, 0xFE, ..] | [0xFE, 0xFF, ..]);
    if !marked && (ascii || std::str::from_utf8(bytes).is_ok()) {
        return tagged(body, ruby.utf8_encindex());
    }
    Ok(ruby.str_new(&if is_text { decoded(bytes) } else { String::from_utf8_lossy(bytes) }))
}
// A string of `body`'s bytes in the encoding `index`, its buffer shared with `body`'s.
fn tagged(body: RString, index: magnus::encoding::Index) -> Result<RString, Error> {
    let shared = RString::new_shared(body);
    shared.enc_associate(index)?;
    Ok(shared)
}

// A filtered response that shows script nothing (Fetch §2.2.6: status 0, an empty header list, a null body) of type
// `kind`, at `url` — what the fields its consumers read past the filter are added to, those its Resource Timing entry is
// made of `raw_headers` the first.
fn hidden(ruby: &Ruby, kind: &str, url: Value, encoded: Option<u64>, raw_headers: Option<Value>) -> Result<RHash, Error> {
    let shape = Shape { kind: Some(kind.to_owned()), body_null: true, encoded, raw_headers, ..Shape::default() };
    let out = shaped(ruby, 0, ruby.hash_new().as_value(), ruby.str_new(""), url, shape)?;
    Ok(out.expect("a response of no headers is no network error"))
}
// The response's Content-Type as script would read it, empty for none.
fn header_named(headers: RHash, wanted: &[u8]) -> Result<String, Error> {
    let mut found = None;
    headers.foreach(|name: Value, value: Value| {
        if found.is_none() && ruby_bytes(name.funcall("to_s", ())?).eq_ignore_ascii_case(wanted) {
            found = Some(header_text(value)?);
        }
        Ok(ForEach::Continue)
    })?;
    Ok(found.unwrap_or_default())
}

// Capybara::Simulated::Native.opaque_response_wire(status, headers, body, url, encoded, host_reads) -> an OPAQUE filtered
// response's record (a no-cors cross-origin one's: Fetch "opaque filtered response" — status 0, no headers, a null body,
// an empty URL). Its bytes are still needed to RENDER what it backs — a cross-origin `<img>` displays, merely tainting a
// canvas — so they ride a private field the load's own steps read, never a public body accessor (`opaque_render`), on
// every opaque response: a fetch has no say in who consumes it (a service worker's own no-cors `fetch()` does not know
// its response ends up an image's). With them the status and MIME type it hides, for a consumer that checks them — a
// worker's imported script's — its `X-Content-Type-Options`, which Fetch's `nosniff` check reads of the response an opaque
// one hides (a style sheet's, a classic script's), and the URL its redirects led to, which a service worker's client's
// Content Security Policy checks (csp.rs `blocks_response`) — and, for a host-side consumer of the bytes (`host_reads`: a
// download's, which saves them), its headers.
pub(crate) fn opaque_response_wire(ruby: &Ruby, status: i64, headers: Value, body: RString, url: Value, encoded: u64, host_reads: bool) -> Result<Option<RHash>, Error> {
    let headers = crate::response_headers::header_map(ruby, headers)?;
    let mut network_error = false;
    let shown = ruby.hash_new();
    headers.foreach(|name: Value, value: Value| {
        let text = header_text(value)?;
        network_error |= text.contains('\0');
        if host_reads {
            shown.aset(name.funcall::<_, _, RString>("to_s", ())?, text)?;
        }
        Ok(ForEach::Continue)
    })?;
    if network_error {
        return Ok(None);
    }
    let out = hidden(ruby, "opaque", ruby.str_new("").as_value(), Some(encoded), Some(headers.as_value()))?;
    if body.len() > 0 {
        // SAFETY: copied at once, before anything could run Ruby code.
        out.aset("opaque_render", ruby.str_from_slice(unsafe { body.as_slice() }))?;
    }
    out.aset("render_status", status)?;
    out.aset("render_ct", header_named(headers, b"content-type")?)?;
    out.aset("render_nosniff", header_named(headers, b"x-content-type-options")?)?;
    out.aset("render_url", url)?;
    if host_reads {
        out.aset("render_headers", shown)?;
    }
    Ok(Some(out))
}

// Capybara::Simulated::Native.opaque_redirect_wire(status, headers, body, url) -> an opaque-redirect filtered response's
// record (redirect mode `manual`: status 0, no headers, a hidden body — all script may see). A NAVIGATION consuming it
// must still process the REAL redirect the filter hides (a controlled frame's service worker does
// `respondWith(fetch(new Request(url, {redirect: 'manual'})))` and the navigation follows the Location — or, a redirect
// status with NO Location, commits the body as the document, as Chrome does). The unfiltered values ride private fields
// no public accessor reads, so they survive the worker's respondWith wire and a Cache put/match round-trip: the status,
// the `Referrer-Policy` the next hop is under, the Location fields as they came (which a worker's script fetch judges as Fetch does), and the target a navigation
// follows by the rule its own redirects are followed by (response_headers.rs `redirect_locations`) — its one Location
// resolved against the response's URL, its bytes percent-encoded as the URL parser does; its several as script reads
// them (a network error as they are followed) — or, none to follow, its Content-Type and its own body to commit.
pub(crate) fn opaque_redirect_wire(ruby: &Ruby, status: u32, headers: Value, body: RString, url: String) -> Result<RHash, Error> {
    let out = hidden(ruby, "opaqueredirect", ruby.str_new(&url).as_value(), None, None)?;
    let fields = crate::response_headers::ResponseFields::read(Some(headers))?;
    out.aset("redirect_status", status)?;
    out.aset("redirect_policy", fields.referrer_policy)?;
    let as_came = ruby.ary_new();
    for field in &fields.locations {
        as_came.push(crate::response_headers::field_text(ruby, field))?;
    }
    out.aset("redirect_locations", as_came)?;
    match redirect_target(&fields, status, &url) {
        Some(RedirectTarget::One(target)) => out.aset("redirect_loc", target)?,
        Some(RedirectTarget::Several(fields)) => out.aset("redirect_loc", fields)?,
        None => {
            out.aset("redirect_ct", fields.content_type.clone().unwrap_or_default())?;
            if body.len() > 0 {
                // SAFETY: copied at once, before anything could run Ruby code.
                out.aset("opaque_render", ruby.str_from_slice(unsafe { body.as_slice() }))?;
            }
        }
    }
    Ok(out)
}
// What a redirect of status `status` that came from `url` leads a navigation to, which its opaque-redirect filtered response
// hides: its one Location resolved, or its several as script reads them; none for one with none.
enum RedirectTarget {
    One(String),
    Several(Vec<String>),
}
fn redirect_target(fields: &crate::response_headers::ResponseFields, status: u32, url: &str) -> Option<RedirectTarget> {
    Some(match fields.redirect_locations(status)? {
        [one] => RedirectTarget::One(resolved(one, url)),
        several => RedirectTarget::Several(several.iter().map(|field| isomorphic_decode(field)).collect()),
    })
}
// A Location field resolved against the URL of the response it came in: its text — its UTF-8, else each byte past ASCII
// percent-encoded as itself, what Chrome makes of a Location that is no UTF-8 (`\xFF` → `%FF`) — parsed against it, and
// as it is where it does not parse.
fn resolved(location: &[u8], base: &str) -> String {
    let text = match std::str::from_utf8(location) {
        Ok(text) => text.to_owned(),
        Err(_) => location.iter().map(|&b| if b < 0x80 { char::from(b).to_string() } else { format!("%{b:02X}") }).collect(),
    };
    crate::url_ops::encoding_parse(&text, Some(base), None).map_or(text, |url| url.href().to_owned())
}

// Capybara::Simulated::Native.resource_timing_meta(wire) -> the facts of a response's record a `PerformanceResourceTiming`
// entry is built from, without the body — and those a subresource's response is judged by (subresource_judge.rs `judge`:
// its MIME type, `X-Content-Type-Options`, a body the wire cut short).
pub(crate) fn resource_timing_meta(ruby: &Ruby, wire: RHash) -> Result<RHash, Error> {
    let get = |name: &str| wire.get(name).unwrap_or_else(|| ruby.qnil().as_value());
    let truth = |name: &str| wire.get(name).is_some_and(|v| v.equal(ruby.qtrue()).unwrap_or(false));
    let count = |name: &str| wire.get(name).filter(|v| !v.is_nil()).map_or(Ok(0), |v| v.funcall::<_, _, i64>("to_i", ()));
    let out = ruby.hash_new();
    out.aset("url", get("url"))?;
    out.aset("status", count("status")?)?;
    out.aset("body_error", truth("body_error"))?;
    let headers = ruby.hash_new();
    for name in ["content-type", "x-content-type-options", "referrer-policy"] {
        headers.aset(name, ruby.qnil())?;
    }
    if let Some(shown) = wire.get("headers").and_then(RHash::from_value) {
        shown.foreach(|name: Value, value: Value| {
            let lower = ruby_bytes(name.funcall("to_s", ())?).to_ascii_lowercase();
            for field in ["content-type", "x-content-type-options", "referrer-policy"] {
                if lower == field.as_bytes() && headers.get(field).is_none_or(|kept| kept.is_nil()) {
                    headers.aset(field, value)?;
                }
            }
            Ok(ForEach::Continue)
        })?;
    }
    // (…its referrer policy the one it was sent, whatever a CORS filter shows script of it)
    let policy = get("referrerPolicy");
    if !policy.is_nil() {
        headers.aset("referrer-policy", policy)?;
    }
    out.aset("headers", headers)?;
    out.aset("bytes", count("bytes")?)?;
    out.aset("encoded", count("encoded")?)?;
    out.aset("cached", get("cached"))?;
    out.aset("redirected", truth("redirected"))?;
    out.aset("type", get("type"))?;
    out.aset("tainted", truth("tainted"))?;
    out.aset("tao", get("tao"))?;
    out.aset("timing", get("timing"))?;
    out.aset("serverTiming", get("serverTiming"))?;
    out.aset("contentEncoding", get("contentEncoding"))?;
    Ok(out)
}

// Capybara::Simulated::Native.preload_response_wire(status, headers, body, url, status_text, cut_short, encoded) -> a Navigation
// Preload response as a service worker's fetch event carries it (`event.preloadResponse`: sw_request.rs `preload`), JSON:
// the network's response's status, its status message and its headers as script reads them — less the forbidden
// response-header names no script sees (Set-Cookie, which Rack 2 joins with a newline) — its URL, type `basic`, its
// bytes (already decoded of their content codings, `encoded` before that), and a body the wire cut short marked so (what came, then a network
// error as the worker reads it) — or, a redirect, which a navigation's request (redirect mode `manual`) follows none of,
// its opaque-redirect filtered response, as `opaque_redirect_wire` has one; nil for a network error: a NUL in a header's
// value or in its reason phrase.
pub(crate) fn preload_response_wire(status: i64, headers: Value, body: RString, url: String, status_text: Option<RString>, cut_short: bool, encoded: u64) -> Result<Option<String>, Error> {
    let ruby = Ruby::get().expect("called from Ruby");
    let reason = status_text.map(ruby_bytes);
    if reason.as_deref().is_some_and(|r| r.contains(&0)) {
        return Ok(None);
    }
    let mut shown = serde_json::Map::new();
    let mut network_error = false;
    crate::response_headers::header_map(&ruby, headers)?.foreach(|name: Value, value: Value| {
        let name = ruby_bytes(name.funcall("to_s", ())?);
        let text = header_text(value)?;
        network_error |= text.contains('\0');
        if !crate::fetch_rules::forbidden_response_header(&name) {
            shown.insert(isomorphic_decode(&name), serde_json::Value::from(text));
        }
        Ok(ForEach::Continue)
    })?;
    if network_error {
        return Ok(None);
    }
    let redirect = u32::try_from(status).ok().filter(|&s| crate::fetch_rules::redirect_status(s));
    let fields = redirect.map(|_| crate::response_headers::ResponseFields::read(Some(headers))).transpose()?;
    // SAFETY: the bytes are read here, no Ruby code running meanwhile to move or free them.
    let bytes = unsafe { body.as_slice() };
    if let Some((status, fields)) = redirect.zip(fields) {
        let mut out = serde_json::json!({
            "status": 0,
            "statusText": "",
            "headers": {},
            "url": url,
            "type": "opaqueredirect",
            "body_null": true,
            "bytes": bytes.len(),
            "encoded": encoded,
            "redirect_status": status,
            "redirect_policy": fields.referrer_policy
        });
        match redirect_target(&fields, status, &url) {
            Some(RedirectTarget::One(target)) => out["redirect_loc"] = target.into(),
            Some(RedirectTarget::Several(fields)) => out["redirect_loc"] = fields.into(),
            None => {
                out["redirect_ct"] = fields.content_type.clone().unwrap_or_default().into();
                out["render_b64"] = crate::data_url::base64_encode(bytes).into();
            }
        }
        return Ok(Some(out.to_string()));
    }
    let mut out = serde_json::json!({
        "status": status,
        "statusText": status_message(status, reason.map(|r| isomorphic_decode(&r))),
        "headers": shown,
        "url": url,
        "type": "basic",
        "bytes": bytes.len(),
        "encoded": encoded,
        "body_b64": crate::data_url::base64_encode(bytes)
    });
    if cut_short {
        out["body_error"] = serde_json::Value::Bool(true);
    }
    Ok(Some(out.to_string()))
}

// Capybara::Simulated::Native.fetched_module(wire, requested) -> what a worker's module graph takes of the record a
// module script's fetch of the URL `requested` was answered by (HTML "fetch a single module script"): `[bytes, URL,
// Content-Type, referrer policy]` — its bytes as they came, no byte-order mark or charset their encoding's to say: "the
// result of UTF-8 decoding bodyBytes" — its URL the response's — a redirect's end, which its own imports resolve against —
// where it has one, its referrer policy the one its `Referrer-Policy` sets, '' for none; nil for a script the graph cannot
// have: none (a network error), one the wire cut short, or of no ok status. (Its MIME type is its module type's, held to it
// as the graph takes it.)
fn fetched_module(ruby: &Ruby, wire: Option<RHash>, requested: String) -> Result<Option<RArray>, Error> {
    let Some(wire) = wire else { return Ok(None) };
    let field = |name: &str| wire.get(name).filter(|v: &Value| !v.is_nil());
    let status = field("status").map_or(Ok(0), |v| v.funcall::<_, _, i64>("to_i", ()))?;
    if field("body_error").is_some_and(|v| v.to_bool()) || !(200..300).contains(&status) {
        return Ok(None);
    }
    let body = field("body_bytes").or_else(|| field("body")).unwrap_or_else(|| ruby.str_new("").as_value());
    let url = field("url").and_then(|v| String::try_convert(v).ok()).filter(|u| !u.is_empty()).unwrap_or(requested);
    let headers = field("headers").and_then(RHash::from_value);
    let header = |name: &[u8]| headers.map_or(Ok(String::new()), |h| header_named(h, name));
    let (content_type, policy) = (header(b"content-type")?, header(b"referrer-policy")?);
    let policy = crate::url_ops::policy_of_header(&policy).unwrap_or("");
    Ok(Some(ruby.ary_new_from_values(&[body, ruby.into_value(url), ruby.into_value(content_type), ruby.into_value(policy)])))
}

pub(crate) fn define(native: magnus::RModule) -> Result<(), Error> {
    use magnus::function;
    native.define_module_function("response_wire", function!(response_wire, 5))?;
    native.define_module_function("header_text", function!(header_text, 1))?;
    native.define_module_function("opaque_response_wire", function!(opaque_response_wire, 6))?;
    native.define_module_function("opaque_redirect_wire", function!(opaque_redirect_wire, 4))?;
    native.define_module_function("preload_response_wire", function!(preload_response_wire, 7))?;
    native.define_module_function("fetched_module", function!(fetched_module, 2))?;
    native.define_module_function("resource_timing_meta", function!(resource_timing_meta, 1))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_message_is_the_response_s_own_reason_or_its_code_s() {
        assert_eq!(status_message(200, None), "OK");
        assert_eq!(status_message(404, None), "Not Found");
        assert_eq!(status_message(299, None), "");
        assert_eq!(status_message(200, Some("HELLO".into())), "HELLO");
        // (…a response that came with no reason phrase: HTTP/2's)
        assert_eq!(status_message(200, Some(String::new())), "");
    }

    #[test]
    fn a_text_body_follows_its_byte_order_mark() {
        assert_eq!(decoded(b"\xEF\xBB\xBFa\xEF\xBB\xBFb"), "a\u{FEFF}b");
        assert_eq!(decoded(b"\xFF\xFEa\x00b\x00"), "ab");
        assert_eq!(decoded(b"\xFE\xFF\x00a\x00b\x00"), "ab\u{FFFD}");
        assert_eq!(decoded(b"a\xFFb"), "a\u{FFFD}b");
        assert!(text_type("Text/HTML; charset=utf-8") && text_type("application/json") && !text_type("image/png") && !text_type(""));
    }
}

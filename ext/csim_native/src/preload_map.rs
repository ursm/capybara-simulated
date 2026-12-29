// A document's map of preloaded resources (HTML §4.6.7 `preload`): what a `<link rel=preload>` fetched, kept by its
// preload key — its URL, destination, mode and credentials mode — for the first fetch that matches it to take ("consume
// a preloaded resource", which Fetch's "fetch" runs before its main fetch: the consumer's request then reaches no
// service worker and no network, and files no Resource Timing entry). An entry is in the map from the moment the
// preload's fetch is planned, its response pending until that fetch has run — which a consumer that finds it runs then
// (subresource_obtain.rs `run_preload`) — and in as late as its server took, which its consumer waits for ("on response
// available"). Kept in the arena (`RealmArena::preloads`) until it is consumed, or its document
// goes or loads anew (`forget_preloads`).

use std::borrow::Cow;

use crate::dom::{member, NodeId, RealmArena};
use crate::subresource_plan::PLAN_REQUEST;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    doc: NodeId,
    url: String,
    destination: String,
    request: u32,
}

pub(crate) struct Preloaded {
    integrity: String,
    response: Had,
}

// What a preload had: its fetch yet to run — the request its link made, which a consumer that wants its response first
// runs — or its response, None for a network error, which a consumer takes as its own, and when it is in, on the event
// loop's clock.
enum Had {
    Pending(Box<crate::subresource_obtain::Request>),
    Response(Option<Response>, f64),
}

// What a consumer takes of a preload: its response, None for a network error, and how many ms after now it is in, whole ones
// (timers.rs `whole_ms_until`) — 0 for one that is.
pub(crate) struct Taken {
    pub(crate) response: Option<Response>,
    pub(crate) wait: f64,
}

// The response a preload had, as its consumer reads it.
#[derive(Clone)]
pub(crate) struct Response {
    status: u32,
    status_text: String,
    kind: String,
    url: String,
    redirected: bool,
    tainted: bool,
    headers: Vec<(String, String)>,
    body: Body,
}
// …its body: its bytes, or the text the host answered, whose UTF-8 they are — a script's the string the isolate holds
// (subresource_obtain.rs `held_text_in`), which its consumer compiles as it is.
#[derive(Clone)]
pub(crate) enum Body {
    Bytes(Vec<u8>),
    Text(v8::Global<v8::Value>),
}
impl Body {
    fn bytes(&self, scope: &mut v8::PinScope<'_, '_>) -> Cow<'_, [u8]> {
        match self {
            Body::Bytes(bytes) => Cow::Borrowed(bytes),
            Body::Text(text) => Cow::Owned(v8::Local::new(scope, text).to_rust_string_lossy(scope).into_bytes()),
        }
    }
}

impl Key {
    pub(crate) fn new(doc: NodeId, url: &str, destination: &str, plan: u32) -> Key {
        Key { doc, url: url.to_owned(), destination: destination.to_owned(), request: plan & PLAN_REQUEST }
    }
    pub(crate) fn doc(&self) -> NodeId {
        self.doc
    }
}
impl Response {
    // The facts its consumer's verdict is made of (subresource_judge.rs `judge`: its type, its `nosniff`), and its body.
    pub(crate) fn facts(&self) -> crate::subresource_judge::Facts {
        let header = |name: &str| self.header(name).unwrap_or("").to_owned();
        crate::subresource_judge::Facts {
            response_type: self.kind.clone(),
            redirected: self.redirected,
            status: Some(self.status),
            tainted: self.tainted,
            content_type: header("content-type"),
            nosniff: header("x-content-type-options"),
            ..Default::default()
        }
    }
    pub(crate) fn into_body(self) -> Body {
        self.body
    }
    pub(crate) fn into_bytes(self, scope: &mut v8::PinScope<'_, '_>) -> Vec<u8> {
        match self.body {
            Body::Bytes(bytes) => bytes,
            body => body.bytes(scope).into_owned(),
        }
    }
}

impl RealmArena {
    // A preload's entry put in its document's map as its fetch is planned, its response pending — the request its link
    // made (HTML `preload`: the entry is in the map from the start, a consumer that comes meanwhile waiting for its
    // response) — one of the same key replaced.
    pub(crate) fn preload_begin(&mut self, key: Key, integrity: String, request: crate::subresource_obtain::Request) {
        self.preloads.insert(key, Preloaded { integrity, response: Had::Pending(Box::new(request)) });
    }
    // …its response committed, None for a network error, which is in at `due_at`.
    pub(crate) fn preload_commit(&mut self, key: Key, integrity: String, response: Option<Response>, due_at: f64) {
        self.preloads.insert(key, Preloaded { integrity, response: Had::Response(response, due_at) });
    }
    // …a network error in its place where no consumer has taken it: its fetch was cancelled.
    pub(crate) fn preload_cancelled(&mut self, key: &Key) {
        if let Some(entry) = self.preloads.get_mut(key).filter(|entry| matches!(entry.response, Had::Response(..))) {
            entry.response = Had::Response(None, 0.0);
        }
    }
    // Whether a response of `key` is in the map, no consumer having taken it.
    pub(crate) fn preload_kept(&self, key: &Key) -> bool {
        self.preloads.get(key).is_some_and(|entry| matches!(entry.response, Had::Response(..)))
    }
    // …the pending entry of `key` taken out of the map, where it is the one `is_it` names: its request, to run or to
    // let go of (its link planned another before it ran).
    pub(crate) fn preload_take_pending(&mut self, key: &Key, is_it: impl FnOnce(&crate::subresource_obtain::Request) -> bool) -> Option<crate::subresource_obtain::Request> {
        if !self.preloads.get(key).is_some_and(|entry| matches!(&entry.response, Had::Pending(r) if is_it(r))) {
            return None;
        }
        match self.preloads.remove(key).map(|entry| entry.response) {
            Some(Had::Pending(r)) => Some(*r),
            _ => None,
        }
    }
    // Whether a preload of `url` is in the map, of whichever document and destination: what a look at a font's cached file
    // leaves to the request (subresource_obtain.rs `font_known`).
    pub(crate) fn preload_of(&self, url: &str) -> bool {
        self.preloads.keys().any(|key| key.url == url)
    }
    // Every entry of `doc`'s map let go of, as it loads anew, and its links' plans of them (subresource_obtain.rs).
    pub(crate) fn forget_preloads(&mut self, doc: NodeId) {
        self.preloads.retain(|key, _| key.doc != doc);
        self.link_preloads.retain(|_, plan| plan.doc() != doc);
    }
    // "Consume a preloaded resource": the entry of `key` taken out of the map — its response, None for a network
    // error, or its fetch yet to run — None where there is none, or where `integrity` names metadata other than the
    // preload's.
    fn preload_consume(&mut self, key: &Key, integrity: &str) -> Option<Had> {
        let entry = self.preloads.get(key)?;
        if !integrity_matches(integrity, &entry.integrity) {
            return None;
        }
        self.preloads.remove(key).map(|entry| entry.response)
    }
}

// "Consume a preloaded resource" for a request of `doc` — `url`, its `destination`, its `plan`'s mode and credentials
// mode — of `integrity` metadata: the response and how long its consumer waits for it — a preload whose fetch is yet to
// run running it first (subresource_obtain.rs `run_preload`, through the bindings' `host`) — or None where none matches.
pub(crate) fn consume(
    scope: &mut v8::PinScope<'_, '_>,
    cid: i32,
    (doc, url, destination, plan): (NodeId, &str, &str, u32),
    integrity: &str,
    host: v8::Local<'_, v8::Function>,
) -> Result<Option<Taken>, crate::font_files::Terminated> {
    let key = Key::new(doc, url, destination, plan);
    let had = match crate::dom::realm(scope, cid).preload_consume(&key, integrity) {
        Some(Had::Pending(r)) => {
            crate::subresource_obtain::run_preload(scope, host, *r)?;
            crate::dom::realm(scope, cid).preload_consume(&key, integrity)
        }
        had => had,
    };
    let clock = crate::dom::realm(scope, cid).event_loop.now();
    Ok(match had {
        Some(Had::Response(response, due_at)) => Some(Taken { response, wait: crate::timers::whole_ms_until(clock, due_at) }),
        _ => None,
    })
}

// Whether a consumer of `consumer` integrity metadata takes a preload of `preload`'s: one of no metadata any, else one
// of the same metadata (SRI "parse metadata": the set of its hash expressions of a valid algorithm, their options
// dropped — an empty value one too).
fn integrity_matches(consumer: &str, preload: &str) -> bool {
    fn parsed(metadata: &str) -> Vec<(String, &str)> {
        let mut hashes: Vec<(String, &str)> = metadata
            .split_ascii_whitespace()
            .filter_map(|token| token.split('?').next()?.split_once('-'))
            .filter(|(alg, _)| ["sha256", "sha384", "sha512"].iter().any(|valid| alg.eq_ignore_ascii_case(valid)))
            .map(|(alg, value)| (alg.to_ascii_lowercase(), value))
            .collect();
        hashes.sort_unstable();
        hashes.dedup();
        hashes
    }
    let wanted = parsed(consumer);
    wanted.is_empty() || wanted == parsed(preload)
}

// The response a preload had as the host, a service worker or the asset cache gave it, `resp` — its `status`,
// `statusText`, `type`, `url`, `redirected`, `tainted`, `headers` and its body's bytes (a service worker's answer's
// `bytes`, the network's `body_bytes`, else its text `body`) — none for a network error: none, or `blocked`.
pub(crate) fn response_of(scope: &mut v8::PinScope<'_, '_>, resp: Option<v8::Local<'_, v8::Object>>) -> Option<Response> {
    resp.and_then(|resp| {
        if member(scope, resp, "blocked").is_some_and(|v| v.boolean_value(scope)) {
            return None;
        }
        let text = |scope: &mut v8::PinScope<'_, '_>, key: &str| member(scope, resp, key).map(|v| v.to_rust_string_lossy(scope));
        let flag = |scope: &mut v8::PinScope<'_, '_>, key: &str| member(scope, resp, key).is_some_and(|v| v.boolean_value(scope));
        let mut headers = Vec::new();
        if let Some(h) = member(scope, resp, "headers").and_then(|h| v8::Local::<v8::Object>::try_from(h).ok()) {
            let names = h.get_own_property_names(scope, Default::default());
            for i in 0..names.map_or(0, |n| n.length()) {
                let Some(name) = names.and_then(|n| n.get_index(scope, i)) else { continue };
                let Some(value) = h.get(scope, name).filter(|v| !v.is_null_or_undefined()) else { continue };
                headers.push((name.to_rust_string_lossy(scope), value.to_rust_string_lossy(scope)));
            }
        }
        // (…a network response's `bytes` its size: its bytes the view of the two that is one)
        let view = ["body_bytes", "bytes"].into_iter().find_map(|key| member(scope, resp, key).filter(|v| v.is_array_buffer_view()));
        let body = match view {
            Some(bytes) => crate::blob_data::bytes_arg(scope, bytes).unwrap_or_default(),
            None => text(scope, "body").unwrap_or_default().into_bytes(),
        };
        Some(Response {
            status: member(scope, resp, "status").and_then(|v| v.uint32_value(scope)).unwrap_or(200),
            status_text: text(scope, "statusText").unwrap_or_default(),
            kind: text(scope, "type").unwrap_or_else(|| "basic".to_owned()),
            url: text(scope, "url").unwrap_or_default(),
            redirected: flag(scope, "redirected"),
            tainted: flag(scope, "tainted"),
            headers,
            body: Body::Bytes(body),
        })
    })
}
impl Response {
    // …one of a body alone, its facts none kept: an asset's cached before they were.
    pub(crate) fn of_body(body: Body) -> Response {
        Response { status: 200, status_text: String::new(), kind: "basic".to_owned(), url: String::new(), redirected: false, tainted: false, headers: Vec::new(), body }
    }
    // …its body replaced: an asset's, whose facts the cache keeps beside it.
    pub(crate) fn with_body(self, body: Body) -> Response {
        Response { body, ..self }
    }
    // (…its body's bytes, and whether it is opaque: what its integrity is checked against)
    pub(crate) fn body(&self, scope: &mut v8::PinScope<'_, '_>) -> Cow<'_, [u8]> {
        self.body.bytes(scope)
    }
    pub(crate) fn opaque(&self) -> bool {
        self.kind == "opaque"
    }
    pub(crate) fn url(&self) -> &str {
        &self.url
    }
    // (…its header `name`'s value, of the first of that name)
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}


// What a `fetch()`'s or an XHR's request takes first (Fetch "fetch": "consume a preloaded resource"), `request` as the
// engine describes it (fetch_request.rs) and `authored` whether it has a header of its author's (none an XHR's `open()`
// credentials gave it either): the preload of it the calling realm's document has — a window's, for a GET that is no
// navigation and has no header of its author's — the response the preload had (`consume`), its fetch run first where it
// was yet to, through the bindings' `host` (subresource-host.js): `{status, statusText, type, url, redirected, tainted,
// headers, body_bytes}`, null for a network error — and how many ms after now it is in; None for a request that takes none.
pub(crate) fn preloaded<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    cid: i32,
    request: &crate::request_state::Request,
    authored: bool,
    host: v8::Local<'_, v8::Function>,
) -> Option<(v8::Local<'s, v8::Value>, f64)> {
    if request.method != "GET" || request.mode == "navigate" || authored {
        return None;
    }
    let doc = crate::dom::realm(scope, cid).realm_document(cid)?;
    let plan = crate::subresource_plan::request_bits(&request.mode, &request.credentials);
    let Taken { response, wait } = consume(scope, cid, (doc, &request.url, &request.destination, plan), &request.integrity, host).ok()??;
    let Some(mut r) = response else { return Some((v8::null(scope).into(), wait)) };
    let body = std::mem::replace(&mut r.body, Body::Bytes(Vec::new())).bytes(scope).into_owned();
    let obj = v8::Object::new(scope);
    let headers = v8::Object::new(scope);
    for (name, value) in &r.headers {
        let (Some(name), Some(value)) = (v8::String::new(scope, name), v8::String::new(scope, value)) else { continue };
        headers.create_data_property(scope, name.into(), value.into());
    }
    let fields: [(&str, v8::Local<'_, v8::Value>); 8] = [
        ("status", v8::Integer::new_from_unsigned(scope, r.status).into()),
        ("statusText", v8::String::new(scope, &r.status_text).map_or_else(|| v8::undefined(scope).into(), Into::into)),
        ("type", v8::String::new(scope, &r.kind).map_or_else(|| v8::undefined(scope).into(), Into::into)),
        ("url", v8::String::new(scope, &r.url).map_or_else(|| v8::undefined(scope).into(), Into::into)),
        ("redirected", v8::Boolean::new(scope, r.redirected).into()),
        ("tainted", v8::Boolean::new(scope, r.tainted).into()),
        ("headers", headers.into()),
        ("body_bytes", crate::blob_data::byte_array(scope, body)),
    ];
    for (name, value) in fields {
        let Some(name) = v8::String::new(scope, name) else { continue };
        obj.create_data_property(scope, name.into(), value);
    }
    Some((obj.into(), wait))
}

#[cfg(test)]
mod tests {
    use super::integrity_matches;

    #[test]
    fn a_consumer_of_no_metadata_takes_any_preload() {
        assert!(integrity_matches("", "sha256-abc"));
        assert!(integrity_matches("md5-abc", ""));
    }

    #[test]
    fn a_consumer_of_metadata_takes_a_preload_of_the_same() {
        assert!(integrity_matches("sha384-b sha256-a", "sha256-a?opt sha384-b"));
        assert!(!integrity_matches("sha256-a", ""));
        assert!(!integrity_matches("sha256-a", "sha256-b"));
        assert!(integrity_matches("sha256-a sha256-a", "SHA256-a"));
        assert!(!integrity_matches("sha256-", "sha256-a"));
    }
}

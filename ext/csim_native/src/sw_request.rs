// What a service worker's `fetch` event is made of (Service Workers "Create Fetch Event and Dispatch"): the request — as
// the client made it, with what Fetch gives it before Handle Fetch runs — the client's id, the reserved client's, the one
// a navigation replaces, and a navigation's preload response. Made once, here, for every request a worker answers: a
// fetch()'s and an XHR's (and each hop of their chain: `SwChain`), an EventSource's, a subresource's, and those the host
// makes — a navigation's, a worker's main script's, its `importScripts()`'s and its module scripts', a classic or module
// script's the parser waits on. It crosses to the worker's isolate as JSON (workers.js `swDispatchFetch`, which builds
// `event.request` of it: request_state.rs `requestAdopt`).
//
// Fetch's own steps before Handle Fetch, decided here rather than by each maker: the `Accept` its destination gives a
// request whose header list has none ("fetch" step 12), and its referrer — Referrer Policy "determine request's referrer"
// of its referrer source under the policy it is made under (main fetch steps 7-9): `event.request.referrer` is what the
// network would have been sent, not the document URL.

use magnus::{prelude::*, r_hash::ForEach, Error, IntoValue, RHash, Ruby, TryConvert, Value};
use serde_json::{Map, Value as Json};

use crate::mixed_content::Verdict;

#[derive(Clone, Default)]
pub(crate) struct SwRequest {
    pub(crate) method: String,
    pub(crate) url: String,
    // (…each name as first given, its value a byte string as the code points its bytes are)
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body_b64: String,
    pub(crate) mode: String,
    pub(crate) destination: String,
    pub(crate) credentials: String,
    pub(crate) redirect: String,
    pub(crate) cache: String,
    pub(crate) integrity: String,
    pub(crate) keepalive: bool,
    // (…whether its body is a stream's)
    pub(crate) body_streamed: bool,
    // (…a fetch()'s, whose promise an opaque response's head settles)
    pub(crate) head_first: bool,
    // (…the determined referrer: '' no referrer; none where the request keeps its client's, `about:client`)
    pub(crate) referrer: Option<String>,
    pub(crate) referrer_policy: String,
    pub(crate) client_id: String,
    pub(crate) resulting_client_id: String,
    pub(crate) replaces_client_id: String,
    // A navigation's: its reload and history flags; its initiator origin, the Sec-Fetch-Site its chain latched and its
    // redirect-taint; the cookie verdicts of its target and of the hop intercepted — what a passthrough
    // `fetch(event.request)` reports as the navigation would have; and its preload response (JSON).
    pub(crate) reload_navigation: bool,
    pub(crate) history_navigation: bool,
    pub(crate) initiator: Option<String>,
    pub(crate) site_seed: Option<String>,
    pub(crate) origin_null: bool,
    pub(crate) cookie_cross_site: bool,
    pub(crate) navigation_cross_site: bool,
    pub(crate) preload: Option<Json>,
    // The request's client as the network judges it — its URL, its origin and its document's ancestors' origins
    // (fetch_request.rs `Client`) — which a leg the host fetches of it is made by (a raced request's: Handle Fetch's
    // "fetch given request", whose client is the page's, not the worker's); none of a navigation's, whose cookie
    // verdicts it carries itself.
    pub(crate) client: Option<(String, String, Vec<Option<String>>)>,
}

impl SwRequest {
    // Its redirect mode, `follow` where none is given: what Fetch gives a request, and no subresource's algorithm says otherwise.
    fn redirect_mode(&self) -> &str {
        if self.redirect.is_empty() { "follow" } else { &self.redirect }
    }
    // Its referrer determined of `source` under `policy` (its own, its container's, else the default), for its URL.
    pub(crate) fn refer(&mut self, policy: &str, source: &str) {
        self.referrer = Some(crate::referrer::request_referrer(policy, source, &self.url).unwrap_or_default());
    }
    // Fetch "fetch" step 12: its destination's `Accept`, where it has none.
    pub(crate) fn accept_default(&mut self) {
        if !self.headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("accept")) {
            self.headers.push(("Accept".to_owned(), crate::fetch_rules::default_accept(&self.destination).to_owned()));
        }
    }
    // As the wire carries it: what is given of it — a member absent, an empty text and a false flag alike, leave the
    // worker's request as a Request makes it (`requestAdopt`) — but its referrer, whose empty text is no referrer.
    pub(crate) fn wire(&self) -> String {
        let mut o = Map::new();
        o.insert("method".into(), Json::from(self.method.as_str()));
        o.insert("url".into(), Json::from(self.url.as_str()));
        let headers: Map<String, Json> = self.headers.iter().map(|(n, v)| (n.clone(), Json::from(v.as_str()))).collect();
        o.insert("headers".into(), Json::Object(headers));
        o.insert("body_b64".into(), Json::from(self.body_b64.as_str()));
        let texts = [
            ("mode", &self.mode),
            ("destination", &self.destination),
            ("credentials", &self.credentials),
            ("redirect", &self.redirect),
            ("cache", &self.cache),
            ("integrity", &self.integrity),
            ("referrerPolicy", &self.referrer_policy),
            ("clientId", &self.client_id),
            ("resultingClientId", &self.resulting_client_id),
            ("replacesClientId", &self.replaces_client_id),
        ];
        for (key, value) in texts {
            if !value.is_empty() {
                o.insert(key.into(), Json::from(value.as_str()));
            }
        }
        if let Some(referrer) = &self.referrer {
            o.insert("referrer".into(), Json::from(referrer.as_str()));
        }
        for (key, value) in [("initiator", &self.initiator), ("siteSeed", &self.site_seed)] {
            if let Some(value) = value {
                o.insert(key.into(), Json::from(value.as_str()));
            }
        }
        let flags = [
            ("keepalive", self.keepalive),
            ("headFirst", self.head_first),
            ("isReloadNavigation", self.reload_navigation),
            ("isHistoryNavigation", self.history_navigation),
            ("originNull", self.origin_null),
            ("cookieCrossSite", self.cookie_cross_site),
            ("navigationCrossSite", self.navigation_cross_site),
        ];
        for (key, on) in flags {
            if on {
                o.insert(key.into(), Json::Bool(true));
            }
        }
        if let Some(preload) = &self.preload {
            o.insert("preloadResponse".into(), preload.clone());
        }
        if let Some((url, origin, ancestors)) = &self.client {
            let ancestors: Vec<Json> = ancestors.iter().map(|a| a.as_deref().map_or(Json::Null, Json::from)).collect();
            o.insert("client".into(), serde_json::json!({"url": url, "origin": origin, "ancestors": ancestors}));
        }
        Json::Object(o).to_string()
    }
}

// Native.sw_request(params) -> the wire of the request the host hands a service worker, its `kind` the algorithm that
// makes it, which says what the request is where `params` does not:
// - "navigate": HTML "create navigation params by fetching" — mode navigate, redirect manual (a passthrough
//   `fetch(event.request)` of a redirect yields an opaque redirect, which the navigation follows), its cache mode a
//   reload's `no-cache`, its referrer policy the default where its initiator gave none;
// - "worker" / "sharedworker": "fetch a classic worker script" — a same-origin request of that destination;
// - "import": "fetch a classic worker-imported script" — no-cors, a script;
// - "module": "fetch a single module script" — cors;
// - "script": a script, a style sheet or an image the parser or a module graph waits on, as its plan made it.
// Credentials `same-origin` but where given (a navigation's none: `requestAdopt` gives it `include`).
// `params` (symbol keys): `kind`, `url`, `method` (GET), `headers` (a Hash), `body` (its bytes), `destination`, `mode`,
// `credentials`, `integrity`, `referrer_source` (nil for none; the key absent, the request's referrer its client,
// `about:client`) and the `referrer_policy` it is made under, `reload`, `history`, `initiator`, `site_seed`, `origin_null`, `cookie_cross_site`,
// `navigation_cross_site`, `client_id`, `resulting_client_id`, `replaces_client_id`, `preload` (its JSON), `preload_slept` (how long its server took of it, in ms).
pub(crate) fn sw_request_for_ruby(ruby: &Ruby, params: RHash) -> Result<String, Error> {
    Ok(request_of(ruby, params)?.wire())
}
fn request_of(ruby: &Ruby, params: RHash) -> Result<SwRequest, Error> {
    let get = |key: &str| params.aref::<_, Value>(ruby.to_symbol(key));
    let text = |key: &str| -> Result<String, Error> { Ok(Option::<String>::try_convert(get(key)?)?.unwrap_or_default()) };
    let option = |key: &str| -> Result<Option<String>, Error> { Option::<String>::try_convert(get(key)?) };
    let flag = |key: &str| -> Result<bool, Error> { Ok(get(key)?.to_bool()) };
    let kind = text("kind")?;
    let mut r = SwRequest {
        method: option("method")?.filter(|m| !m.is_empty()).map_or_else(|| "GET".to_owned(), |m| m.to_ascii_uppercase()),
        url: text("url")?,
        destination: text("destination")?,
        mode: text("mode")?,
        credentials: text("credentials")?,
        integrity: text("integrity")?,
        reload_navigation: flag("reload")?,
        history_navigation: flag("history")?,
        initiator: option("initiator")?,
        site_seed: option("site_seed")?,
        origin_null: flag("origin_null")?,
        cookie_cross_site: flag("cookie_cross_site")?,
        navigation_cross_site: flag("navigation_cross_site")?,
        client_id: text("client_id")?,
        resulting_client_id: text("resulting_client_id")?,
        replaces_client_id: text("replaces_client_id")?,
        ..SwRequest::default()
    };
    if let Some(headers) = Option::<RHash>::try_convert(get("headers")?)? {
        headers.foreach(|name: String, value: String| {
            r.headers.push((name, value));
            Ok(ForEach::Continue)
        })?;
    }
    if let Some(body) = Option::<magnus::RString>::try_convert(get("body")?)? {
        // SAFETY: the bytes are copied out before any Ruby code runs.
        r.body_b64 = crate::data_url::base64_encode(unsafe { body.as_slice() });
    }
    if let Some(preload) = option("preload")? {
        r.preload = serde_json::from_str(&preload).ok();
        if let (Some(Json::Object(preload)), Some(slept)) = (&mut r.preload, Some(get("preload_slept")?).filter(|v| !v.is_nil())) {
            preload.insert("slept".into(), f64::try_convert(slept)?.into());
        }
    }
    let given = |slot: &mut String, value: &str| {
        if slot.is_empty() {
            value.clone_into(slot);
        }
    };
    match kind.as_str() {
        "navigate" => {
            given(&mut r.mode, "navigate");
            given(&mut r.redirect, "manual");
            given(&mut r.cache, if r.reload_navigation { "no-cache" } else { "default" });
        }
        "worker" | "sharedworker" => {
            given(&mut r.mode, "same-origin");
            given(&mut r.destination, &kind);
        }
        "import" => {
            given(&mut r.mode, "no-cors");
            given(&mut r.destination, "script");
        }
        "module" => given(&mut r.mode, "cors"),
        _ => {}
    }
    if kind != "navigate" {
        given(&mut r.credentials, "same-origin");
    }
    // (…a referrer source given as none — a navigation the user began — no referrer at all)
    if let Some(source) = params.get(ruby.to_symbol("referrer_source")) {
        let own = text("referrer_policy")?;
        let policy = crate::fetch_request::request_policy(&own, "");
        match Option::<String>::try_convert(source)? {
            Some(source) => r.refer(policy, &source),
            None => r.referrer = Some(String::new()),
        }
        policy.clone_into(&mut r.referrer_policy);
    }
    r.accept_default();
    if r.method == "GET" || r.method == "HEAD" {
        r.body_b64.clear();
    }
    Ok(r)
}

// Native::SwChain — a chain the host runs (a script, a style sheet or an image the parser or a module graph waits on, a
// worker's `importScripts()` or module, answered in place): `SwChain.new(params)` of `Native.sw_request`'s params, its
// `client` (`[URL, origin, ancestors, referrer source, CSP check]`: fetch_request.rs `swRequestClient`, worker_records.rs
// `worker_request_client`) and whether its consumer takes `binary` bytes or text — or, of `kind` `import`, the response
// the import judges itself (`Consumer::Import`: its status, headers and text, no URL or MIME type);
// `#wire` the request of its first hop; `#take(reply)` what the worker's reply to a hop (its JSON) comes to — the request
// of the next hop (a String), the answer its consumer takes (a Hash: `consumer_answer`), or nil where the worker let the
// request through; `#fallthrough` the request the network is sent of the hop the worker let through, JSON, nil at its
// first (`swChainFallthrough`) — and `#network(response)` the answer of the network's response to it (`rack_fetch`'s
// Hash, nil or a body cut short a network error).
#[magnus::wrap(class = "Capybara::Simulated::Native::SwChain", free_immediately)]
pub(crate) struct RbSwChain {
    chain: std::cell::RefCell<SwChain>,
    consumer: Consumer,
    // How the worker's rules routed its last hop (sw_router.rs `Routed`), on the wire.
    routed: std::cell::RefCell<Option<String>>,
}
// The client of a chain the host runs, as `SwChain.new` takes it.
type RequestClient = (String, String, Vec<Option<String>>, Option<String>, Option<u64>);
// Who takes a chain's answer (`RbSwChain::consumer_answer`): a subresource that reads its text, one that reads its bytes,
// or a worker's `importScripts()`, which judges the response an opaque one hides itself (worker_import.rs).
#[derive(Clone, Copy, PartialEq)]
enum Consumer {
    Text,
    Binary,
    Import,
}
impl RbSwChain {
    fn new(ruby: &Ruby, params: RHash) -> Result<Self, Error> {
        let (client, csp) = match Option::<RequestClient>::try_convert(params.aref::<_, Value>(ruby.to_symbol("client"))?)? {
            Some((url, origin, ancestors, _, csp)) => (Some((url, origin, ancestors)), csp),
            None => (None, None),
        };
        let consumer = if Option::<String>::try_convert(params.aref::<_, Value>(ruby.to_symbol("kind"))?)?.as_deref() == Some("import") {
            Consumer::Import
        } else if params.aref::<_, Value>(ruby.to_symbol("binary"))?.to_bool() {
            Consumer::Binary
        } else {
            Consumer::Text
        };
        let mut request = request_of(ruby, params)?;
        let origin = client.as_ref().map(|c| c.1.clone()).unwrap_or_default();
        request.client = client;
        Ok(RbSwChain { chain: std::cell::RefCell::new(SwChain::new(request, origin, csp)), consumer, routed: std::cell::RefCell::default() })
    }
    fn wire(&self) -> String {
        self.chain.borrow().request.wire()
    }
    // (…a reply that is none or no JSON as one that lets the request through: the worker gave no answer)
    fn take(ruby: &Ruby, rb_self: &Self, reply: Option<magnus::RString>) -> Result<Value, Error> {
        let reply = WireReply::of(reply);
        rb_self.routed.replace(reply.as_ref().and_then(WireReply::routed));
        let Some(reply) = reply.filter(|r| !r.given("fallthrough")) else { return Ok(ruby.qnil().as_value()) };
        if reply.given("networkError") {
            return Ok(blocked(ruby)?.as_value());
        }
        let mut answer = WorkerAnswer::of_reply(ruby, &reply)?;
        let location = header_text(answer.headers, "location")?;
        let policy = header_text(answer.headers, "referrer-policy")?;
        let response = crate::fetch_rules::WorkerResponse {
            status: answer.status.unwrap_or(200),
            response_type: if answer.response_type.is_empty() { "default" } else { &answer.response_type },
            url: &answer.url,
            redirected: answer.redirected,
            location: location.as_deref(),
            referrer_policy: policy.as_deref(),
        };
        let step = rb_self.chain.borrow_mut().answer(&response, answer.render.as_ref().map_or("", |r| &r.url));
        match step {
            ChainStep::Follow(wire) => Ok(ruby.str_new(&wire).as_value()),
            // (…a response to a request it followed redirects to a redirected one, of the hop's URL where it names none)
            ChainStep::Answer(hops, hop_url) => {
                if hops > 0 {
                    answer.redirected = true;
                    if answer.url.is_empty() {
                        answer.url = hop_url;
                    }
                }
                let out = rb_self.consumer_answer(ruby, answer)?;
                // (…what tells its entry of them: resource_timing.rs `entry_op`)
                if hops > 0 {
                    out.aset("redirected", true)?;
                }
                Ok(out.as_value())
            }
            ChainStep::OpaqueRedirect(_) | ChainStep::Fail(_) => Ok(blocked(ruby)?.as_value()),
        }
    }
    fn network(ruby: &Ruby, rb_self: &Self, response: Option<RHash>) -> Result<RHash, Error> {
        let Some(response) = response else { return blocked(ruby) };
        let field = |key: &str| -> Result<Option<Value>, Error> { Ok(response.aref::<_, Option<Value>>(key)?.filter(|v| !v.is_nil())) };
        if field("body_error")?.is_some_and(|v| v.to_bool()) {
            return blocked(ruby);
        }
        let bytes = |key: &str| -> Result<Option<Vec<u8>>, Error> { Ok(field(key)?.map(magnus::RString::try_convert).transpose()?.map(crate::fetch_rules::ruby_bytes)) };
        let url = field("url")?.map(String::try_convert).transpose()?.filter(|u| !u.is_empty());
        let render_status = field("render_status")?.map(|s| s.funcall::<_, _, i64>("to_i", ())).transpose()?.map(|s| s as u32);
        let render = match bytes("opaque_render")? {
            render if render.is_some() || render_status.is_some() => Some(Render {
                bytes: render.unwrap_or_default(),
                status: render_status,
                content_type: field("render_ct")?.map(String::try_convert).transpose()?,
                nosniff: field("render_nosniff")?.map(String::try_convert).transpose()?,
                url: field("render_url")?.map(String::try_convert).transpose()?.unwrap_or_default(),
            }),
            _ => None,
        };
        let answer = WorkerAnswer {
            status: Some(field("status")?.map_or(Ok(0), |s| s.funcall::<_, _, i64>("to_i", ()))? as u32),
            response_type: field("type")?.map(String::try_convert).transpose()?.unwrap_or_else(|| "basic".to_owned()),
            url: url.unwrap_or_else(|| rb_self.chain.borrow().request.url.clone()),
            redirected: true,
            headers: field("headers")?.map(RHash::try_convert).transpose()?.unwrap_or_else(|| ruby.hash_new()),
            tao: field("tao")?.map(String::try_convert).transpose()?,
            body: match bytes("body_bytes")? {
                Some(body) => body,
                None => bytes("body")?.unwrap_or_default(),
            },
            render,
        };
        let out = rb_self.consumer_answer(ruby, answer)?;
        // (…what tells its entry it came over the network: resource_timing.rs `entry_op`)
        for key in ["timing", "encoded"] {
            if let Some(told) = field(key)? {
                out.aset(key, told)?;
            }
        }
        Ok(out)
    }
    // The answer a subresource's consumer takes of a worker's `answer` to it, its request's mode, destination and
    // integrity metadata the chain's: `{blocked: true}` for a response Fetch does not let answer the request in its mode
    // (HTTP fetch step 5.5); `{blocked: true}` with the facts of a response that is one but its consumer cannot use —
    // one of a status a classic script or a style sheet takes as a failure, an opaque one's by the status it hides (which
    // a Resource Timing entry reports: fetch_rules.rs `sw_subresource_usable`); else the response's facts — its type, its
    // status (an opaque one's 0), its Content-Type (which a module script's MIME check reads, and a style sheet's) and its
    // headers — an opaque one's Content-Type and `X-Content-Type-Options` those of the response it hides, which Fetch's
    // `nosniff` check and a style sheet's type check read as the network's (HTML "process the linked resource": its
    // Content-Type metadata) — with its bytes `bytes` for a binary consumer (a classic script, a font, an image, a
    // video: the UTF-8 text funnel would mangle what is no UTF-8), else its text `body`, UTF-8 decoded, and under
    // integrity metadata `body_bytes`, the bytes a digest is of, and its `Referrer-Policy`, a style sheet's policy; its
    // URL ('' for a constructed one's), a style sheet's location. An opaque one's bytes those of the private render
    // channel, which a no-cors consumer executes, applies or paints.
    // A worker's import takes the facts its own checks read of the response an opaque one hides — HTML "fetch a classic
    // worker-imported script" judges the unsafe response: its status, its Content-Type alone of its headers — and its text.
    fn consumer_answer(&self, ruby: &Ruby, answer: WorkerAnswer) -> Result<RHash, Error> {
        let chain = self.chain.borrow();
        let (mode, destination, integrity) = (&chain.request.mode, &chain.request.destination, &chain.request.integrity);
        let response_type = if answer.response_type.is_empty() { "default" } else { &answer.response_type };
        if !crate::fetch_rules::service_worker_response_allowed(mode, "follow", response_type, answer.redirected) {
            return blocked(ruby);
        }
        let opaque = answer.response_type == "opaque";
        let status = if opaque { 0 } else { answer.status.unwrap_or(200) };
        let unsafe_status = if opaque { answer.render.as_ref().and_then(|r| r.status).unwrap_or(200) } else { status };
        let out = ruby.hash_new();
        out.aset("type", answer.response_type.as_str())?;
        out.aset("tao", answer.tao.as_deref())?;
        if self.consumer == Consumer::Import {
            let (headers, bytes) = match answer.render {
                Some(render) if opaque => (hidden_headers(ruby, &render)?, render.bytes),
                _ => (answer.headers, answer.body),
            };
            out.aset("status", unsafe_status)?;
            out.aset("headers", headers)?;
            out.aset("body", String::from_utf8_lossy(&bytes).as_ref())?;
            return Ok(out);
        }
        out.aset("status", status)?;
        let headers = match answer.render.as_ref() {
            Some(render) if opaque => hidden_headers(ruby, render)?,
            _ => answer.headers,
        };
        out.aset("contentType", header_text(headers, "content-type")?.unwrap_or_default())?;
        out.aset("headers", headers)?;
        if !crate::fetch_rules::sw_subresource_usable(destination, mode, response_type, answer.redirected, unsafe_status) {
            out.aset("blocked", true)?;
            return Ok(out);
        }
        let bytes = match answer.render {
            Some(render) if answer.body.is_empty() => render.bytes,
            _ => answer.body,
        };
        out.aset("url", answer.url)?;
        if self.consumer == Consumer::Binary {
            out.aset("bytes", ruby.str_from_slice(&bytes))?;
            return Ok(out);
        }
        out.aset("body", String::from_utf8_lossy(&bytes).as_ref())?;
        if !integrity.is_empty() {
            out.aset("body_bytes", ruby.str_from_slice(&bytes))?;
        }
        out.aset("referrerPolicy", header_text(answer.headers, "referrer-policy")?)?;
        Ok(out)
    }
    fn fallthrough(&self) -> Option<String> {
        self.chain.borrow().network_request()
    }
    // #routed -> how the worker's rules routed its last hop, nil for a worker of no rules.
    fn routed(&self) -> Option<String> {
        self.routed.borrow().clone()
    }
}
// The headers of the response an opaque answer hides that its consumer's checks read: its Content-Type and
// `X-Content-Type-Options`.
fn hidden_headers(ruby: &Ruby, render: &Render) -> Result<RHash, Error> {
    let headers = ruby.hash_new();
    headers.aset("content-type", render.content_type.clone().unwrap_or_default())?;
    if let Some(nosniff) = render.nosniff.as_deref().filter(|n| !n.is_empty()) {
        headers.aset("x-content-type-options", nosniff)?;
    }
    Ok(headers)
}
// `{blocked: true}`: none that is a response its consumer may use.
fn blocked(ruby: &Ruby) -> Result<RHash, Error> {
    let out = ruby.hash_new();
    out.aset("blocked", true)?;
    Ok(out)
}
// A header's value in `headers` (the host's Hash: a name in any case, a value a String or Rack 3's Array of them, joined
// by commas), none for none.
fn header_text(headers: RHash, name: &str) -> Result<Option<String>, Error> {
    let mut found = None;
    headers.foreach(|key: Value, value: Value| {
        let key: String = key.funcall("to_s", ())?;
        if !key.eq_ignore_ascii_case(name) {
            return Ok(ForEach::Continue);
        }
        found = Some(match magnus::RArray::from_value(value) {
            Some(list) => list.into_iter().map(|v| v.funcall::<_, _, String>("to_s", ())).collect::<Result<Vec<_>, _>>()?.join(","),
            None => value.funcall("to_s", ())?,
        });
        Ok(ForEach::Stop)
    })?;
    Ok(found)
}
// A worker's reply to a fetch event as the host's waiter has it (response-wire.js `serializeResponseWire`, or a mark —
// `fallthrough`, `networkError` — of no response), read once; none where no worker replied or the reply is no JSON.
pub(crate) struct WireReply(Json);
impl WireReply {
    pub(crate) fn of(reply: Option<magnus::RString>) -> Option<Self> {
        // SAFETY: the bytes are parsed before any Ruby code runs.
        reply.and_then(|r| Self::parsed(unsafe { r.as_slice() }))
    }
    pub(crate) fn parsed(reply: &[u8]) -> Option<Self> {
        serde_json::from_slice(reply).ok().map(WireReply)
    }
    // Whether it holds `key`, other than as null or false.
    pub(crate) fn given(&self, key: &str) -> bool {
        self.0.get(key).is_some_and(|v| !v.is_null() && *v != Json::Bool(false))
    }
    pub(crate) fn text(&self, key: &str) -> &str {
        self.0.get(key).and_then(Json::as_str).unwrap_or_default()
    }
    pub(crate) fn number(&self, key: &str) -> Option<u32> {
        self.0.get(key).and_then(Json::as_u64).map(|n| n as u32)
    }
    pub(crate) fn bytes(&self, key: &str) -> Option<Vec<u8>> {
        self.0.get(key).and_then(Json::as_str).and_then(|b| data_url::forgiving_base64::decode_to_vec(b.as_bytes()).ok())
    }
    // Its type, `default` for none given (a constructed response's), and whether its URL list is more than one.
    pub(crate) fn response_type(&self) -> &str {
        Some(self.text("type")).filter(|t| !t.is_empty()).unwrap_or("default")
    }
    // How the worker's rules routed the request it answers (sw_router.rs `Routed`), none where it has none.
    pub(crate) fn routed(&self) -> Option<String> {
        self.0.get("routed").and_then(Json::as_str).map(str::to_owned)
    }
    pub(crate) fn redirected(&self) -> bool {
        self.0.get("redirected") == Some(&Json::Bool(true))
    }
    // Its header `name` (lowercase), its fields combined, as its header list has them where it carries one, else its
    // combined headers; None for none.
    pub(crate) fn header(&self, name: &str) -> Option<String> {
        match (self.0.get("header_list"), self.0.get("headers")) {
            (Some(Json::Array(list)), _) => {
                let fields: Vec<&str> = list
                    .iter()
                    .filter_map(|pair| match pair.as_array().map(Vec::as_slice) {
                        Some([Json::String(n), Json::String(value)]) if n.eq_ignore_ascii_case(name) => Some(value.as_str()),
                        _ => None,
                    })
                    .collect();
                (!fields.is_empty()).then(|| fields.join(", "))
            }
            (_, Some(Json::Object(headers))) => headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).and_then(|(_, v)| v.as_str()).map(str::to_owned),
            _ => None,
        }
    }
    // Its distinct Location fields, as its header list has them field by field where a redirect's carries one
    // (`header_list`), else of its combined headers.
    pub(crate) fn locations(&self) -> Vec<Vec<u8>> {
        let mut out: Vec<Vec<u8>> = Vec::new();
        let mut add = |value: &str| {
            let field = value.as_bytes().to_vec();
            if !out.contains(&field) {
                out.push(field);
            }
        };
        match (self.0.get("header_list"), self.0.get("headers")) {
            (Some(Json::Array(list)), _) => {
                for pair in list {
                    if let Some([Json::String(name), Json::String(value)]) = pair.as_array().map(Vec::as_slice) {
                        if name.eq_ignore_ascii_case("location") {
                            add(value);
                        }
                    }
                }
            }
            (_, Some(Json::Object(headers))) => {
                if let Some((_, Json::String(value))) = headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("location")) {
                    add(value);
                }
            }
            _ => {}
        }
        out
    }
}

// A worker's answer to a hop as the host reads it: its reply (`WireReply`) — or the network's response at a hop it let
// through, in that shape: its status (none given: 200), type, URL, whether it was redirected, its headers, its bytes,
// and an opaque one's on the private render channel.
struct WorkerAnswer {
    status: Option<u32>,
    response_type: String,
    url: String,
    redirected: bool,
    headers: RHash,
    // (…its network response's `Timing-Allow-Origin`, which its headers may hide: what a Resource Timing entry is timed by)
    tao: Option<String>,
    body: Vec<u8>,
    render: Option<Render>,
}
// …an opaque response's real bytes, status, Content-Type, `X-Content-Type-Options` and URL.
struct Render {
    bytes: Vec<u8>,
    status: Option<u32>,
    content_type: Option<String>,
    nosniff: Option<String>,
    url: String,
}
impl WorkerAnswer {
    fn of_reply(ruby: &Ruby, reply: &WireReply) -> Result<Self, Error> {
        let headers = ruby.hash_new();
        if let Some(Json::Object(given)) = reply.0.get("headers") {
            for (name, value) in given {
                match value {
                    Json::String(value) => headers.aset(name.as_str(), value.as_str())?,
                    other => headers.aset(name.as_str(), other.to_string())?,
                }
            }
        }
        Ok(WorkerAnswer {
            status: reply.number("status"),
            response_type: reply.text("type").to_owned(),
            url: reply.text("url").to_owned(),
            redirected: reply.redirected(),
            headers,
            tao: reply.given("tao").then(|| reply.text("tao").to_owned()),
            body: reply.bytes("body_b64").unwrap_or_default(),
            // (…an empty body's none of bytes, but its status still)
            render: (reply.given("render_b64") || reply.given("render_status")).then(|| Render {
                bytes: reply.bytes("render_b64").unwrap_or_default(),
                status: reply.number("render_status"),
                content_type: Some(reply.text("render_ct").to_owned()),
                nosniff: Some(reply.text("render_nosniff").to_owned()),
                url: reply.text("render_url").to_owned(),
            }),
        })
    }
}
// Capybara::Simulated::Native.sw_navigation_answer(reply, from_network) -> what a navigation takes of its service
// worker's reply `reply` (its JSON) — or of the network leg a race-network-and-fetch-handler route won with
// (`from_network`): nil where the worker let the request through, or gave no reply that is JSON (the navigation's own
// network fetch then); false for a network error — `Response.error()`, or a response HTTP fetch does not let answer a
// request of mode `navigate` and redirect mode `manual` (step 5.5: an opaque one, a redirected one; the network leg is the
// network's own answer, which followed its own redirects); else the response `[status, headers, bytes, URL]` (the URL nil
// for none the worker's response has) — its header list
// where the wire carries one (a redirect's, whose Location fields the combined headers would make one: response-wire.js
// `header_list`), its status 200 where it gives none. An opaque redirect's is its real redirect, which its filtered
// surface hides, carried on the private wire fields (response_wire.rs `opaque_redirect_wire`): its status, Location and policy,
// which the navigation follows as any redirect, through interception again; or, a redirect status with no Location, its
// body, which commits as the document at the request's URL (Chrome's: navigation-redirect "No location redirect").
pub(crate) fn navigation_answer_for_ruby(ruby: &Ruby, reply: Option<magnus::RString>, from_network: bool) -> Result<Value, Error> {
    let Some(reply) = WireReply::of(reply) else { return Ok(ruby.qnil().as_value()) };
    if !from_network && reply.given("fallthrough") {
        return Ok(ruby.qnil().as_value());
    }
    if reply.given("networkError") || !from_network && !crate::fetch_rules::service_worker_response_allowed("navigate", "manual", reply.response_type(), reply.redirected()) {
        return Ok(ruby.qfalse().as_value());
    }
    let (status, headers, body) = if reply.response_type() == "opaqueredirect" {
        let status = reply.number("redirect_status").unwrap_or(0);
        match Some(reply.text("redirect_loc")).filter(|l| !l.is_empty()) {
            Some(location) => (status, serde_json::json!({"location": location, "referrer-policy": reply.text("redirect_policy")}), None),
            None => (status, serde_json::json!({"content-type": reply.text("redirect_ct")}), reply.bytes("render_b64")),
        }
    } else {
        let headers = ["header_list", "headers"].into_iter().find_map(|k| reply.0.get(k).filter(|h| !h.is_null())).cloned();
        (reply.number("status").unwrap_or(200), headers.unwrap_or_else(|| Json::Object(Map::new())), reply.bytes("body_b64"))
    };
    let url = Some(reply.text("url")).filter(|url| !url.is_empty() && !from_network && reply.response_type() != "opaqueredirect");
    let out = ruby.ary_new_capa(4);
    out.push(status)?;
    out.push(ruby_of(ruby, &headers)?)?;
    out.push(ruby.str_from_slice(&body.unwrap_or_default()))?;
    out.push(url)?;
    Ok(out.as_value())
}

// Capybara::Simulated::Native.sw_answer_times(reply) -> when the fetch event of a navigation its worker's `reply` answers
// was dispatched, and when the head of the answer and the whole of it came (workers.js `swDispatchFetch`'s `t`), empty for
// a reply that has none.
fn answer_times_for_ruby(reply: Option<magnus::RString>) -> Vec<f64> {
    let times = WireReply::of(reply).and_then(|reply| reply.0.get("t").and_then(Json::as_array).cloned()).unwrap_or_default();
    times.iter().filter_map(Json::as_f64).collect()
}

// Capybara::Simulated::Native.sw_answer_routed(reply) -> how the worker's rules routed the request its `reply` answers.
fn answer_routed_for_ruby(reply: Option<magnus::RString>) -> Option<String> {
    WireReply::of(reply).and_then(|reply| reply.routed())
}

// Capybara::Simulated::Native.race_leg_wire(response) -> the network leg of a race-network-and-fetch-handler route
// (`rack_fetch`'s Hash) as a worker's reply carries a response, JSON (response-wire.js `rawFromWire` takes it back): its
// fields as they are, its bytes base64 — its text's where the Hash holds no bytes beside it (a pure-ASCII text body) —
// an opaque one's real bytes on the private render channel, its type `basic` where it names none.
pub(crate) fn race_leg_wire_for_ruby(response: RHash) -> Result<String, Error> {
    let mut o = Map::new();
    let (mut bytes, mut text, mut render) = (None, None, None);
    response.foreach(|key: Value, value: Value| {
        let key: String = key.funcall("to_s", ())?;
        match key.as_str() {
            "body_bytes" if !value.is_nil() => bytes = Some(crate::fetch_rules::ruby_bytes(magnus::RString::try_convert(value)?)),
            "opaque_render" if !value.is_nil() => render = Some(crate::fetch_rules::ruby_bytes(magnus::RString::try_convert(value)?)),
            // (…nor what a network response's entry is timed by: a worker's answer, as the client has it)
            "body_bytes" | "opaque_render" | "timing" => {}
            _ => {
                if key == "body" {
                    text = Some(crate::fetch_rules::ruby_bytes(value.funcall("to_s", ())?));
                }
                o.insert(key, json_of(value)?);
            }
        }
        Ok(ForEach::Continue)
    })?;
    if o.get("type").is_none_or(Json::is_null) {
        o.insert("type".into(), Json::from("basic"));
    }
    o.insert("routed".into(), Json::from(crate::sw_router::Routed::RACED.wire()));
    o.insert("body_b64".into(), Json::from(crate::data_url::base64_encode(&bytes.or(text).unwrap_or_default())));
    if let Some(render) = render {
        o.insert("render_b64".into(), Json::from(crate::data_url::base64_encode(&render)));
    }
    Ok(Json::Object(o).to_string())
}

// A Ruby value as JSON: a Hash an object of its keys' texts, an Array an array, a String its text (its bytes UTF-8 decoded),
// a Symbol its name, a number, true, false or nil as itself.
fn json_of(value: Value) -> Result<Json, Error> {
    if value.is_nil() {
        return Ok(Json::Null);
    }
    if magnus::value::Qtrue::from_value(value).is_some() || magnus::value::Qfalse::from_value(value).is_some() {
        return Ok(Json::Bool(value.to_bool()));
    }
    if let Some(hash) = RHash::from_value(value) {
        let mut o = Map::new();
        hash.foreach(|k: Value, v: Value| {
            o.insert(k.funcall("to_s", ())?, json_of(v)?);
            Ok(ForEach::Continue)
        })?;
        return Ok(Json::Object(o));
    }
    if let Some(list) = magnus::RArray::from_value(value) {
        return Ok(Json::Array(list.into_iter().map(json_of).collect::<Result<_, _>>()?));
    }
    if let Some(n) = magnus::Integer::from_value(value) {
        return Ok(Json::from(n.to_i64()?));
    }
    if let Some(f) = magnus::Float::from_value(value) {
        return Ok(Json::from(f.to_f64()));
    }
    let text = crate::fetch_rules::ruby_bytes(value.funcall("to_s", ())?);
    Ok(Json::from(String::from_utf8_lossy(&text).into_owned()))
}
// …and JSON as a Ruby value: an object a Hash of String keys, an array an Array, a string a UTF-8 String, a number an
// Integer where it is one, else a Float.
fn ruby_of(ruby: &Ruby, json: &Json) -> Result<Value, Error> {
    Ok(match json {
        Json::Null => ruby.qnil().as_value(),
        Json::Bool(b) => b.into_value_with(ruby),
        Json::Number(n) => match n.as_i64() {
            Some(i) => i.into_value_with(ruby),
            None => n.as_f64().unwrap_or_default().into_value_with(ruby),
        },
        Json::String(s) => ruby.str_new(s).as_value(),
        Json::Array(list) => {
            let out = ruby.ary_new_capa(list.len());
            for item in list {
                out.push(ruby_of(ruby, item)?)?;
            }
            out.as_value()
        }
        Json::Object(o) => {
            let out = ruby.hash_new();
            for (k, v) in o {
                out.aset(k.as_str(), ruby_of(ruby, v)?)?;
            }
            out.as_value()
        }
    })
}

pub(crate) fn define(native: magnus::RModule, ruby: &Ruby) -> Result<(), Error> {
    native.define_module_function("sw_navigation_answer", magnus::function!(navigation_answer_for_ruby, 2))?;
    native.define_module_function("sw_answer_times", magnus::function!(answer_times_for_ruby, 1))?;
    native.define_module_function("sw_answer_routed", magnus::function!(answer_routed_for_ruby, 1))?;
    native.define_module_function("race_leg_wire", magnus::function!(race_leg_wire_for_ruby, 1))?;
    let class = native.define_class("SwChain", ruby.class_object())?;
    class.define_singleton_method("new", magnus::function!(RbSwChain::new, 1))?;
    class.define_method("wire", magnus::method!(RbSwChain::wire, 0))?;
    class.define_method("take", magnus::method!(RbSwChain::take, 1))?;
    class.define_method("network", magnus::method!(RbSwChain::network, 1))?;
    class.define_method("fallthrough", magnus::method!(RbSwChain::fallthrough, 0))?;
    class.define_method("routed", magnus::method!(RbSwChain::routed, 0))?;
    Ok(())
}

// A controlled client's request through its service worker, hop by hop (Fetch "HTTP fetch" over Handle Fetch, then
// "HTTP-redirect fetch"): each hop's request the worker's `fetch` event's to answer, its mode and redirect mode deciding
// what the answer does (fetch_rules.rs `intercepted_hop`) — a redirect it follows is the next hop, its method, body and
// headers as "HTTP-redirect fetch" leaves them; a hop the worker falls through on goes to the network as the request
// stands at it. What the chain keeps between hops: the request at the hop (`request`), its client's origin, how many
// redirects it followed, whether it has been at another origin, its redirect-taint and the Sec-Fetch-Site it latched — and
// the URL the request was made for and its client's CSP list's check, which each redirect it follows, and the response the
// worker answers with, is asked of (csp.rs `RequestCheck`).
// Kept by the realm that made it (`Chains`), by number, until it ends — an answer, an opaque redirect, a network error,
// the network's — or its request is given up on.
pub(crate) struct SwChain {
    request: SwRequest,
    origin: String,
    hops: u32,
    crossed: bool,
    taint: crate::referrer::RedirectTaint,
    site: Option<String>,
    made_for: String,
    csp: Option<std::sync::Arc<crate::csp::RequestCheck>>,
}

#[derive(Default)]
pub(crate) struct Chains {
    next: u32,
    live: rustc_hash::FxHashMap<u32, SwChain>,
}
impl Chains {
    // The chain of `request`, its client of origin `origin`, its CSP list's check numbered `csp`: its number.
    pub(crate) fn begin(&mut self, request: SwRequest, origin: String, csp: Option<u64>) -> u32 {
        self.next += 1;
        self.live.insert(self.next, SwChain::new(request, origin, csp));
        self.next
    }
}

// What the worker's answer to a hop does: answers the request (its `hops` and the hop's URL, which a response with no URL
// list takes), an opaque redirect of the hop's URL, the next hop's request, or a network error, and why.
const REFUSED: &str = "refused by the client's Content Security Policy";
const MIXED: &str = "mixed content";
#[derive(Debug, PartialEq)]
pub(crate) enum ChainStep {
    Answer(u32, String),
    OpaqueRedirect(String),
    Follow(String),
    Fail(String),
}
impl SwChain {
    fn new(request: SwRequest, origin: String, csp: Option<u64>) -> Self {
        let made_for = request.url.clone();
        let mut chain = SwChain { request, origin, hops: 0, crossed: false, taint: Default::default(), site: None, made_for, csp: csp.and_then(crate::csp::request_check) };
        // (…one blocked is offered to no worker: fetch_request.rs)
        if let Verdict::Upgraded(url) = chain.mixed_content(&chain.request.url) {
            chain.request.url = url;
        }
        chain
    }
    // What a hop to `url` is as mixed content, which Fetch's "main fetch" judges before a worker is offered it.
    fn mixed_content(&self, url: &str) -> Verdict {
        let ancestors = self.request.client.iter().flat_map(|(_, _, ancestors)| ancestors.iter().flatten().map(String::as_str));
        let upgrading = self.csp.as_ref().and_then(|csp| csp.upgrades);
        crate::mixed_content::judge(url, &self.request.destination, std::iter::once(self.origin.as_str()).chain(ancestors), upgrading)
    }
    // …the request the network is sent of the hop the worker let through — nil at its first, the request as it was made —
    // as the host takes a request (browser.rb `rack_fetch_request`), JSON: its method, URL, headers, modes, its referrer as
    // determined for the hop and its policy, the redirect-taint and the Sec-Fetch-Site its chain latched (its origin
    // "null" past "same-origin", its cookies cross-site at "cross-site": fetch_plan.rs), its URL list past one
    // (`redirectedFrom`, its first), its origin, its destination and its client, its CSP check among it.
    pub(crate) fn network_request(&self) -> Option<String> {
        if self.hops == 0 {
            return None;
        }
        let r = &self.request;
        let headers: Map<String, Json> = r.headers.iter().map(|(n, v)| (n.clone(), Json::from(v.as_str()))).collect();
        let mut o = Map::new();
        for (key, value) in [("method", &r.method), ("url", &r.url), ("mode", &r.mode), ("credentials", &r.credentials), ("redirect", &r.redirect), ("cache", &r.cache), ("referrerPolicy", &r.referrer_policy), ("dest", &r.destination)] {
            o.insert(key.into(), Json::from(value.as_str()));
        }
        o.insert("headers".into(), Json::Object(headers));
        o.insert("referrer".into(), r.referrer.as_deref().map_or(Json::Null, Json::from));
        o.insert("redirectTaint".into(), Json::from(self.taint.name()));
        o.insert("originNull".into(), Json::Bool(self.taint != crate::referrer::RedirectTaint::SameOrigin));
        o.insert("siteSeed".into(), self.site.as_deref().map_or(Json::Null, Json::from));
        o.insert("redirectedFrom".into(), Json::from(self.made_for.as_str()));
        o.insert("csp".into(), self.csp.as_ref().map_or(Json::Null, |check| Json::from(check.number)));
        // (…its origin its client's — the one its Sec-Fetch-Site measures from, not its referrer's: a style sheet's image
        // refers by the sheet's URL — none where the chain knows none, the network's own then)
        if let Some(origin) = r.initiator.as_deref().or(Some(self.origin.as_str())).filter(|o| !o.is_empty()) {
            o.insert("initiator".into(), Json::from(origin));
        }
        if let Some((url, origin, ancestors)) = &r.client {
            o.insert("clientUrl".into(), Json::from(url.as_str()));
            o.insert("clientOrigin".into(), Json::from(origin.as_str()));
            o.insert("ancestors".into(), Json::Array(ancestors.iter().map(|a| a.as_deref().map_or(Json::Null, Json::from)).collect()));
        }
        Some(Json::Object(o).to_string())
    }
    // …the worker's `response` to the hop — `hidden` the URL of the one an opaque one hides ('' none), which its client's
    // Content Security Policy is asked of (Fetch "main fetch": "should internalResponse to request be blocked").
    pub(crate) fn answer(&mut self, response: &crate::fetch_rules::WorkerResponse<'_>, hidden: &str) -> ChainStep {
        use crate::fetch_rules::{intercepted_hop, request_body_header, HopOutcome, InterceptedHop};
        let r = &self.request;
        let hop = InterceptedHop {
            mode: &r.mode,
            redirect_mode: r.redirect_mode(),
            url: &r.url,
            method: r.method.as_bytes(),
            request_origin: &self.origin,
            crossed: self.crossed,
            taint: self.taint,
            hops: self.hops,
            body_streamed: r.body_streamed,
        };
        let from = if response.url.is_empty() { hidden } else { response.url };
        match intercepted_hop(&hop, response) {
            HopOutcome::Answer if self.csp.as_ref().is_some_and(|csp| csp.blocks_response(&self.made_for, from, &r.destination, self.hops > 0)) => {
                ChainStep::Fail(REFUSED.to_owned())
            }
            HopOutcome::Answer => ChainStep::Answer(self.hops, r.url.clone()),
            HopOutcome::OpaqueRedirect => ChainStep::OpaqueRedirect(r.url.clone()),
            HopOutcome::Fail(why) => ChainStep::Fail(why),
            HopOutcome::Follow(next, _) if self.csp.as_ref().is_some_and(|csp| csp.blocks_redirect(&self.made_for, &next.url, &r.destination)) => {
                ChainStep::Fail(REFUSED.to_owned())
            }
            HopOutcome::Follow(mut next, crossed) => {
                match self.mixed_content(&next.url) {
                    Verdict::Allowed => {}
                    Verdict::Upgraded(url) => next.url = url,
                    Verdict::Blocked => return ChainStep::Fail(MIXED.to_owned()),
                }
                // (…the Sec-Fetch-Site latch with this hop's URL in it, measured from the request's origin)
                let site = crate::referrer::wider_site(self.site.as_deref(), crate::referrer::fetch_site(&self.origin, &self.request.url));
                self.site = Some(site.to_owned());
                let r = &mut self.request;
                r.headers.retain(|(name, _)| {
                    !(next.to_get && request_body_header(name.as_bytes()) || next.drop_authorization && name.eq_ignore_ascii_case("authorization"))
                });
                if next.to_get {
                    "GET".clone_into(&mut r.method);
                    r.body_b64.clear();
                    r.body_streamed = false;
                }
                r.url = next.url;
                // (…its referrer policy the redirect's where it names one — HTTP-redirect fetch "set request's referrer
                // policy on redirect" — and its referrer determined again for the hop, of the one it had: main fetch step 9,
                // every pass)
                if let Some(policy) = response.referrer_policy.and_then(crate::url_ops::policy_of_header) {
                    policy.clone_into(&mut r.referrer_policy);
                }
                if let Some(last) = r.referrer.clone().filter(|s| !s.is_empty()) {
                    let policy = r.referrer_policy.clone();
                    r.refer(&policy, &last);
                }
                self.hops += 1;
                self.crossed = crossed;
                self.taint = next.taint;
                ChainStep::Follow(r.wire())
            }
        }
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "swChainStart", chain_start_op);
    crate::dom::register(scope, ns, "swChainAnswer", chain_answer_op);
    crate::dom::register(scope, ns, "swChainFallthrough", chain_fallthrough_op);
    crate::dom::register(scope, ns, "swChainDrop", chain_drop_op);
}

// The calling realm's chains, `f` asked of them.
fn chains<T>(scope: &mut v8::PinScope<'_, '_>, f: impl FnOnce(&mut Chains) -> T) -> Option<T> {
    let cid = crate::dom::realm_id(scope);
    crate::dom::realm(scope, cid).realm_state_mut(cid).map(|s| f(&mut s.sw_chains))
}
fn string<'s>(scope: &mut v8::PinScope<'s, '_>, s: &str) -> v8::Local<'s, v8::Value> {
    v8::String::new(scope, s).map_or_else(|| v8::undefined(scope).into(), Into::into)
}

// __dom.swChainStart(chain, bodyB64, clientId) -> the request of the chain's first hop as the worker's fetch event takes it
// (the wire), its body `bodyB64` (none for a GET or a HEAD) and its client's id `clientId`; undefined for a chain gone.
fn chain_start_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let body = args.get(1).to_rust_string_lossy(scope);
    let client = args.get(2).to_rust_string_lossy(scope);
    let wire = chains(scope, |c| {
        let r = &mut c.live.get_mut(&id)?.request;
        if r.method != "GET" && r.method != "HEAD" {
            r.body_b64 = body;
        }
        r.client_id = client;
        Some(r.wire())
    });
    if let Some(Some(wire)) = wire {
        rv.set(string(scope, &wire));
    }
}

// __dom.swChainAnswer(chain, status, type, url, redirected, location, referrerPolicy, hidden) -> what the worker's response to the
// chain's hop does (`SwChain::answer`; `location` its Location header, `referrerPolicy` its Referrer-Policy, null for
// none; `hidden` the URL an opaque one hides): [0, hops, hop URL] it answers the request,
// [1, hop URL] an opaque redirect of the hop's URL answers it, [2, wire] the request of the next hop, [3, why] a network
// error. The chain ends but at a next hop; undefined for one gone.
fn chain_answer_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let response_type = args.get(2).to_rust_string_lossy(scope);
    let url = if args.get(3).is_null_or_undefined() { String::new() } else { args.get(3).to_rust_string_lossy(scope) };
    let hidden = args.get(7).to_rust_string_lossy(scope);
    let [location, policy] = [5, 6].map(|k| (!args.get(k).is_null_or_undefined()).then(|| args.get(k).to_rust_string_lossy(scope)));
    let response = crate::fetch_rules::WorkerResponse {
        status: args.get(1).uint32_value(scope).unwrap_or(0),
        response_type: if response_type.is_empty() { "default" } else { &response_type },
        url: &url,
        redirected: args.get(4).is_true(),
        location: location.as_deref(),
        referrer_policy: policy.as_deref(),
    };
    let Some(Some(step)) = chains(scope, |c| {
        let step = c.live.get_mut(&id)?.answer(&response, &hidden);
        if !matches!(step, ChainStep::Follow(_)) {
            c.live.remove(&id);
        }
        Some(step)
    }) else {
        return;
    };
    let items: Vec<v8::Local<v8::Value>> = match step {
        ChainStep::Answer(hops, url) => vec![v8::Integer::new(scope, 0).into(), v8::Integer::new_from_unsigned(scope, hops).into(), string(scope, &url)],
        ChainStep::OpaqueRedirect(url) => vec![v8::Integer::new(scope, 1).into(), string(scope, &url)],
        ChainStep::Follow(wire) => vec![v8::Integer::new(scope, 2).into(), string(scope, &wire)],
        ChainStep::Fail(why) => vec![v8::Integer::new(scope, 3).into(), string(scope, &why)],
    };
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// __dom.swChainFallthrough(chain) -> the worker fell through on the chain's hop, which goes to the network: undefined at
// its first hop — the request as it was made — else the request at the hop, as the host takes a request, JSON
// (`SwChain::network_request`). The chain ends.
fn chain_fallthrough_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let Some(Some(chain)) = chains(scope, |c| c.live.remove(&id)) else { return };
    if let Some(request) = chain.network_request() {
        rv.set(string(scope, &request));
    }
}

// __dom.swChainDrop(chain): the chain's request given up on.
fn chain_drop_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    chains(scope, |c| c.live.remove(&id));
}

// …and the text a byte string is.
pub(crate) fn byte_text(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wire_carries_what_is_given_and_a_referrer_even_none() {
        let mut r = SwRequest { method: "GET".into(), url: "https://a.test/x".into(), destination: "image".into(), ..SwRequest::default() };
        r.accept_default();
        r.refer("no-referrer", "https://a.test/page");
        let wire: Json = serde_json::from_str(&r.wire()).unwrap();
        assert_eq!(wire["headers"]["Accept"], crate::fetch_rules::default_accept("image"));
        assert_eq!(wire["referrer"], "");
        assert!(wire.get("mode").is_none());
        assert!(wire.get("keepalive").is_none());
    }

    #[test]
    fn the_wire_carries_its_client_as_the_network_judges_it() {
        let r = SwRequest { client: Some(("https://b.test/f".into(), "https://b.test".into(), vec![Some("https://a.test".into()), None])), ..SwRequest::default() };
        let wire: Json = serde_json::from_str(&r.wire()).unwrap();
        assert_eq!(wire["client"], serde_json::json!({"url": "https://b.test/f", "origin": "https://b.test", "ancestors": ["https://a.test", null]}));
        assert!(serde_json::from_str::<Json>(&SwRequest::default().wire()).unwrap().get("client").is_none());
    }

    #[test]
    fn an_accept_given_is_kept() {
        let mut r = SwRequest { headers: vec![("accept".into(), "text/x".into())], ..SwRequest::default() };
        r.accept_default();
        assert_eq!(r.headers, [("accept".to_owned(), "text/x".to_owned())]);
    }

    #[test]
    fn a_chain_follows_a_303_as_a_bodyless_get_and_fails_a_21st() {
        let request = SwRequest {
            method: "POST".into(),
            url: "https://a.test/form".into(),
            headers: vec![("Content-Type".into(), "text/plain".into()), ("X-Kept".into(), "1".into())],
            body_b64: "Ym9keQ==".into(),
            mode: "cors".into(),
            redirect: "follow".into(),
            referrer: Some("https://a.test/page?q".into()),
            referrer_policy: "strict-origin-when-cross-origin".into(),
            ..SwRequest::default()
        };
        let mut chains = Chains::default();
        let id = chains.begin(request, "https://a.test".into(), None);
        let chain = chains.live.get_mut(&id).unwrap();
        let redirect = |location| crate::fetch_rules::WorkerResponse { status: 303, response_type: "default", url: "https://a.test/form", redirected: false, location, referrer_policy: None };
        let ChainStep::Follow(wire) = chain.answer(&redirect(Some("/next")), "") else { panic!() };
        let wire: Json = serde_json::from_str(&wire).unwrap();
        assert_eq!((wire["method"].as_str(), wire["url"].as_str(), wire["body_b64"].as_str()), (Some("GET"), Some("https://a.test/next"), Some("")));
        assert!(wire["headers"].get("Content-Type").is_none());
        assert_eq!(wire["headers"]["X-Kept"], "1");
        assert_eq!(chain.site.as_deref(), Some("same-origin"));
        assert_eq!(wire["referrer"], "https://a.test/page?q");
        // (…a hop to another origin referred by its origin alone, as its policy has it)
        assert!(matches!(chain.answer(&redirect(Some("https://b.test/x")), ""), ChainStep::Follow(_)));
        assert_eq!(chain.request.referrer.as_deref(), Some("https://a.test/"));
        for _ in 2..20 {
            assert!(matches!(chain.answer(&redirect(Some("/next")), ""), ChainStep::Follow(_)));
        }
        assert_eq!(chain.answer(&redirect(Some("/next")), ""), ChainStep::Fail("exceeded 20 redirects".into()));
        let ok = crate::fetch_rules::WorkerResponse { status: 200, response_type: "default", url: "", redirected: false, location: None, referrer_policy: None };
        assert_eq!(chain.answer(&ok, ""), ChainStep::Answer(20, "https://a.test/next".into()));
    }

    #[test]
    fn a_referrer_is_the_one_its_policy_sends() {
        let mut r = SwRequest { url: "https://b.test/".into(), ..SwRequest::default() };
        r.refer("strict-origin-when-cross-origin", "https://a.test/p?q");
        assert_eq!(r.referrer.as_deref(), Some("https://a.test/"));
    }
}

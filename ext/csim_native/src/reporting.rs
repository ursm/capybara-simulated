// The Reporting API (https://w3c.github.io/reporting/), "document centered reporting": the endpoints a document's or a
// worker's response names (`Reporting-Endpoints`, §3.2) and a report on its way to one of them (§3.5) — a Content Security
// Policy violation's (csp.rs). What a page's script observes of its reports is the bindings' (reporting.js), the delivery
// the host's (report_delivery.rb), which makes the request this describes and joins the reports waiting for one endpoint
// in one body. The spec's own endpoint group header, `Report-To`, was never past a draft and is Chrome's alone: not read.

use std::cell::OnceCell;
use std::sync::atomic::{AtomicU64, Ordering};

use magnus::{Error, RHash, Ruby};

// A realm's, of the response its document or worker was made of: its header as it came, with the URL it is resolved
// against, and what that names — worked out as a report first asks.
#[derive(Default)]
pub(crate) struct Reporting {
    header: Option<(String, String)>,
    endpoints: OnceCell<Vec<Endpoint>>,
}
// An endpoint, by its name among its realm's and by a number no other has: what the host keeps of it (its reports still
// to be sent, whether it is gone).
struct Endpoint {
    name: String,
    url: String,
    number: u64,
}
static LAST: AtomicU64 = AtomicU64::new(0);

impl Reporting {
    pub(crate) fn of(header: Option<String>, url: &str) -> Reporting {
        Reporting { header: header.map(|h| (h, url.to_owned())), endpoints: OnceCell::new() }
    }
    // The endpoint named `name`, its URL and its number; none where the response named none so. (…`stand_in` whether the
    // driver's default host stands for the loopback one, where the app is served from: url_ops.rs `secure_top_level`)
    pub(crate) fn endpoint(&self, name: &str, stand_in: bool) -> Option<(String, u64)> {
        let (header, url) = self.header.as_ref()?;
        let endpoints = self.endpoints.get_or_init(|| process(header, url, stand_in));
        endpoints.iter().find(|e| e.name == name).map(|e| (e.url.clone(), e.number))
    }
}
// "Process reporting endpoints for response" (§3.3).
fn process(header: &str, base: &str, stand_in: bool) -> Vec<Endpoint> {
    let trusted = |url: &str| crate::url_ops::secure_top_level(url, stand_in);
    if !trusted(base) {
        return Vec::new();
    }
    let named = |(name, value): (&str, Option<&str>)| {
        let url = crate::structured_field::string_value(value?)?;
        let url = ada_url::Url::parse(&url, Some(base)).ok().map(|u| u.href().to_owned()).filter(|url| trusted(url))?;
        Some(Endpoint { name: name.to_owned(), url, number: LAST.fetch_add(1, Ordering::Relaxed) + 1 })
    };
    crate::structured_field::dictionary(header).unwrap_or_default().into_iter().filter_map(named).collect()
}

// A report the host sends of no realm's: to `url`, the endpoint of number `endpoint` where it is one's, its body `body`.
pub(crate) struct Outgoing {
    pub(crate) url: String,
    pub(crate) endpoint: Option<u64>,
    pub(crate) body: String,
}
// The Content-Type, the mode and the redirect mode of a report's request (Reporting §3.5.2) — a deprecated one's, a
// `report-uri`'s, of no endpoint (Content Security Policy §5.5).
pub(crate) fn request_facts(endpoint: Option<u64>) -> (&'static str, &'static str, &'static str) {
    match endpoint {
        Some(_) => ("application/reports+json", "cors", "follow"),
        None => ("application/csp-report", "no-cors", "error"),
    }
}
impl Outgoing {
    // …its request as the host takes one (fetch_request.rs `report_request`), of the document `document` that is not made, in
    // a frame of the documents `ancestors`: an endpoint's of the URL's origin, a `report-uri`'s of an opaque one.
    pub(crate) fn request_for_ruby(&self, ruby: &Ruby, document: &str, ancestors: &[Option<String>]) -> Result<RHash, Error> {
        let (content_type, mode, redirect) = request_facts(self.endpoint);
        let headers = ruby.hash_new();
        headers.aset("Content-Type", content_type)?;
        let request = ruby.hash_new();
        let origin = self.endpoint.and_then(|_| crate::referrer::http_origin(document)).unwrap_or_else(|| "null".to_owned());
        for (name, value) in [("method", "POST"), ("url", &self.url), ("mode", mode), ("credentials", "same-origin"), ("redirect", redirect), ("referrer", ""), ("dest", "report")] {
            request.aset(name, value)?;
        }
        request.aset("headers", headers)?;
        request.aset("originNull", origin == "null")?;
        request.aset("clientUrl", document)?;
        request.aset("clientOrigin", origin)?;
        request.aset("ancestors", ruby.ary_from_iter(ancestors.iter().cloned()))?;
        request.aset("endpoint", self.endpoint)?;
        Ok(request)
    }
}

// "Strip URL for use in reports" (§3.6, Content Security Policy §5.4): a URL of no HTTP(S) scheme its scheme alone; else
// without its fragment and its credentials.
pub(crate) fn strip_url(url: &str) -> String {
    let Ok(mut u) = ada_url::Url::parse(url, None) else { return url.to_owned() };
    let scheme = u.protocol().trim_end_matches(':').to_owned();
    if !matches!(scheme.as_str(), "http" | "https") {
        return scheme;
    }
    u.set_hash(None);
    let _ = u.set_username(None);
    let _ = u.set_password(None);
    u.href().to_owned()
}

// A report as its endpoint is sent it (§2.4 "Serialize reports"), its body the JSON text `body`, but for its age, which the
// host puts first as it sends it.
pub(crate) fn serialize(report_type: &str, url: &str, user_agent: &str, body: &str) -> String {
    let quoted = |s: &str| serde_json::Value::from(s).to_string();
    format!(r#"{{"type":{},"url":{},"user_agent":{},"body":{body}}}"#, quoted(report_type), quoted(url), quoted(user_agent))
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "reportUrl", report_url_op);
    crate::dom::register(scope, ns, "reportDelivery", report_delivery_op);
}

// __dom.reportUrl() -> the URL a report of the calling realm's is of (§2.3 "Generate a report").
fn report_url_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let url = strip_url(crate::dom::realm(scope, cid).location.href());
    rv.set(crate::subresource_obtain::text(scope, &url));
}

// __dom.reportDelivery(destination, type, body) -> [request, report]: the calling realm's report of `type`, its body the JSON
// text `body`, as the host sends it to the endpoint named `destination` — undefined where its response named none so.
fn report_delivery_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let [destination, report_type, body] = [0, 1, 2].map(|k| args.get(k).to_rust_string_lossy(scope));
    let arena = crate::dom::realm(scope, cid);
    let Some((endpoint, number)) = arena.reporting.endpoint(&destination, arena.loopback_stand_in(cid)) else { return };
    let report = serialize(&report_type, &strip_url(arena.location.href()), arena.navigator.user_agent(), &body);
    let request = crate::fetch_request::report_request(scope, cid, &endpoint, Some(number)).into();
    let report = crate::subresource_obtain::text(scope, &report);
    rv.set(v8::Array::new_with_elements(scope, &[request, report]).into());
}

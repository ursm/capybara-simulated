// A worker's main script fetch (HTML "fetch a classic worker script" / "fetch a module worker script graph": a
// same-origin GET, its redirects followed — Fetch "HTTP-redirect fetch"), every one of an HTTP(S) URL's, run on the
// worker's own thread as "run a worker" fetches it, in parallel with its creator: the request as it stands
// (fetch_chain.rs), the origin it must stay at — its creator's, as its mode `same-origin` has it: a URL of another, or a
// redirect to one, a network error before any service worker sees it (Fetch "main fetch") — and the
// service workers it goes through — each hop through the one whose scope it is in, a redirect it answers with the
// next hop's to match again (worker-interception-redirect Case #3), until one lets a hop through: from then on none sees
// the chain (Service Workers "Handle Fetch": the request's service-workers mode `none`; Cases #1/#2), the network
// follows the rest of it. And what the worker is made of it: its URL the response's, its controller the last service
// worker that got a fetch event (the spec's "final service worker"), the referrer policy its response's
// `Referrer-Policy` sets its global's policy container to (HTML "run a worker": a policy container made of the response),
// and whether its creator files a Resource Timing entry for it. The host keeps the transport, the service workers' round trips and the script it starts the worker with;
// it asks this as each hop begins (`begin_hop`) and of what answered it (`worker_reply`, or `network`).

use std::cell::RefCell;
use std::sync::Arc;

use magnus::{function, method, prelude::*, Error, RHash, RModule, RString, Ruby};

use crate::fetch_chain::{Followed, Judged, RequestChain, MAX_REDIRECTS};
use crate::referrer::{http_origin, RedirectTaint};

struct Hops {
    chain: RequestChain,
    // The last service worker that got a fetch event of the chain: the worker's controller.
    answered_by: Option<u32>,
    // Whether the network answered the script.
    from_network: bool,
    // …or a service worker did: the facts of its answer a Resource Timing entry is made of — its status, its URL, its
    // `Content-Type` and its body's size.
    worker_answer: Option<(u32, String, Option<String>, usize)>,
    // The referrer policy the response that answered it sets, '' for none.
    policy: &'static str,
    // …and its CSP list, none for no policy, and the endpoints it names for reports (`Reporting-Endpoints`: reporting.rs).
    csp: Option<String>,
    reporting: Option<String>,
}

#[magnus::wrap(class = "Capybara::Simulated::Native::WorkerScriptFetch", free_immediately)]
pub(crate) struct WorkerScriptFetch {
    // Its client's origin, serialized: `null` for an opaque one, which no URL is same-origin with.
    origin: String,
    // A shared worker's, which is no subresource of any one document: no Resource Timing entry
    // (resource-timing/shared-worker-rt-entry).
    shared: bool,
    // The URL its request was made for, and what its creator's CSP list checks its redirects by.
    url: String,
    csp: Option<Arc<crate::csp::RequestCheck>>,
    st: RefCell<Hops>,
}

// What a hop's answer makes of the fetch.
#[derive(Debug, PartialEq)]
enum Step {
    Follow,
    // A network error: the worker fails to start, never falling back to another answer.
    Fail,
    // The script: a response of an ok status and a JavaScript MIME type.
    Script,
    // A response that is no script — an HTTP error, a redirect status with no Location, one of another MIME type — which
    // fails the worker's load as a response does.
    NotOk,
}

impl Step {
    fn name(&self) -> &'static str {
        match self {
            Step::Follow => "follow",
            Step::Fail => "fail",
            Step::Script => "script",
            Step::NotOk => "not_ok",
        }
    }
}

impl WorkerScriptFetch {
    // WorkerScriptFetch.new(url, origin, shared, csp) -> the fetch of the script at `url` (resolved) its creator of `origin`
    // makes, a shared worker's where `shared`, its redirects checked by the creator's CSP list's check `csp` (csp.rs
    // `RequestCheck`, nil none).
    fn new(url: String, origin: String, shared: bool, csp: Option<u64>) -> Self {
        WorkerScriptFetch {
            url: url.clone(),
            csp: csp.and_then(crate::csp::request_check),
            origin,
            shared,
            st: RefCell::new(Hops {
                chain: RequestChain {
                    method: "GET".to_owned(),
                    target: url,
                    headers: Vec::new(),
                    body_empty: true,
                    body_streamed: false,
                    effective_origin: None,
                    taint: RedirectTaint::default(),
                    ref_policy: None,
                    ref_source: None,
                    passed: Vec::new(),
                    dispatches: 0,
                },
                answered_by: None,
                from_network: false,
                worker_answer: None,
                policy: "",
                csp: None,
                reporting: None,
            }),
        }
    }

    // #begin_hop -> the URL of the hop to make; nil where the first is of another origin than its creator's, or its creator's
    // CSP list blocks a redirect's — a network error, no service worker's to answer (Fetch "main fetch": mode `same-origin`,
    // step 12; step 7).
    fn begin_hop(&self) -> Option<String> {
        let mut st = self.st.borrow_mut();
        // (…never past the 21st: a 21st redirect fails as it is reached)
        let _ = st.chain.dispatch();
        let redirected = st.chain.redirected();
        let allowed = if redirected { !self.redirect_blocked(&st.chain.target) } else { self.same_origin(&st.chain.target) };
        allowed.then(|| st.chain.target.clone())
    }
    fn destination(&self) -> &'static str {
        if self.shared { "sharedworker" } else { "worker" }
    }
    fn redirect_blocked(&self, target: &str) -> bool {
        self.csp.as_ref().is_some_and(|csp| csp.blocks_redirect(&self.url, target, self.destination()))
    }
    fn response_blocked(&self, url: &str) -> bool {
        self.csp.as_ref().is_some_and(|csp| csp.blocks_response(&self.url, url, self.destination(), self.st.borrow().chain.redirected()))
    }
    fn same_origin(&self, url: &str) -> bool {
        http_origin(url).is_some_and(|o| o == self.origin)
    }

    // #worker_reply(sw, reply) -> what service worker `sw`'s reply to the hop (its JSON) makes of the fetch: nil where it
    // let the hop through, or gave no reply (the network's to answer then: `network`); ['fail', nil] for a network
    // error — `Response.error()`, or a response HTTP fetch does not let answer a request of mode `same-origin` (step 5.5:
    // an opaque one, an opaque redirect), which fails the worker's start, never falling back to the network
    // (worker-interception "cors/no-cors … fails worker start") — and, defensively, a wait's timeout
    // (`Browser::TIMEOUT_REPLY`: this fetch's wait is given no `timeout_ms`, so none comes today); else [step, body] of
    // the reply's status, Location fields and URL — the script's bytes `body` where the step is 'script' (an ok status
    // whoever made the response: a worker's 404 page fails the load, a clean `error` event, not a worker that evaluates
    // HTML).
    fn worker_reply(ruby: &Ruby, rb_self: &Self, sw: u32, reply: Option<RString>) -> Result<Option<(&'static str, Option<RString>)>, Error> {
        rb_self.st.borrow_mut().answered_by = Some(sw);
        let Some(reply) = crate::sw_request::WireReply::of(reply).filter(|r| !r.given("fallthrough")) else { return Ok(None) };
        if reply.given("networkError") || reply.given("timeout") || !crate::fetch_rules::service_worker_response_allowed("same-origin", "follow", reply.response_type(), reply.redirected()) {
            return Ok(Some((Step::Fail.name(), None)));
        }
        // (…one of a URL its creator refuses a network error: csp.rs `blocks_response`)
        if rb_self.response_blocked(reply.text("url")) {
            return Ok(Some((Step::Fail.name(), None)));
        }
        let content_type = reply.header("content-type");
        let step = rb_self.step(reply.number("status").unwrap_or(200), &reply.locations(), Some(reply.text("url").to_owned()), content_type.as_deref().unwrap_or(""));
        {
            let mut st = rb_self.st.borrow_mut();
            st.policy = reply.header("referrer-policy").as_deref().and_then(crate::url_ops::policy_of_header).unwrap_or("");
            let [enforced, reported] = ["content-security-policy", "content-security-policy-report-only"].map(|name| Vec::from_iter(reply.header(name)));
            st.csp = crate::csp::header_list(&enforced, &reported);
            st.reporting = reply.header("reporting-endpoints");
        }
        let bytes = (step == Step::Script).then(|| reply.bytes("body_b64").unwrap_or_default());
        if let Some(bytes) = &bytes {
            let target = rb_self.st.borrow().chain.target.clone();
            rb_self.st.borrow_mut().worker_answer = Some((reply.number("status").unwrap_or(200), target, content_type, bytes.len()));
        }
        Ok(Some((step.name(), bytes.map(|b| ruby.str_from_slice(&b)))))
    }

    // #network(status, url, content_type, policy, enforced, reported, reporting) -> 'script' / 'not_ok': what the network's answer to the rest of the chain makes of the
    // fetch — the response of `status` at `url` it came to, its redirects followed (a same-origin one's alone: the
    // request's mode fails one to another origin), a redirect status where it had no Location to follow — `content_type` its `Content-Type` ('' none), `policy` its
    // `Referrer-Policy` header's value (nil none), `enforced` and `reported` its `Content-Security-Policy` and
    // `Content-Security-Policy-Report-Only` ones, `reporting` its `Reporting-Endpoints` one's fields.
    #[allow(clippy::too_many_arguments)]
    fn network(&self, status: u32, url: String, content_type: String, policy: Option<String>, enforced: Vec<String>, reported: Vec<String>, reporting: Vec<String>) -> &'static str {
        let step = self.step(status, &[], Some(url), &content_type);
        let mut st = self.st.borrow_mut();
        st.from_network = step == Step::Script;
        st.policy = policy.as_deref().and_then(crate::url_ops::policy_of_header).unwrap_or("");
        st.csp = crate::csp::header_list(&enforced, &reported);
        st.reporting = (!reporting.is_empty()).then(|| reporting.join(", "));
        step.name()
    }
    // #referrer_policy -> the referrer policy the response that answered it sets, '' for none.
    fn referrer_policy(&self) -> &'static str {
        self.st.borrow().policy
    }
    // #csp -> …and its CSP list, nil for none, #reporting the endpoints it names, nil for none.
    fn csp(&self) -> Option<String> {
        self.st.borrow().csp.clone()
    }
    fn reporting(&self) -> Option<String> {
        self.st.borrow().reporting.clone()
    }

    // (…a script of a JavaScript MIME type alone, a classic worker's as a module one's: HTML "fetch a classic worker
    // script", where its response's URL is an HTTP(S) one, and "fetch a single module script")
    fn step(&self, status: u32, locations: &[Vec<u8>], url: Option<String>, content_type: &str) -> Step {
        let mut st = self.st.borrow_mut();
        if let Some(url) = url.filter(|u| !u.is_empty()) {
            st.chain.target = url;
        }
        if !crate::fetch_rules::redirect_status(status) {
            return if (200..=299).contains(&status) && crate::script::javascript_content(content_type) { Step::Script } else { Step::NotOk };
        }
        // (…the 21st redirect a network error as it is reached — Fetch "HTTP-redirect fetch": a request redirected 20
        // times already — as a navigation's is; one of no Location is the response, step 4 before the count's step 8)
        if !locations.is_empty() && st.chain.dispatches > MAX_REDIRECTS {
            return Step::Fail;
        }
        let judged = Judged { cors: false, origin: &self.origin, tainting_cors: false };
        match st.chain.follow(status, locations, &judged) {
            // (…its mode `same-origin`: a hop to another origin a network error, as `follow` makes one to no HTTP(S) URL,
            // or of more than one Location)
            Followed::Follow(..) if self.same_origin(&st.chain.target) => Step::Follow,
            Followed::Follow(..) | Followed::Fail => Step::Fail,
            // (…a redirect status with no Location: a response, of no ok status)
            Followed::Answer => Step::NotOk,
        }
    }

    // #target / #redirected?: the URL the request is at — the script's, once it is answered, which becomes the worker's
    // `self.location` and the base its imports resolve against — and whether a redirect led it there.
    fn target(&self) -> String {
        self.st.borrow().chain.target.clone()
    }
    fn redirected(&self) -> bool {
        self.st.borrow().chain.redirected()
    }
    // #redirects: how many redirects led it there, which the network's leg counts on from.
    fn redirects(&self) -> usize {
        self.st.borrow().chain.passed.len()
    }
    // #controller: the service worker that got the chain's last fetch event — which controls the worker even where the
    // script's URL left every scope — nil for none.
    fn controller(&self) -> Option<u32> {
        self.st.borrow().answered_by
    }
    // #timed?: whether the script came from the network for a dedicated worker, whose creator files a Resource Timing
    // entry of its fetch (a classic one's 'other', a module one's 'script') — the network's response's facts the host's
    // (Native.resource_timing_meta) — where a shared worker's script, no subresource of any one document, files none.
    fn timed(&self) -> bool {
        !self.shared && self.st.borrow().from_network
    }
    // #answer_timing -> …and, a service worker's answer the script, the facts its entry is made of, as
    // resource_timing.rs takes a worker's `answer`; nil for none.
    fn answer_timing(ruby: &Ruby, rb_self: &Self) -> Result<Option<RHash>, Error> {
        let st = rb_self.st.borrow();
        let Some((status, url, content_type, size)) = st.worker_answer.as_ref().filter(|_| !rb_self.shared) else { return Ok(None) };
        let meta = ruby.hash_new();
        let headers = ruby.hash_new();
        headers.aset("content-type", content_type.clone())?;
        meta.aset("url", url.as_str())?;
        meta.aset("status", *status)?;
        meta.aset("headers", headers)?;
        meta.aset("size", *size)?;
        Ok(Some(meta))
    }
}

pub(crate) fn define(native: RModule, ruby: &Ruby) -> Result<(), Error> {
    let class = native.define_class("WorkerScriptFetch", ruby.class_object())?;
    class.define_singleton_method("new", function!(WorkerScriptFetch::new, 4))?;
    class.define_method("begin_hop", method!(WorkerScriptFetch::begin_hop, 0))?;
    class.define_method("worker_reply", method!(WorkerScriptFetch::worker_reply, 2))?;
    class.define_method("network", method!(WorkerScriptFetch::network, 7))?;
    class.define_method("referrer_policy", method!(WorkerScriptFetch::referrer_policy, 0))?;
    class.define_method("csp", method!(WorkerScriptFetch::csp, 0))?;
    class.define_method("reporting", method!(WorkerScriptFetch::reporting, 0))?;
    class.define_method("target", method!(WorkerScriptFetch::target, 0))?;
    class.define_method("redirected?", method!(WorkerScriptFetch::redirected, 0))?;
    class.define_method("redirects", method!(WorkerScriptFetch::redirects, 0))?;
    class.define_method("controller", method!(WorkerScriptFetch::controller, 0))?;
    class.define_method("timed?", method!(WorkerScriptFetch::timed, 0))?;
    class.define_method("answer_timing", method!(WorkerScriptFetch::answer_timing, 0))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hop(f: &WorkerScriptFetch, status: u32, locations: &[&str], url: &str) -> Step {
        let locations: Vec<Vec<u8>> = locations.iter().map(|l| l.as_bytes().to_vec()).collect();
        f.step(status, &locations, Some(url.to_owned()), "text/javascript")
    }

    #[test]
    fn a_script_follows_same_origin_redirects_then_the_network_answers() {
        let f = WorkerScriptFetch::new("http://a.test/w.js".to_owned(), "http://a.test".to_owned(), false, None);
        assert_eq!(f.begin_hop().as_deref(), Some("http://a.test/w.js"));
        // (…a service worker's redirect, relative to the URL its response is of)
        f.st.borrow_mut().answered_by = Some(3);
        assert_eq!(hop(&f, 302, &["next.js"], "http://a.test/sub/r.js"), Step::Follow);
        assert_eq!(f.begin_hop().as_deref(), Some("http://a.test/sub/next.js"));
        assert!(f.redirected());
        assert!(!f.timed());
        // (…the network's answer, its own redirects followed, the script's URL the one it came to)
        // (…its `Referrer-Policy` fields combined, the last it knows the one set)
        assert_eq!(f.network(200, "http://a.test/last.js".to_owned(), "text/javascript".to_owned(), Some("no-referrer, bogus".to_owned()), Vec::new(), Vec::new(), Vec::new()), "script");
        assert_eq!(f.target(), "http://a.test/last.js");
        assert_eq!(f.referrer_policy(), "no-referrer");
        assert_eq!(f.controller(), Some(3));
        assert!(f.timed());
        // (…a shared worker's no entry of its creator's, an HTTP error's none)
        let shared = WorkerScriptFetch::new("http://a.test/w.js".to_owned(), "http://a.test".to_owned(), true, None);
        shared.begin_hop();
        assert_eq!(shared.network(200, "http://a.test/w.js".to_owned(), "text/javascript".to_owned(), None, Vec::new(), Vec::new(), Vec::new()), "script");
        assert!(!shared.timed());
        let missing = WorkerScriptFetch::new("http://a.test/w.js".to_owned(), "http://a.test".to_owned(), false, None);
        missing.begin_hop();
        assert_eq!(missing.network(404, "http://a.test/w.js".to_owned(), "text/javascript".to_owned(), None, Vec::new(), Vec::new(), Vec::new()), "not_ok");
        assert!(!missing.timed());
        assert_eq!(missing.controller(), None);
        assert_eq!(missing.referrer_policy(), "");
    }

    #[test]
    fn another_origin_another_scheme_two_locations_a_status_and_the_21st_redirect_fail() {
        let fresh = || {
            let f = WorkerScriptFetch::new("http://a.test/w.js".to_owned(), "http://a.test".to_owned(), false, None);
            f.begin_hop();
            f
        };
        assert_eq!(hop(&fresh(), 302, &["http://b.test/w.js"], ""), Step::Fail);
        assert_eq!(hop(&fresh(), 302, &["data:text/javascript,"], ""), Step::Fail);
        assert_eq!(hop(&fresh(), 302, &["/a.js", "/b.js"], ""), Step::Fail);
        // (…an HTTP error, and a redirect status with no Location, no script; a Location of the empty string the URL
        // itself, followed)
        assert_eq!(hop(&fresh(), 404, &[], ""), Step::NotOk);
        assert_eq!(hop(&fresh(), 302, &[], ""), Step::NotOk);
        assert_eq!(hop(&fresh(), 302, &[""], ""), Step::Follow);
        // (…20 redirects followed, the 21st a network error)
        let f = WorkerScriptFetch::new("http://a.test/w.js".to_owned(), "http://a.test".to_owned(), false, None);
        for _ in 0..20 {
            f.begin_hop();
            assert_eq!(hop(&f, 302, &["/w.js"], ""), Step::Follow);
        }
        f.begin_hop();
        assert_eq!(hop(&f, 302, &["/w.js"], ""), Step::Fail);
        // (…a script of another origin than its creator's, or an opaque creator's, failed before any hop)
        assert_eq!(WorkerScriptFetch::new("http://b.test/w.js".to_owned(), "http://a.test".to_owned(), false, None).begin_hop(), None);
        assert_eq!(WorkerScriptFetch::new("http://a.test/w.js".to_owned(), "null".to_owned(), false, None).begin_hop(), None);
    }
}

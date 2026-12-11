// Service Workers' rules for a registration (Service Workers §8): the URLs a register() names (Start Register), and
// whether a scope is one its script may control — the Update algorithm's max scope check, after the script's fetch.

use ada_url::Url;

// Start Register: a register()'s script URL and scope (none: the script's directory), parsed against `base`, their
// fragments dropped — or the error it rejects with, `[name, message]`: a TypeError for a URL that does not parse, one
// whose scheme is not HTTP(S) or whose path holds an encoded slash or backslash (checked before origins: a data: scope is
// a TypeError, not a SecurityError — registration-scope), a SecurityError for one not of the client's `origin` (which,
// opaque, no URL's is).
pub(crate) fn start_register(script: &str, scope: Option<&str>, base: &str, origin: &str) -> Result<(String, String), (&'static str, &'static str)> {
    const INVALID: &str = "Failed to register a ServiceWorker: An invalid URL was provided.";
    let parse = |input: &str, base: &str| {
        let mut url = Url::parse(input, Some(base)).map_err(|_| ("TypeError", INVALID))?;
        url.set_hash(None);
        Ok::<Url, (&'static str, &'static str)>(url)
    };
    let script_url = parse(script, base)?;
    let scope_url = parse(scope.unwrap_or("./"), if scope.is_some() { base } else { script_url.href() })?;
    for url in [&script_url, &scope_url] {
        if !matches!(url.protocol(), "http:" | "https:") {
            return Err(("TypeError", "Failed to register a ServiceWorker: The URL protocol of the current origin is not supported."));
        }
        let path = url.pathname().to_ascii_lowercase();
        if path.contains("%2f") || path.contains("%5c") {
            return Err(("TypeError", "Failed to register a ServiceWorker: The provided URL contains a URL-encoded slash or backslash."));
        }
    }
    if script_url.origin() != origin || origin == "null" {
        return Err(("SecurityError", "The origin of the provided scriptURL does not match the current origin"));
    }
    if scope_url.origin() != origin {
        return Err(("SecurityError", "The origin of the provided scope does not match the current origin"));
    }
    Ok((script_url.href().to_owned(), scope_url.href().to_owned()))
}
// …for the host: `["ok", script URL, scope]`, or `[error name, message]`.
pub(crate) fn start_register_for_ruby(script: String, scope: Option<String>, base: String, origin: String) -> Vec<String> {
    match start_register(&script, scope.as_deref(), &base, &origin) {
        Ok((script, scope)) => vec!["ok".to_owned(), script, scope],
        Err((name, message)) => vec![name.to_owned(), message.to_owned()],
    }
}

// The Update algorithm's max scope: the script's directory, or — given a `Service-Worker-Allowed` header — the path the
// header names against the script's URL, where that is of the script's origin (one of another none at all); the scope
// allowed where its path starts with it.
pub(crate) fn scope_allowed(scope: &str, script: &str, service_worker_allowed: Option<&str>) -> bool {
    let (Ok(scope), Ok(script_url)) = (Url::parse(scope, None), Url::parse(script, None)) else { return false };
    let max = match service_worker_allowed {
        None => Url::parse("./", Some(script)).ok(),
        Some(allowed) => Url::parse(allowed, Some(script)).ok().filter(|u| u.origin() == script_url.origin()),
    };
    max.is_some_and(|max| scope.pathname().starts_with(max.pathname()))
}

// …of a response whose `Service-Worker-Allowed` is `service_worker_allowed`, combined: none where it passes, else why: "scope"
// (a SecurityError), or "network" where the header is more than one value ("extracting header list values" fails).
fn max_scope_failure(scope: &str, script: &str, service_worker_allowed: Option<&str>) -> Option<&'static str> {
    let values = service_worker_allowed.map(crate::headers::decode_split);
    if values.as_ref().is_some_and(|v| v.len() > 1) {
        return Some("network");
    }
    let allowed = values.as_ref().and_then(|v| v.first()).map(String::as_str);
    (!scope_allowed(scope, script, allowed)).then_some("scope")
}

// A service worker's script resource map (SW "script resource map"), as far as an update is judged by it: the bytes of its
// main script and of each script it imported, by URL, in the order it first imported them. A worker's isolate writes the
// imports from its own thread as it evaluates (`sw_note_import`) while a job on the main thread may read them: they are
// the registry's, behind its lock, a job taking its copy of them as it begins.
#[derive(Clone, Default)]
pub(crate) struct ScriptResources {
    pub(crate) script: Vec<u8>,
    pub(crate) imports: Vec<(String, Vec<u8>)>,
}

impl ScriptResources {
    pub(crate) fn note_import(&mut self, url: String, body: Vec<u8>) {
        match self.imports.iter_mut().find(|(u, _)| *u == url) {
            Some((_, kept)) => *kept = body,
            None => self.imports.push((url, body)),
        }
    }
}

// What a job's fetch of its script knows beside the host's responses: SW "Update", the fetch hook and its byte check.
pub(crate) struct UpdateCheck {
    pub(crate) scope: String,
    pub(crate) script_url: String,
    // The registration's update via cache mode, or the Register job's own, not stored until its worker evaluates.
    pub(crate) update_via_cache: String,
    pub(crate) module: bool,
    // The newest worker's map, where that runs this script under this type — none otherwise, which is an update already.
    pub(crate) newest: Option<ScriptResources>,
    // Whether its registration has a newest worker and is stale, its last update check over a day ago (SW "stale"): what
    // no cache may answer for.
    pub(crate) stale: bool,
}

impl UpdateCheck {
    // The main script's request's cache mode: "no-cache" unless the mode is "all" and the registration is not stale. (The job's
    // "force bypass cache flag" has no input: only a user agent's debugging tools set it.)
    fn script_cache_mode(&self) -> &'static str {
        if self.update_via_cache == "all" && !self.stale { "default" } else { "no-cache" }
    }
    // …an import's: "no-cache" where the mode is "none" or the registration stale. A classic worker's a `script` request; a module worker's graph is of
    // its worker's destination, a CORS request (HTML "fetch a module worker script graph").
    fn import_request(&self) -> (&'static str, Option<&'static str>, &'static str) {
        let cache = if self.update_via_cache == "none" || self.stale { "no-cache" } else { "default" };
        if self.module { (cache, Some("cors"), "serviceworker") } else { (cache, None, "script") }
    }
    // The main script's response: whether its bytes make it an update, or what is wrong with it: "network" (a response that
    // never came, or of a status not ok), "redirect" (its redirect mode "error"), "mime" (no JavaScript MIME type: a
    // SecurityError), then the max scope's. The status comes before the MIME type, where SW's hook checks the MIME type with
    // no word of the status: a 404's HTML page rejects with a TypeError (WPT registration-script, Chrome and Firefox).
    fn script_response(&self, response: &ScriptResponse) -> Result<bool, &'static str> {
        if !response.loaded {
            return Err("network");
        }
        if response.redirected {
            return Err("redirect");
        }
        if !response.ok() {
            return Err("network");
        }
        if !response.javascript() {
            return Err("mime");
        }
        if let Some(failure) = max_scope_failure(&self.scope, &self.script_url, response.service_worker_allowed.as_deref()) {
            return Err(failure);
        }
        Ok(self.newest.as_ref().is_none_or(|newest| newest.script != response.body))
    }
    // The imports the byte check goes over, from the one numbered `from`: each of the newest worker's but its main script
    // ("If importUrl is url, then continue") — every one of them, the loop not stopping at the first that differs, "to
    // populate the cache" (SW's note): the new version runs from the responses this got.
    fn import_at(&self, from: usize) -> Option<(usize, &(String, Vec<u8>))> {
        let imports = &self.newest.as_ref()?.imports;
        imports.iter().enumerate().skip(from).find(|(_, (url, _))| *url != self.script_url)
    }
    // Whether the newest worker imported its own main script, whose entry in the new version's map is that response.
    fn imports_itself(&self) -> bool {
        self.newest.as_ref().is_some_and(|n| n.imports.iter().any(|(url, _)| *url == self.script_url))
    }
}

// A response as the host hands it over (browser.rb `rack_fetch`), what the check and the new version's map read of it.
#[derive(Default)]
struct ScriptResponse {
    loaded: bool,
    redirected: bool,
    // Whether the HTTP cache answered it without asking the network (Fetch's cache state "local").
    local: bool,
    status: i64,
    kind: Option<String>,
    tainted: bool,
    headers: Vec<(String, String)>,
    content_type: Option<String>,
    service_worker_allowed: Option<String>,
    body: Vec<u8>,
}

impl ScriptResponse {
    fn read(ruby: &magnus::Ruby, response: Option<magnus::RHash>) -> Result<Self, magnus::Error> {
        use magnus::value::ReprValue;
        use magnus::{TryConvert, Value};
        let Some(response) = response else { return Ok(Self::default()) };
        let field = |key: &str| response.get(ruby.str_new(key)).filter(|v: &Value| !v.is_nil());
        let mut out = ScriptResponse {
            loaded: field("body_error").is_none_or(|v| !v.to_bool()),
            redirected: field("redirect_loc").is_some() || field("redirect_status").is_some(),
            local: field("cached").map(String::try_convert).transpose()?.as_deref() == Some("cache"),
            status: field("status").map_or(Ok(0), |v| v.funcall("to_i", ()))?,
            kind: field("type").map(String::try_convert).transpose()?,
            tainted: field("tainted").is_some_and(|v| v.to_bool()),
            body: field("body").map(magnus::RString::try_convert).transpose()?.map(crate::fetch_rules::ruby_bytes).unwrap_or_default(),
            ..Self::default()
        };
        if let Some(headers) = field("headers").map(magnus::RHash::try_convert).transpose()? {
            headers.foreach(|name: Value, value: Value| {
                out.headers.push((name.funcall("to_s", ())?, value.funcall("to_s", ())?));
                Ok(magnus::r_hash::ForEach::Continue)
            })?;
        }
        out.content_type = out.header("content-type");
        out.service_worker_allowed = out.header("service-worker-allowed");
        Ok(out)
    }
    fn header(&self, name: &str) -> Option<String> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone())
    }
    fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
    fn javascript(&self) -> bool {
        self.content_type.as_deref().is_some_and(crate::script::javascript_content)
    }
    // Whether it is an import's that the check ignores, SW's "bad import script response": one that never came, of a status
    // not ok, or of no JavaScript MIME type.
    fn bad_import(&self) -> bool {
        !self.loaded || !self.ok() || !self.javascript()
    }
    // Whether, the response to import `stored`, it makes an update.
    fn differs_from(&self, stored: &[u8]) -> bool {
        !self.bad_import() && stored != self.body
    }
    // Its entry in the new version's script resource map, what its importScripts is answered with instead of a fetch — one
    // that never came or of a status not ok as a 404, which stays what that import sees (update-import-scripts "missing the
    // other"), not a lucky re-fetch. The body crosses into the isolate as JSON, so as UTF-8: a non-UTF-8 one with replacement
    // characters, as a real browser runs it. (…its tainting kept, for the new version's import to mute an opaque one's errors
    // as the first did)
    fn map_entry(&self, ruby: &magnus::Ruby) -> Result<magnus::RHash, magnus::Error> {
        let entry = ruby.hash_new();
        let headers = ruby.hash_new();
        if !self.loaded || !self.ok() {
            entry.aset("status", 404)?;
            entry.aset("headers", headers)?;
            entry.aset("body", "")?;
            return Ok(entry);
        }
        for (name, value) in &self.headers {
            headers.aset(name.as_str(), value.as_str())?;
        }
        entry.aset("status", self.status)?;
        entry.aset("type", self.kind.as_deref())?;
        entry.aset("tainted", self.tainted)?;
        entry.aset("headers", headers)?;
        entry.aset("body", String::from_utf8_lossy(&self.body).as_ref())?;
        Ok(entry)
    }
}

// How far it has got: why the script failed, `hasUpdatedResources`, the next import to probe, the main script's response, the
// imports' as they came, and whether one of them asked the network: its registration's last update check, now.
#[derive(Default)]
struct UpdateProgress {
    failure: Option<&'static str>,
    changed: bool,
    next: usize,
    script: Option<ScriptResponse>,
    imports: Vec<(String, ScriptResponse)>,
    checked: bool,
}

// Native::ServiceWorkerUpdate — a job's fetch of its worker's script, as the host makes it (browser.rb `sw_update_fetch`):
// what to request, what each response makes of it; the host's the requests themselves.
#[magnus::wrap(class = "Capybara::Simulated::Native::ServiceWorkerUpdate", free_immediately)]
pub(crate) struct ServiceWorkerUpdate {
    check: UpdateCheck,
    progress: std::cell::RefCell<UpdateProgress>,
}

impl ServiceWorkerUpdate {
    // ServiceWorkerUpdate.new(partition, job, now) -> its fetch, `now` the time in ms; an error for a job that is gone, which
    // the host just read.
    fn new(ruby: &magnus::Ruby, partition: u64, job: u32, now: f64) -> Result<Self, magnus::Error> {
        let check = crate::sw_registry::update_check(partition, job, now).ok_or_else(|| magnus::Error::new(ruby.exception_arg_error(), "no such job"))?;
        Ok(ServiceWorkerUpdate { check, progress: Default::default() })
    }
    // #cache_mode -> the main script's request's.
    fn cache_mode(&self) -> &'static str {
        self.check.script_cache_mode()
    }
    // #script_response(response): the main script's, nil for none.
    fn script_response(ruby: &magnus::Ruby, rb_self: &Self, response: Option<magnus::RHash>) -> Result<(), magnus::Error> {
        let response = ScriptResponse::read(ruby, response)?;
        let mut progress = rb_self.progress.borrow_mut();
        match rb_self.check.script_response(&response) {
            Ok(changed) => {
                progress.changed = changed;
                progress.checked = !response.local;
            }
            Err(failure) => progress.failure = Some(failure),
        }
        progress.script = Some(response);
        Ok(())
    }
    // #next_import -> the next import to probe, `[URL, cache mode, CORS mode, destination]` — nil when none is left, and for an
    // update its main script's bytes already made, or that failed.
    fn next_import(&self) -> Option<(String, &'static str, Option<&'static str>, &'static str)> {
        let mut progress = self.progress.borrow_mut();
        if progress.failure.is_some() || (progress.changed && progress.next == 0) {
            return None;
        }
        let (at, (url, _)) = self.check.import_at(progress.next)?;
        progress.next = at + 1;
        let (cache, cors, dest) = self.check.import_request();
        Some((url.clone(), cache, cors, dest))
    }
    // #import_response(response): the response to the import `next_import` gave, nil for none.
    fn import_response(ruby: &magnus::Ruby, rb_self: &Self, response: Option<magnus::RHash>) -> Result<(), magnus::Error> {
        let response = ScriptResponse::read(ruby, response)?;
        let mut progress = rb_self.progress.borrow_mut();
        let Some((url, stored)) = progress.next.checked_sub(1).and_then(|at| rb_self.check.newest.as_ref()?.imports.get(at)) else { return Ok(()) };
        progress.changed |= response.differs_from(stored);
        progress.checked |= response.loaded && !response.local;
        progress.imports.push((url.clone(), response));
        Ok(())
    }
    // #outcome -> what the job does with it (`job_fetched`): `{'error' => class}` — 'network', 'redirect' (TypeErrors), 'mime',
    // 'scope' (SecurityErrors), which update() rejects with — or `{'changed' => false}`, or `{'changed' => true, 'body' => the
    // main script's bytes, 'imports' => the new version's script resource map, 'referrer_policy' => the one its response's
    // `Referrer-Policy` sets the worker's policy container to ('' none: "Run Service Worker", a policy container made of
    // the script resource's response)}`, nil where nothing is in it; `'checked'` whether that was an update check of the
    // network's.
    fn outcome(ruby: &magnus::Ruby, rb_self: &Self) -> Result<magnus::RHash, magnus::Error> {
        let progress = rb_self.progress.borrow();
        let out = ruby.hash_new();
        if let Some(failure) = progress.failure {
            out.aset("error", failure)?;
            return Ok(out);
        }
        out.aset("changed", progress.changed)?;
        out.aset("checked", progress.checked)?;
        if progress.changed {
            let script = progress.script.as_ref();
            out.aset("body", ruby.str_from_slice(script.map_or(&[][..], |s| &s.body)))?;
            // (…its `Referrer-Policy` fields combined, as a header's value is: the last policy of them it knows)
            let fields: Vec<&str> = script.map_or(Vec::new(), |s| s.headers.iter().filter(|(name, _)| name.eq_ignore_ascii_case("referrer-policy")).map(|(_, v)| v.as_str()).collect());
            out.aset("referrer_policy", crate::url_ops::policy_of_header(&fields.join(",")).unwrap_or(""))?;
            let imports = ruby.hash_new();
            for (url, response) in &progress.imports {
                imports.aset(url.as_str(), response.map_entry(ruby)?)?;
            }
            // (…one that imported its own main script finding it there: that response, not a second fetch)
            if let Some(script) = script.filter(|_| rb_self.check.imports_itself() && !progress.imports.is_empty()) {
                imports.aset(rb_self.check.script_url.as_str(), script.map_entry(ruby)?)?;
            }
            if !imports.is_empty() {
                out.aset("imports", imports)?;
            }
        }
        Ok(out)
    }
}

pub(crate) fn define(native: magnus::RModule, ruby: &magnus::Ruby) -> Result<(), magnus::Error> {
    use magnus::{function, method, Module, Object};
    let class = native.define_class("ServiceWorkerUpdate", ruby.class_object())?;
    class.define_singleton_method("new", function!(ServiceWorkerUpdate::new, 3))?;
    class.define_method("cache_mode", method!(ServiceWorkerUpdate::cache_mode, 0))?;
    class.define_method("script_response", method!(ServiceWorkerUpdate::script_response, 1))?;
    class.define_method("next_import", method!(ServiceWorkerUpdate::next_import, 0))?;
    class.define_method("import_response", method!(ServiceWorkerUpdate::import_response, 1))?;
    class.define_method("outcome", method!(ServiceWorkerUpdate::outcome, 0))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(mode: &str, module: bool, newest: Option<ScriptResources>) -> UpdateCheck {
        UpdateCheck { scope: "https://a.test/app/".into(), script_url: "https://a.test/app/sw.js".into(), update_via_cache: mode.into(), module, newest, stale: false }
    }
    fn js(status: i64, body: &[u8]) -> ScriptResponse {
        ScriptResponse { loaded: true, status, content_type: Some("text/javascript".to_owned()), body: body.to_vec(), ..ScriptResponse::default() }
    }
    fn resources() -> ScriptResources {
        let mut map = ScriptResources { script: b"main".to_vec(), imports: Vec::new() };
        map.note_import("https://a.test/a.js".into(), b"a".to_vec());
        map.note_import("https://a.test/app/sw.js".into(), b"main".to_vec());
        map.note_import("https://a.test/b.js".into(), b"b".to_vec());
        map
    }

    #[test]
    fn a_wait_in_place_gives_up_on_a_worker_gone_spent_or_stalled_and_ends_only_a_hang() {
        let verdict = answer_wait_for_ruby;
        let limit = crate::worker_records::ANSWER_VIRTUAL_MS;
        assert_eq!(verdict(true, true, None, 0.0, 0), "answer");
        assert_eq!(verdict(false, true, None, 0.0, 0), "give up");
        assert_eq!(verdict(true, false, Some(100.0), 50.0, 0), "timeout");
        assert_eq!(verdict(false, false, None, 0.0, 9), "wait");
        assert_eq!(verdict(false, false, Some(limit - 1.0), 0.0, 1), "wait");
        assert_eq!(verdict(false, false, Some(limit), 0.0, 0), "give up");
        assert_eq!(verdict(false, false, Some(1.0), 0.0, 2), "give up");
        assert!(hung_for_ruby(true, false, false));
        assert!(!hung_for_ruby(false, false, false) && !hung_for_ruby(true, true, false) && !hung_for_ruby(true, false, true));
    }

    #[test]
    fn a_self_wait_is_of_a_reserved_client_a_get_waits_on_until_its_event_is_answered() {
        let mut g = ServiceWorkerGlobal::default();
        g.reserve("a".into());
        g.reserve("b".into());
        assert_eq!(g.self_waits().count(), 0);
        g.reserved_waited("b");
        g.reserved_waited("c");
        assert_eq!(g.self_waits().collect::<Vec<_>>(), ["b"]);
        // (…a navigation reserving it again waits on no get yet)
        g.reserve("b".into());
        assert_eq!(g.self_waits().count(), 0);
        g.reserved_waited("a");
        g.reserved_over("a");
        assert_eq!(g.self_waits().count(), 0);
    }

    #[test]
    fn a_response_not_filtered_is_filtered_by_its_request_s_tainting() {
        let o = "https://a.test";
        assert_eq!(response_filter("default", 200, "cors", "https://a.test/x", o), "basic");
        assert_eq!(response_filter("default", 200, "no-cors", "https://a.test/x", o), "basic");
        assert_eq!(response_filter("default", 200, "navigate", "https://b.test/x", o), "basic");
        assert_eq!(response_filter("default", 200, "cors", "https://b.test/x", o), "cors");
        assert_eq!(response_filter("default", 200, "no-cors", "https://b.test/x", o), "opaque");
        assert_eq!(response_filter("default", 302, "no-cors", "https://b.test/x", o), "");
        assert_eq!(response_filter("basic", 200, "no-cors", "https://b.test/x", o), "");
        let names: Vec<Vec<u8>> = ["Content-Type", "Set-Cookie", "X-Own", "set-cookie2"].iter().map(|n| n.as_bytes().to_vec()).collect();
        assert_eq!(kept_headers("basic", &names, None, false), [0, 2]);
        assert_eq!(kept_headers("cors", &names, Some("x-own, set-cookie"), false), [0, 2]);
        assert_eq!(kept_headers("cors", &names, Some("*"), true), [0]);
        assert_eq!(kept_headers("opaque", &names, Some("*"), false), Vec::<usize>::new());
    }

    #[test]
    fn a_script_s_response_fails_in_the_hook_s_order() {
        let c = check("imports", false, None);
        assert_eq!(c.script_response(&ScriptResponse { loaded: false, ..js(200, b"") }), Err("network"));
        assert_eq!(c.script_response(&ScriptResponse { redirected: true, ..js(302, b"") }), Err("redirect"));
        assert_eq!(c.script_response(&ScriptResponse { content_type: Some("text/html".to_owned()), ..js(404, b"") }), Err("network"));
        assert_eq!(c.script_response(&ScriptResponse { content_type: Some("text/html".to_owned()), ..js(200, b"") }), Err("mime"));
        assert_eq!(c.script_response(&ScriptResponse { content_type: None, ..js(200, b"") }), Err("mime"));
        let outside = UpdateCheck { scope: "https://a.test/other/".into(), ..check("imports", false, None) };
        assert_eq!(outside.script_response(&js(200, b"")), Err("scope"));
        assert_eq!(outside.script_response(&ScriptResponse { service_worker_allowed: Some("/".to_owned()), ..js(200, b"") }), Ok(true));
        assert_eq!(outside.script_response(&ScriptResponse { service_worker_allowed: Some("/a, /b".to_owned()), ..js(200, b"") }), Err("network"));
    }

    #[test]
    fn a_script_is_an_update_where_no_worker_runs_it_or_its_bytes_differ() {
        assert_eq!(check("imports", false, None).script_response(&js(200, b"main")), Ok(true));
        assert_eq!(check("imports", false, Some(resources())).script_response(&js(200, b"main")), Ok(false));
        assert_eq!(check("imports", false, Some(resources())).script_response(&js(200, b"main2")), Ok(true));
    }

    #[test]
    fn the_cache_modes_are_the_update_via_cache_mode_s() {
        assert_eq!(check("all", false, None).script_cache_mode(), "default");
        assert_eq!(check("imports", false, None).script_cache_mode(), "no-cache");
        assert_eq!(check("none", false, None).script_cache_mode(), "no-cache");
        assert_eq!(check("all", false, None).import_request(), ("default", None, "script"));
        assert_eq!(check("none", false, None).import_request(), ("no-cache", None, "script"));
        assert_eq!(check("imports", true, None).import_request(), ("default", Some("cors"), "serviceworker"));
        let stale = |mode: &str| UpdateCheck { stale: true, ..check(mode, false, None) };
        assert_eq!(stale("all").script_cache_mode(), "no-cache");
        assert_eq!(stale("all").import_request(), ("no-cache", None, "script"));
    }

    #[test]
    fn the_byte_check_goes_over_every_import_but_the_main_script() {
        let c = check("imports", false, Some(resources()));
        assert!(c.imports_itself());
        let (at, (url, _)) = c.import_at(0).unwrap();
        assert_eq!((at, url.as_str()), (0, "https://a.test/a.js"));
        let (at, (url, _)) = c.import_at(1).unwrap();
        assert_eq!((at, url.as_str()), (2, "https://a.test/b.js"));
        assert!(c.import_at(3).is_none());
        assert!(check("imports", false, None).import_at(0).is_none());
    }

    #[test]
    fn a_bad_import_script_response_is_no_change() {
        assert!(!js(200, b"a").differs_from(b"a"));
        assert!(js(200, b"a2").differs_from(b"a"));
        assert!(!js(404, b"a2").differs_from(b"a"));
        assert!(!ScriptResponse { loaded: false, ..js(200, b"a2") }.differs_from(b"a"));
        assert!(!ScriptResponse { content_type: Some("text/html".to_owned()), ..js(200, b"a2") }.differs_from(b"a"));
    }

    #[test]
    fn an_import_noted_again_keeps_its_place_with_its_last_bytes() {
        let mut map = resources();
        map.note_import("https://a.test/a.js".into(), b"a2".to_vec());
        assert_eq!(map.imports[0], ("https://a.test/a.js".to_owned(), b"a2".to_vec()));
        assert_eq!(map.imports.len(), 3);
    }

    #[test]
    fn starts_a_register_from_its_urls() {
        let base = "https://a.test/dir/page.html";
        let origin = "https://a.test";
        assert_eq!(
            start_register("sw.js#x", None, base, origin),
            Ok(("https://a.test/dir/sw.js".into(), "https://a.test/dir/".into()))
        );
        assert_eq!(start_register("sw.js", Some("/s#f"), base, origin), Ok(("https://a.test/dir/sw.js".into(), "https://a.test/s".into())));
        assert_eq!(start_register("sw.js", Some("data:,x"), base, origin).unwrap_err().0, "TypeError");
        assert_eq!(start_register("a%2Fb.js", None, base, origin).unwrap_err().0, "TypeError");
        assert_eq!(start_register("https://b.test/sw.js", None, base, origin).unwrap_err().0, "SecurityError");
        assert_eq!(start_register("sw.js", Some("https://b.test/"), base, origin).unwrap_err().0, "SecurityError");
        assert_eq!(start_register("sw.js", None, base, "null").unwrap_err().0, "SecurityError");
        assert_eq!(start_register("http://[", None, base, origin).unwrap_err().0, "TypeError");
    }

    #[test]
    fn a_scope_within_its_max_scope() {
        let script = "https://a.test/w/resources/sw.js?x";
        assert!(scope_allowed("https://a.test/w/resources/sub/", script, None));
        assert!(!scope_allowed("https://a.test/w/", script, None));
        assert!(scope_allowed("https://a.test/allowed-path", script, Some("/allowed-path")));
        assert!(!scope_allowed("https://a.test/disallowed-path", script, Some("../allowed-path")));
        assert!(scope_allowed("https://a.test/w/allowed-path-with-parent", script, Some("../allowed-path-with-parent")));
        assert!(!scope_allowed("https://a.test/w/resources/x", script, Some("https://b.test/")));
        assert_eq!(crate::headers::decode_split("/a, \"/b,c\" ,/d"), ["/a", "\"/b,c\"", "/d"]);
        assert_eq!(max_scope_failure("https://a.test/", script, Some("/x, /")), Some("network"));
        assert_eq!(max_scope_failure("https://a.test/", script, Some("/")), None);
        assert_eq!(max_scope_failure("https://a.test/", script, None), Some("scope"));
    }
}

// What a wait in place for a worker's answer comes to at a poll: "answer", the answer it has; "timeout", where the wait's own
// timeout (`timeout_ms`, 0 for none) has passed in the worker's time (`spent`, from when it took the request, none before
// that) — an answer later than it no answer; "wait"; or "give up": its thread gone, ANSWER_VIRTUAL_MS of its time gone
// (worker_records.rs: a worker that keeps setting timers with no answer, polling for what the waiting window cannot give
// it), or (`stalled_polls` twice running) a worker that can do nothing more of its own accord.
pub(crate) fn answer_wait_for_ruby(answered: bool, thread_gone: bool, spent: Option<f64>, timeout_ms: f64, stalled_polls: u32) -> &'static str {
    if !answered && thread_gone {
        return "give up";
    }
    if timeout_ms > 0.0 && spent.is_some_and(|s| s >= timeout_ms) {
        return "timeout";
    }
    if answered {
        return "answer";
    }
    if spent.is_some_and(|s| s >= crate::worker_records::ANSWER_VIRTUAL_MS) || (spent.is_some() && stalled_polls >= 2) {
        return "give up";
    }
    "wait"
}
// …and whether a wait that ran out of its guard ran out on a hang, the worker to be ended: its thread in its script, neither at
// its inbox nor waiting on the network, however slow.
pub(crate) fn hung_for_ruby(guard_out: bool, at_inbox: bool, on_network: bool) -> bool {
    guard_out && !at_inbox && !on_network
}

// Whether `clients.claim()` of the registration at `scope` claims a client whose URL is `href` (Service Workers §4.3.4):
// the client's in that scope — its URL starts with it — and that is its LONGEST matching registration: where a strictly
// longer one of `scopes`, the origin's registrations, covers it too, a more specific worker controls it, not the claiming
// one (claim-not-using-registration).
pub(crate) fn claims(href: &str, scope: &str, scopes: &[String]) -> bool {
    !scope.is_empty() && href.starts_with(scope) && !scopes.iter().any(|s| s.len() > scope.len() && href.starts_with(s.as_str()))
}

// What a service worker's realm is spawned with (the host's, `run_worker`): its registration's number and scope, its
// updateViaCache mode, and the Update probe's responses of the scripts it imports (its script resource map's — Service Workers §3.1.4 "Update", each a JSON record), which its
// `importScripts` take, each once, in place of a fetch — and whether it is past installing (`swInstalled`), after which
// it imports what its script resource map holds alone.
#[derive(Default)]
pub(crate) struct ServiceWorkerGlobal {
    registration: u32,
    scope: String,
    update_via_cache: String,
    probed_imports: std::collections::HashMap<String, String>,
    installed: bool,
    soft_update_coming: bool,
    // The reserved clients of the navigations whose fetch events it has not answered yet, in the order taken: each id, and
    // whether a `clients.get` of it waits (`swBreakSelfWait`).
    reserving: Vec<(String, bool)>,
    // The `clients.get` calls waiting on a client not execution ready yet, by its id: their promises' resolve functions,
    // in the order called (`swClientWait`, `swClientWaiters`).
    client_waiters: Vec<(String, v8::Global<v8::Function>)>,
}

impl ServiceWorkerGlobal {
    // Whether it is past installing — its install event's lifetime promises settled, whatever came of them: an
    // `importScripts` of a URL its script resource map does not hold a NetworkError then (Service Workers §4.3
    // "importScripts(urls)": its state past `parsed` and `installing`).
    pub(crate) fn installed(&self) -> bool {
        self.installed
    }
    // Whether a Soft Update of its registration is coming, its timer the platform's: `swSoftUpdateLater`.
    pub(crate) fn soft_update_coming(&self) -> bool {
        self.soft_update_coming
    }
    // The cache mode its `importScripts` fetches in: `no-cache` under an updateViaCache of `none` (every import
    // revalidated), else none (the HTTP cache read).
    pub(crate) fn import_cache_mode(&self) -> Option<&'static str> {
        (self.update_via_cache == "none").then_some("no-cache")
    }
    // The Update probe's record of the script at `url`, as JSON — taken: a second import of it fetches.
    pub(crate) fn take_probed_import(&mut self, url: &str) -> Option<String> {
        self.probed_imports.remove(url)
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    crate::dom::register(scope, ns, "swGlobalInit", global_init_op, context_id);
    crate::dom::register(scope, ns, "swGlobal", global_op, context_id);
    crate::dom::register(scope, ns, "swInstalled", installed_op, context_id);
    crate::dom::register(scope, ns, "swReserving", reserving_op, context_id);
    crate::dom::register(scope, ns, "swReservingOver", reserving_over_op, context_id);
    crate::dom::register(scope, ns, "swClientWait", client_wait_op, context_id);
    crate::dom::register(scope, ns, "swClientWaiters", client_waiters_op, context_id);
    crate::dom::register(scope, ns, "swSelfWaits", self_waits_op, context_id);
    crate::dom::register(scope, ns, "swSoftUpdateLater", soft_update_later_op, context_id);
    crate::dom::register(scope, ns, "swSoftUpdateDue", soft_update_due_op, context_id);
    crate::dom::register(scope, ns, "swResponseFilter", response_filter_op, context_id);
    crate::dom::register(scope, ns, "swFilterAnswer", filter_answer_op, context_id);
}

// __dom.swGlobalInit(registration, scope, updateViaCache, importsJson): the calling realm a service worker's, spawned with
// these (`ServiceWorkerGlobal`) — `importsJson` an object of the probe's records by URL, or null.
fn global_init_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let text = |scope: &mut v8::PinScope<'_, '_>, i| (!args.get(i).is_null_or_undefined()).then(|| args.get(i).to_rust_string_lossy(scope));
    let registration = args.get(0).uint32_value(scope).unwrap_or(0);
    let probed_imports = text(scope, 3)
        .and_then(|json| serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&json).ok())
        .map(|map| map.into_iter().map(|(url, record)| (url, record.to_string())).collect())
        .unwrap_or_default();
    let global = ServiceWorkerGlobal { registration, scope: text(scope, 1).unwrap_or_default(), update_via_cache: text(scope, 2).unwrap_or_default(), probed_imports, ..Default::default() };
    let cid = crate::dom::realm_id(scope, &args);
    if let Some(s) = crate::dom::realm(scope, cid).realm_state_mut(cid) {
        s.service_worker = Some(global);
    }
}
// __dom.swGlobal() -> `[scope, updateViaCache, registration]` of the calling service worker's realm ('' for a mode it was
// given none of), or undefined for another realm.
fn global_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope, &args);
    let Some(g) = crate::dom::realm(scope, cid).realm_state(cid).and_then(|s| s.service_worker.as_ref()) else { return };
    let (sw_scope, uvc, registration) = (g.scope.clone(), g.update_via_cache.clone(), g.registration);
    fn string<'s>(scope: &mut v8::PinScope<'s, '_>, s: &str) -> v8::Local<'s, v8::Value> {
        v8::String::new(scope, s).map_or_else(|| v8::undefined(scope).into(), Into::into)
    }
    let items: [v8::Local<'_, v8::Value>; 3] = [string(scope, &sw_scope), string(scope, &uvc), v8::Integer::new_from_unsigned(scope, registration).into()];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.swInstalled(): the calling service worker past installing — its install event's lifetime promises settled,
// whatever came of them.
fn installed_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope, &args);
    if let Some(g) = crate::dom::realm(scope, cid).realm_state_mut(cid).and_then(|s| s.service_worker.as_mut()) {
        g.installed = true;
    }
}
// A navigation's reserved client, as a service worker's fetch event of it is dispatched, until it is answered: a `clients.get`
// of it waits for its document to be execution ready — which the response the event withholds makes — so a handler that
// awaits one while nothing else of the worker's is under way waits for good, the deadlock `swBreakSelfWait` breaks.
impl ServiceWorkerGlobal {
    fn reserve(&mut self, id: String) {
        match self.reserving.iter_mut().find(|(r, _)| *r == id) {
            Some(entry) => entry.1 = false,
            None => self.reserving.push((id, false)),
        }
    }
    fn reserved_over(&mut self, id: &str) {
        self.reserving.retain(|(r, _)| r != id);
    }
    fn reserved_waited(&mut self, id: &str) {
        if let Some(entry) = self.reserving.iter_mut().find(|(r, _)| r == id) {
            entry.1 = true;
        }
    }
    // The reserved clients a `clients.get` waits on, in the order their events were taken.
    fn self_waits(&self) -> impl Iterator<Item = &str> {
        self.reserving.iter().filter(|(_, waited)| *waited).map(|(id, _)| id.as_str())
    }
}
fn with_global(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, f: impl FnOnce(&mut ServiceWorkerGlobal, String)) {
    let cid = crate::dom::realm_id(scope, args);
    let id = args.get(0).to_rust_string_lossy(scope);
    if let Some(g) = crate::dom::realm(scope, cid).realm_state_mut(cid).and_then(|s| s.service_worker.as_mut()) {
        f(g, id);
    }
}
// __dom.swReserving(id) — the fetch event of the navigation that reserved client `id` dispatched.
fn reserving_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    with_global(scope, &args, |g, id| g.reserve(id));
}
// __dom.swReservingOver(id) — …answered.
fn reserving_over_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    with_global(scope, &args, |g, id| g.reserved_over(&id));
}
// __dom.swClientWait(id, resolve) — a `clients.get` of client `id`, not execution ready yet, waits on it (Service Workers
// §4.4.1 "wait for either client's execution ready flag to be set or for client's discarded flag to be set"): `resolve`
// its promise's, called as the client settles (`swClientWaiters`) — and, the reserved client of a navigation whose event
// is unanswered, a wait a deadlock may break (`swSelfWaits`).
fn client_wait_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(resolve) = v8::Local::<v8::Function>::try_from(args.get(1)) else { return };
    let resolve = v8::Global::new(scope, resolve);
    with_global(scope, &args, |g, id| {
        g.reserved_waited(&id);
        g.client_waiters.push((id, resolve));
    });
}
// __dom.swClientWaiters(id) -> the resolve functions of the `clients.get` calls waiting on client `id`, taken — undefined
// for none.
fn client_waiters_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let mut taken = Vec::new();
    with_global(scope, &args, |g, id| {
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut g.client_waiters).into_iter().partition(|(w, _)| *w == id);
        g.client_waiters = rest;
        taken = mine;
    });
    if taken.is_empty() {
        return;
    }
    let items: Vec<v8::Local<'_, v8::Value>> = taken.into_iter().map(|(_, resolve)| v8::Local::new(scope, resolve).into()).collect();
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.swSelfWaits() -> the reserved clients a `clients.get` waits on whose navigations' events are unanswered; undefined
// for none, no array made (asked at every idle poll of the worker's).
fn self_waits_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope, &args);
    let ids: Vec<String> = crate::dom::realm(scope, cid).realm_state(cid).and_then(|s| s.service_worker.as_ref()).map_or_else(Vec::new, |g| g.self_waits().map(str::to_owned).collect());
    if ids.is_empty() {
        return;
    }
    let items: Vec<v8::Local<'_, v8::Value>> = ids.iter().filter_map(|id| v8::String::new(scope, id)).map(Into::into).collect();
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// A Soft Update's delay, in the calling service worker's time (Handle Fetch: "If shouldSoftUpdate is true, then in parallel run
// the Soft Update algorithm"): each navigation's script request came about 1 s after its load in Firefox, 1.6 s in Chrome,
// measured — the page that navigation made under way.
const SOFT_UPDATE_DELAY_MS: u32 = 1000;
// __dom.swSoftUpdateLater() -> the ms until a Soft Update asked now, -1 where one is coming already: one at a time.
fn soft_update_later_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope, &args);
    let Some(g) = crate::dom::realm(scope, cid).realm_state_mut(cid).and_then(|s| s.service_worker.as_mut()) else { return rv.set_int32(-1) };
    if std::mem::replace(&mut g.soft_update_coming, true) {
        return rv.set_int32(-1);
    }
    rv.set_uint32(SOFT_UPDATE_DELAY_MS);
}
// __dom.swSoftUpdateDue(): it has come.
fn soft_update_due_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope, &args);
    if let Some(g) = crate::dom::realm(scope, cid).realm_state_mut(cid).and_then(|s| s.service_worker.as_mut()) {
        g.soft_update_coming = false;
    }
}

// Fetch's main fetch on a response that is not filtered, a `new Response()` of a handler's or a cache's ("If response is not a
// network error and response is not a filtered response"): the filtered response of a request's tainting — "basic" for a
// request of a mode `navigate`, or of the client's origin; "opaque" for a `no-cors` one; else "cors". (A redirect isn't filtered:
// HTTP fetch follows it first. Chrome and Firefox leave such a response "basic" whatever the request, its headers and body
// intact: the text rules, the app reading its own no-cors synthetic body the cost.) Empty for one already filtered.
fn response_filter(kind: &str, status: i32, mode: &str, url: &str, origin: &str) -> &'static str {
    if kind != "default" || matches!(status, 301 | 302 | 303 | 307 | 308) {
        return "";
    }
    if mode == "navigate" || Url::parse(url, None).is_ok_and(|u| u.origin() == origin) {
        return "basic";
    }
    if mode == "no-cors" { "opaque" } else { "cors" }
}
// The headers a filtered response of `filter` keeps, of those named `names` (their indices): a "basic" one's all but the
// forbidden response-header names; a "cors" one's those the CORS-safelisted response-header names and its
// `Access-Control-Expose-Headers` (`expose`; its `*` not for a `credentialed` request) expose, none forbidden
// (`cors::exposed`); an "opaque" one's none (Fetch "basic filtered response", "CORS filtered response", "opaque filtered
// response").
fn kept_headers(filter: &str, names: &[Vec<u8>], expose: Option<&str>, credentialed: bool) -> Vec<usize> {
    match filter {
        "basic" => (0..names.len()).filter(|&i| !crate::fetch_rules::forbidden_response_header(&names[i].to_ascii_lowercase())).collect(),
        "cors" => crate::cors::exposed(names.iter().map(Vec::as_slice), expose, credentialed),
        _ => Vec::new(),
    }
}
// __dom.swResponseFilter(type, status, mode, url, origin) -> `response_filter`, `origin` the client's.
fn response_filter_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let kind = args.get(0).to_rust_string_lossy(scope);
    let status = args.get(1).int32_value(scope).unwrap_or(0);
    let [mode, url, origin] = [2, 3, 4].map(|i| args.get(i).to_rust_string_lossy(scope));
    if let Some(s) = v8::String::new(scope, response_filter(&kind, status, &mode, &url, &origin)) {
        rv.set(s.into());
    }
}
// __dom.swFilterAnswer(wire, filter, credentialed): a handler's answer — `wire`, the wire form of a Response
// (response-wire.js) — the filtered response of `filter` (`response_filter`; '' none) a request, `credentialed` or not, is
// handed over, in place: its `type` the filter's and its headers those it keeps (`kept_headers`); an opaque one's status,
// headers, body and URL none, its status, Content-Type and bytes riding apart (`render_*`) as an opaque network
// response's do, for what renders it.
fn filter_answer_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(wire) = v8::Local::<v8::Object>::try_from(args.get(0)) else { return };
    let filter = args.get(1).to_rust_string_lossy(scope);
    let filter = filter.as_str();
    if !matches!(filter, "basic" | "cors" | "opaque") {
        return;
    }
    let set = |scope: &mut v8::PinScope<'_, '_>, key: &str, value: v8::Local<'_, v8::Value>| {
        if let Some(k) = v8::String::new(scope, key) {
            wire.set(scope, k.into(), value);
        }
    };
    let filter_name = v8::String::new(scope, filter).map(Into::into).unwrap_or_else(|| v8::undefined(scope).into());
    set(scope, "type", filter_name);
    let headers = crate::dom::member(scope, wire, "headers").and_then(|h| v8::Local::<v8::Object>::try_from(h).ok());
    let names: Vec<v8::Local<'_, v8::Value>> = match headers.and_then(|h| h.get_own_property_names(scope, Default::default())) {
        Some(list) => (0..list.length()).filter_map(|i| list.get_index(scope, i)).collect(),
        None => Vec::new(),
    };
    let bytes: Vec<Vec<u8>> = names.iter().map(|n| n.to_rust_string_lossy(scope).into_bytes()).collect();
    let header = |scope: &mut v8::PinScope<'_, '_>, name: &[u8]| {
        let i = bytes.iter().position(|b| b.eq_ignore_ascii_case(name))?;
        headers.and_then(|h| h.get(scope, names[i])).filter(|v| !v.is_null_or_undefined()).map(|v| v.to_rust_string_lossy(scope))
    };
    if filter == "opaque" {
        let content_type = header(scope, b"content-type");
        for (from, to) in [("status", "render_status"), ("body_b64", "render_b64")] {
            let value = crate::dom::member(scope, wire, from).unwrap_or_else(|| v8::undefined(scope).into());
            set(scope, to, value);
        }
        let content_type = match content_type.and_then(|c| v8::String::new(scope, &c)) {
            Some(c) => c.into(),
            None => v8::undefined(scope).into(),
        };
        set(scope, "render_ct", content_type);
        let empty: v8::Local<'_, v8::Value> = v8::String::empty(scope).into();
        for key in ["body_b64", "statusText", "url"] {
            set(scope, key, empty);
        }
        let (yes, zero) = (v8::Boolean::new(scope, true).into(), v8::Integer::new(scope, 0).into());
        set(scope, "body_null", yes);
        set(scope, "status", zero);
    }
    let expose = header(scope, b"access-control-expose-headers");
    let kept = kept_headers(filter, &bytes, expose.as_deref(), args.get(2).boolean_value(scope));
    let shown = v8::Object::new(scope);
    for i in kept {
        if let Some(value) = headers.and_then(|h| h.get(scope, names[i])) {
            shown.set(scope, names[i], value);
        }
    }
    set(scope, "headers", shown.into());
}


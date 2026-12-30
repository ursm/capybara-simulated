// A worker's `importScripts` of one URL (HTML "importing scripts and libraries", its "fetch a classic worker-imported
// script"): a service worker's script resource map first — a URL it imported before is run again from it, before any
// fetch exists, so no fetch event fires for it (Service Workers §3.1.4) — and none it does not hold past installing
// (§4.3 "importScripts(urls)"); else a `data:` or `blob:` URL's own body, the Update probe's response where an update
// spawned the worker, its controlling service worker's answer, or the network's; judged as a worker-imported script's
// (subresource_judge.rs `judge`), its errors muted where it is of another origin — and the Resource Timing entry its
// fetch files where there was one that came to a response (HTML: its request's initiator type "other"). The bindings
// (workers.js `importScripts`) run what this answers.

use crate::dom::{realm, realm_id};
use crate::font_files::Terminated;
use crate::subresource_judge::{facts_of, judge, Consumer, J_WORKER_IMPORT, SRC_NETWORK, SRC_SCHEME, V_CROSS_ORIGIN, V_OK};
use crate::dom::member;
use crate::resource_timing::WorkerLeg;
use crate::subresource_obtain::{call, sw_answer, text, H_IMPORT_NETWORK, H_SW_IMPORT};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "workerImport", worker_import_op);
}

// A script the worker imported: its source text, whether its errors are muted, and its base URL — its response's, after
// its redirects (HTML "fetch a classic worker-imported script": "creating a classic script given …, response's URL"),
// the one asked for where the response names none: a service worker's made one; a muted script's `about:blank`, which shows
// the page nothing of where it came from ("creating a classic script": "If mutedErrors is true, then set baseURL to
// about:blank").
type Imported<'s> = (v8::Local<'s, v8::Value>, bool, String);

// __dom.workerImport(url, host, start) -> `[body, muted, entry, referring]` of the script the calling worker imports from
// `url` (its source text — null where it failed to load — whether its errors are muted, and the referring script number
// the `import()`s it makes name: module_map.rs), `host` the bindings' (subresource-host.js), `start` the time its fetch
// began; `entry` the description of the Resource Timing entry its fetch files (performance.js `recordResourceTiming`),
// undefined for none.
fn worker_import_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(1)) else { return rv.set_null() };
    let url = args.get(0).to_rust_string_lossy(scope);
    let start = args.get(2);
    let cid = realm_id(scope);
    let mut entry = None;
    let imported = match worker_import(scope, host, cid, &url, &mut entry) {
        Ok(imported) => imported,
        Err(Terminated) => return,
    };
    let (body, muted, referring) = match imported {
        Some((body, muted, base)) => (body, muted, crate::module_map::worker_referring(scope, cid, &base)),
        None => (v8::null(scope).into(), false, 0),
    };
    let (muted, referring) = (v8::Boolean::new(scope, muted).into(), v8::Number::new(scope, referring as f64).into());
    let entry = match entry {
        // (…a service worker's answer the entry's facts as one, the network's as its response)
        Some((resp, answered, leg)) => {
            let desc = v8::Object::new(scope);
            let worker = WorkerLeg::value(scope, leg);
            for (key, value) in [("worker", worker), ("name", text(scope, &url)), ("startTime", start), (if answered { "answer" } else { "resp" }, resp.into())] {
                let key = v8::String::new(scope, key).unwrap();
                desc.set(scope, key.into(), value);
            }
            desc.into()
        }
        None => v8::undefined(scope).into(),
    };
    rv.set(v8::Array::new_with_elements(scope, &[body, muted, entry, referring]).into());
}

// (…`entry` the response its fetch's Resource Timing entry is filed of, whether a service worker answered it, and its
// request's time with that worker)
fn worker_import<'s>(scope: &mut v8::PinScope<'s, '_>, host: v8::Local<'_, v8::Function>, cid: i32, url: &str, entry: &mut Option<(v8::Local<'s, v8::Object>, bool, Option<WorkerLeg>)>) -> Result<Option<Imported<'s>>, Terminated> {
    let Some(state) = realm(scope, cid).realm_state_mut(cid) else { return Ok(None) };
    let handle = state.identity.worker_handle();
    let service = state.service_worker.is_some();
    if let Some((source, muted, base)) = state.script_resources.get(url).filter(|_| service).cloned() {
        return Ok(Some((crate::dom::utf16_value(scope, &source), muted, base)));
    }
    let worker = state.service_worker.as_mut();
    if worker.as_ref().is_some_and(|g| g.installed()) {
        return Ok(None);
    }
    // (…its fetch's: Fetch "main fetch" step 7, what of the worker's own policies blocks it)
    if crate::csp::request_blocked(scope, cid, url, crate::subresource_plan::destination_bits("script"), None) {
        return Ok(None);
    }
    let worker = realm(scope, cid).realm_state_mut(cid).and_then(|s| s.service_worker.as_mut());
    let cache_mode = worker.as_ref().and_then(|g| g.import_cache_mode());
    let probed = worker.and_then(|g| g.take_probed_import(url));
    let probed_none = probed.is_none();
    // (…a data: or blob: URL's its own — no server to ask, no fetch event — its body UTF-8 decoded, as any
    // worker-imported script's is, whatever its MIME type: the JavaScript MIME type check is an HTTP(S) response's; a
    // UTF-8 BOM taken off and no other, UTF-16's no encoding it names)
    let route = crate::fetch_rules::fetch_route(url, 0, "");
    let (facts, body, source, base) = if matches!(route, crate::fetch_rules::ROUTE_DATA | crate::fetch_rules::ROUTE_BLOB) {
        let Some((bytes, content_type)) = crate::subresource_obtain::scheme_response(scope, host, url)? else { return Ok(None) };
        let (decoded, _) = encoding_rs::UTF_8.decode_with_bom_removal(&bytes);
        (crate::subresource_obtain::scheme_facts(content_type), text(scope, &decoded), SRC_SCHEME, None)
    } else {
        // (…a version an update spawned the Update probe's response — the 404 its byte check saw the one this sees, once
        // per URL — a controlled worker's its service worker's answer, null where it let the request through, and the
        // network's last: a script's request, its cache mode a service worker's updateViaCache's)
        let (mut answered, mut leg) = (false, None);
        let resp = match probed.and_then(|json| v8::String::new(scope, &json)).and_then(|json| v8::json::parse(scope, json)) {
            Some(resp) => Some(resp),
            None => {
                let (u, h) = (text(scope, url), v8::Integer::new_from_unsigned(scope, handle).into());
                let (answer, told) = sw_answer(scope, host, H_SW_IMPORT, &[u, h])?;
                leg = told;
                match answer {
                    Some(answer) => {
                        answered = true;
                        Some(v8::Local::new(scope, answer))
                    }
                    None => {
                        let mode = match cache_mode {
                            Some(m) => text(scope, m),
                            None => v8::undefined(scope).into(),
                        };
                        call(scope, host, H_IMPORT_NETWORK, &[u, mode])?.map(|resp| v8::Local::new(scope, resp))
                    }
                }
            }
        };
        let resp = resp.and_then(|r| v8::Local::<v8::Object>::try_from(r).ok());
        let source = if route == crate::fetch_rules::ROUTE_NETWORK { SRC_NETWORK } else { SRC_SCHEME };
        let facts = facts_of(scope, resp, J_WORKER_IMPORT, source);
        // (…its bytes, where its text is not theirs, UTF-8 decoded as a `data:` one's are)
        let bytes = resp.and_then(|r| member(scope, r, "body_bytes")).and_then(|b| crate::blob_data::bytes_arg(scope, b));
        let body = match bytes {
            Some(bytes) => text(scope, &encoding_rs::UTF_8.decode_with_bom_removal(&bytes).0),
            None => resp.and_then(|r| member(scope, r, "body")).unwrap_or_else(|| v8::String::empty(scope).into()),
        };
        // (…filed where its fetch came to a response, whatever its status or MIME type — no network error's: Fetch
        // "finalize and report timing", a URL list of none — and an Update probe's not this fetch's)
        if !facts.network_error && probed_none {
            *entry = resp.map(|r| (r, answered, leg));
        }
        let base = resp.and_then(|r| member(scope, r, "url")).map(|u| u.to_rust_string_lossy(scope)).filter(|u| !u.is_empty());
        (facts, body, source, base)
    };
    // (…a response that is no ok one — a network error, a 404, a body cut short — a NetworkError, as an HTTP(S) one whose
    // Content-Type is no JavaScript MIME type is)
    let verdict = judge(&Consumer::of(J_WORKER_IMPORT), source, &facts);
    if verdict & V_OK == 0 {
        return Ok(None);
    }
    // A service worker's import, by URL, in its script resource map: the Update algorithm byte-checks imports where the
    // main script came back identical.
    if service {
        let bytes = body.to_rust_string_lossy(scope).into_bytes();
        crate::sw_registry::note_import(realm(scope, cid).sw_registry, handle, url.to_owned(), bytes);
    }
    let muted = verdict & V_CROSS_ORIGIN != 0;
    let base = if muted { "about:blank".to_owned() } else { base.unwrap_or_else(|| url.to_owned()) };
    let units: Option<Vec<u16>> = service.then(|| crate::dom::utf16_arg(scope, body));
    let arena = realm(scope, cid);
    crate::script::note_muted(arena, url, muted);
    // (…entered in the map before it runs: a re-import from inside it finds it)
    if let (Some(units), Some(s)) = (units, arena.realm_state_mut(cid)) {
        s.script_resources.insert(url.to_owned(), (units, muted, base.clone()));
    }
    Ok(Some((body, muted, base)))
}

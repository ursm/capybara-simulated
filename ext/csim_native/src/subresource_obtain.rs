// The fetches the engine makes for a consumer of its own — the images a rendering update owes (rendered.rs), the
// resources connecting an element fetches (subresources.rs `timed_resources`), an `<embed>`'s or an
// `<object>`'s resource, a face's `url()` source (font_files.rs) — in the order of Fetch "fetch": the request planned
// (subresource_plan.rs), a preload of it taken first (preload_map.rs: no fetch then, and no entry of its own), a
// same-origin request of another origin's URL a network error, else a controlling service worker's answer, else a
// scheme's or the network's, and the Resource Timing entry of what answered filed. What reaches past the engine the
// bindings do, through one host function `host(step, …)` (subresource-host.js, which lists its steps): the clock, the
// realm's document, a pending preload's fetch, a service worker's answer — at once, or as a `fetch` event's, later
// (`obtainResume`) — a `blob:` URL's bytes, the network's answer, a font file made of bytes or named by `local()`, and
// the filing of an entry.

use crate::dom::{member, realm, realm_id, register, NodeId, RealmArena};
use crate::font_files::Terminated;
use crate::preload_map::{Body, Taken};
use crate::rendered::OwedFetch;
use crate::resource_timing::WorkerLeg;
use crate::sprites::AskedFor;
use crate::subresource_judge::Facts;
use crate::subresource_plan::{destination, fields, plan_in, J_TIMED};
use crate::subresources::{Landing, Lands, UseEvent};
use std::cell::Cell;

// The host's steps (subresource-host.js `H_*`) — one series with module_map.rs's `H_MODULE_*`, which the same host
// function answers (34 to 36).
pub(crate) const H_NOW: u32 = 0;
pub(crate) const H_SW_ANSWER: u32 = 2;
const H_SW_DISPATCH: u32 = 3;
pub(crate) const H_NETWORK: u32 = 4;
pub(crate) const H_FILE: u32 = 5;
pub(crate) const H_BLOB: u32 = 6;
pub(crate) const H_DOCUMENT: u32 = 7;
const H_FONT_BYTES: u32 = 8;
const H_FONT_NETWORK: u32 = 9;
pub(crate) const H_FETCH: u32 = 11;
const H_LINK_EVENT: u32 = 12;
pub(crate) const H_ASSET: u32 = 13;
pub(crate) const H_CONTROLLER: u32 = 14;
const H_IMAGE_START: u32 = 16;
const H_MEDIA_BYTES: u32 = 18;
pub(crate) const H_FRAME_NAVIGATION: u32 = 20;
pub(crate) const H_LOAD_BLOCKER_SETTLED: u32 = 21;
pub(crate) const H_SW_IMPORT: u32 = 22;
pub(crate) const H_IMPORT_NETWORK: u32 = 23;
const H_LOAD_IMAGE: u32 = 25;
pub(crate) const H_SCRIPT_START: u32 = 27;
pub(crate) const H_SCRIPT_TAKE: u32 = 29;
pub(crate) const H_SCRIPT_FORGET: u32 = 30;
const H_FONT_START: u32 = 31;
pub(crate) const H_FONT_LAND: u32 = 32;
const H_FONT_KNOWN: u32 = 33;
const H_HELD_TEXT: u32 = 37;
const H_SCRIPT_PEEK: u32 = 38;

// A request as the engine made it — its consumer `kind` (`J_*`), its element and document, its `plan`, the realm it is
// made as (its client: its element's node document's) and the sheet that refers it — with its entry's initiator type and
// its start time; kept while a service worker's `fetch` event is to answer it (`RealmArena::obtains`), by the realm
// that made it (`cid`).
#[derive(Clone)]
pub(crate) struct Request {
    cid: i32,
    kind: u32,
    url: String,
    el: Option<NodeId>,
    doc: Option<NodeId>,
    plan: u32,
    client: Option<i32>,
    referrer: Option<String>,
    // (…its `integrity` metadata, as it was made: a link's)
    integrity: String,
    // (…a preload's, its destination, its link's plan of it — `LinkPreload::id`, 0 for one of no plan — and when that was made,
    // on the clock)
    preload: Option<(&'static str, u32, f64)>,
    // (…a media element's or a track's, the load of its element's it is for; an image's, the number of the image coming,
    // which one or several elements wait for: image_requests.rs `Coming`; 0 for none)
    load: u32,
    // (…what a service worker's `fetch` event that is to answer it keeps: `Asked`)
    asked: Option<Asked>,
    initiator: &'static str,
    started: f64,
    // (…its time with the service worker it was offered to, where it was, told as that answers or lets it go)
    leg: Cell<Option<WorkerLeg>>,
}
// …while a service worker is to answer it: its element's object, held — an element with a fetch under way and its
// listeners is no garbage, its answer's events owed to it — and the abort of its fetch the bindings made, which tells the
// worker (subresource-host.js `dispatchToWorker`).
#[derive(Clone)]
pub(crate) struct Asked {
    _holds: Option<v8::Global<v8::Value>>,
    abort: v8::Global<v8::Function>,
}
// …when it started, that time and the plan it was made with, as an image's landing keeps them.
pub(crate) type Start = (f64, Option<WorkerLeg>, u32);
impl Request {
    // (…which the realm `cid`'s discarding, or its document's going, lets go of: it is answered by no one then — one of
    // no document's only the realm's)
    pub(crate) fn of_realm(&self, cid: i32) -> bool {
        self.cid == cid
    }
    pub(crate) fn doc(&self) -> Option<NodeId> {
        self.doc
    }
}

impl RealmArena {
    // Whether realm `cid`'s document's load waits on a request a controlling service worker's `fetch` event is yet to
    // answer: an image's or an audio element's, no later request of the element's aborting it (HTML: an image's fetch
    // delays the load until it ends, a media element's until it has its first frame).
    pub(crate) fn obtains_delay_load(&self, cid: i32) -> bool {
        use crate::subresource_judge::{J_AUDIO, J_IMAGE};
        self.obtains.values().any(|r| {
            r.cid == cid
                && match r.kind {
                    J_IMAGE => self.image_awaited(r.load),
                    J_AUDIO => r.el.is_some_and(|el| self.get(el).is_some() && crate::media::is_current(self, el, r.load)),
                    _ => false,
                }
        })
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "fetchCssImages", fetch_css_images_op);
    register(scope, ns, "fetchTimedResources", fetch_timed_resources_op);
    register(scope, ns, "obtainResume", resume_op);
    register(scope, ns, "preloadsIn", preloads_in_op);
}

// `host(step, …args)` on the page side: what it answers, none for null or undefined, or where it throws — Terminated
// where the script was.
pub(crate) fn call(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, step: u32, args: &[v8::Local<'_, v8::Value>]) -> Result<Option<v8::Global<v8::Value>>, Terminated> {
    let mut all = Vec::with_capacity(args.len() + 1);
    all.push(v8::Integer::new_from_unsigned(scope, step).into());
    all.extend_from_slice(args);
    let undefined = v8::undefined(scope).into();
    v8::tc_scope!(let tc, scope);
    let answer = host.call(tc, undefined, &all);
    if tc.has_terminated() {
        return Err(Terminated);
    }
    Ok(answer.filter(|v| !v.is_null_or_undefined()).map(|v| v8::Global::new(tc, v)))
}
// …the answer of the parser's classic script's request from the asset cache, `[text, facts, bytes]`, whose text the host
// sent by its number (browser.rb `held_text_answer`): the text this isolate holds of that number put in its place — the
// same bundle the cache answers every page with, made a V8 string once — else asked of the host (`H_HELD_TEXT`) and held
// from then on, as many as `HELD_TEXTS` and `HELD_TEXT_UNITS` allow, the oldest let go of first. As it is answered,
// before any other step asks the host again: the host keeps the text it numbered only so long.
fn held_text_in(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, answer: Option<&v8::Global<v8::Value>>) -> Result<(), Terminated> {
    let Some(answer) = answer.map(|a| v8::Local::new(scope, a)).and_then(|a| v8::Local::<v8::Array>::try_from(a).ok()) else { return Ok(()) };
    let Some(number) = answer.get_index(scope, 0).filter(|n| n.is_number()).and_then(|n| n.uint32_value(scope)) else { return Ok(()) };
    let held = crate::dom::dom(scope).held_texts.get(&number).cloned();
    let text: v8::Local<v8::Value> = match held {
        Some(text) => v8::Local::new(scope, text).into(),
        None => {
            let n = v8::Integer::new_from_unsigned(scope, number).into();
            let asked = call(scope, host, H_HELD_TEXT, &[n])?.map(|t| v8::Local::new(scope, t));
            let Some(text) = asked.and_then(|t| v8::Local::<v8::String>::try_from(t).ok()) else {
                answer.set_index(scope, 0, v8::null(scope).into());
                return Ok(());
            };
            let (global, units) = (v8::Global::new(scope, text), text.length());
            let dom = crate::dom::dom(scope);
            while dom.held_texts.len() >= HELD_TEXTS || (!dom.held_texts.is_empty() && dom.held_text_units + units > HELD_TEXT_UNITS) {
                let Some((oldest, gone)) = dom.held_text_order.pop_front() else { break };
                dom.held_texts.remove(&oldest);
                dom.held_text_units -= gone;
            }
            dom.held_texts.insert(number, global);
            dom.held_text_order.push_back((number, units));
            dom.held_text_units += units;
            text.into()
        }
    };
    answer.set_index(scope, 0, text);
    Ok(())
}
// How many classic scripts' texts an isolate holds — an app's bundles, its pages' scripts past the host's threshold — and
// how many code units of them at most: 64 Mi, a few of Discourse's 19 MB chunk.
const HELD_TEXTS: usize = 32;
const HELD_TEXT_UNITS: usize = 64 << 20;
// …the clock the bindings keep.
pub(crate) fn now(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>) -> Result<f64, Terminated> {
    let t = call(scope, host, H_NOW, &[])?;
    Ok(t.and_then(|t| v8::Local::new(scope, t).number_value(scope)).unwrap_or(0.0))
}

// The bytes a body's view is — an empty one's no bytes missing — none for anything but a view.
pub(crate) fn view_bytes(scope: &mut v8::PinScope<'_, '_>, v: v8::Local<'_, v8::Value>) -> Option<Vec<u8>> {
    v.is_array_buffer_view().then(|| crate::blob_data::bytes_arg(scope, v).unwrap_or_default())
}

pub(crate) fn text<'s>(scope: &mut v8::PinScope<'s, '_>, s: &str) -> v8::Local<'s, v8::Value> {
    v8::String::new(scope, s).map_or_else(|| v8::undefined(scope).into(), Into::into)
}
pub(crate) fn text_or_null<'s>(scope: &mut v8::PinScope<'s, '_>, s: Option<&str>) -> v8::Local<'s, v8::Value> {
    match s {
        Some(s) => text(scope, s),
        None => v8::null(scope).into(),
    }
}

// "Consume a preloaded resource" for `request`: what the preload of it had — its
// fetch run first where it was yet to — or None where none answers it, as none does a request of no document's (a
// worker's).
fn preloaded(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request) -> Result<Option<Taken>, Terminated> {
    let Some(doc) = r.doc else { return Ok(None) };
    crate::preload_map::consume(scope, r.cid, (doc, &r.url, destination(r.plan), r.plan), "", host)
}

// The request's `url`, `plan`, referrer and client, as the host's steps take a request.
fn request_args<'s>(scope: &mut v8::PinScope<'s, '_>, r: &Request) -> [v8::Local<'s, v8::Value>; 4] {
    let client = match r.client {
        Some(c) => v8::Integer::new(scope, c).into(),
        None => v8::undefined(scope).into(),
    };
    [text(scope, &r.url), v8::Integer::new_from_unsigned(scope, r.plan).into(), text_or_null(scope, r.referrer.as_deref()), client]
}

// What answered a request, as its entry tells it: the network's facts of its response (`resp`, none for a network
// error), a service worker's answer (`answer`: `{bytes, status, type, headers}`, `{blocked}` for none that is a
// response), or a body the asset cache kept no facts of (its text sizing the entry: an ok status's, none for none).
enum Answered {
    Network(Option<v8::Global<v8::Value>>),
    Worker(v8::Global<v8::Value>),
    Text(Option<v8::Global<v8::Value>>),
}

// Whether its client's Content Security Policy blocks `request` ("should request be blocked": Fetch "main fetch" step 7)
// — a network error then, before a preload, a service worker, a scheme or the network answers it, its entry filed as one
// of no response, as Chrome files it.
fn blocked(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request) -> Result<bool, Terminated> {
    let blocked = crate::csp::request_blocked(scope, r.client.unwrap_or(r.cid), &r.url, r.plan, r.el);
    if blocked && crate::fetch_rules::fetch_route(&r.url, 0, "") == crate::fetch_rules::ROUTE_NETWORK {
        file(scope, host, r, Answered::Network(None))?;
    }
    Ok(blocked)
}

// The network's answer to `request`: the facts of its response, none for a network error — the time its server took counted, which
// it lands that much later for.
fn network_answer(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request) -> Result<Option<v8::Global<v8::Value>>, Terminated> {
    let args = request_args(scope, r);
    call(scope, host, H_NETWORK, &args)
}

// A controlling service worker's answer to a request (`step`: `H_SW_ANSWER`, a worker's import's `H_SW_IMPORT`), awaited in place — none where no worker controls the
// document, or the one that does let it through — and the request's time with it (`WorkerLeg`; none where none was asked).
pub(crate) fn sw_answer(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, step: u32, args: &[v8::Local<'_, v8::Value>]) -> Result<(Option<v8::Global<v8::Value>>, Option<WorkerLeg>), Terminated> {
    let Some(answer) = call(scope, host, step, args)? else { return Ok((None, None)) };
    let local = v8::Local::new(scope, &answer);
    if local.is_array() {
        return Ok((None, WorkerLeg::of(scope, local)));
    }
    let leg = v8::Local::<v8::Object>::try_from(local).ok().and_then(|answer| member(scope, answer, "leg")).and_then(|leg| WorkerLeg::of(scope, leg));
    Ok((Some(answer), leg))
}
// …to `request`, which keeps its time with it.
fn asked_worker(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request, args: &[v8::Local<'_, v8::Value>]) -> Result<Option<v8::Global<v8::Value>>, Terminated> {
    let (answer, leg) = sw_answer(scope, host, H_SW_ANSWER, args)?;
    r.leg.set(leg);
    Ok(answer)
}

// The entry of `request` filed (performance.js `recordResourceTiming`) — none of an image's or a font's a sheet that is
// not origin-clean asked for (sheet_fetch.rs `tells_of_fetches`).
fn file(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request, answered: Answered) -> Result<(), Terminated> {
    if !told(scope, r) {
        return Ok(());
    }
    let desc = entry_desc(scope, r, answered);
    file_described(scope, host, desc)
}
fn told(scope: &mut v8::PinScope<'_, '_>, r: &Request) -> bool {
    r.initiator != "css" || crate::sheet_fetch::tells_of_fetches(realm(scope, r.cid), r.cid, r.referrer.as_deref())
}
// …of one that lands later, as its response `resp` arrived and as it is where that is cancelled: none of one that files none.
fn entries_of(scope: &mut v8::PinScope<'_, '_>, r: &Request, resp: Option<v8::Global<v8::Value>>) -> Option<[v8::Global<v8::Value>; 2]> {
    told(scope, r).then(|| [entry_desc(scope, r, Answered::Network(resp)), entry_desc(scope, r, Answered::Network(None))])
}
pub(crate) fn file_described(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, desc: v8::Global<v8::Value>) -> Result<(), Terminated> {
    let desc = v8::Local::new(scope, desc);
    call(scope, host, H_FILE, &[desc]).map(drop)
}
// …its description, for the bindings to file where they file it later (a classic script's, as its load completes).
fn entry_desc(scope: &mut v8::PinScope<'_, '_>, r: &Request, answered: Answered) -> v8::Global<v8::Value> {
    let (field, value) = match answered {
        Answered::Network(Some(resp)) => ("resp", v8::Local::new(scope, resp)),
        Answered::Network(None) => ("resp", v8::null(scope).into()),
        Answered::Worker(answer) => ("answer", v8::Local::new(scope, answer)),
        Answered::Text(Some(body)) => ("body", v8::Local::new(scope, body)),
        Answered::Text(None) => ("body", v8::undefined(scope).into()),
    };
    let status: v8::Local<v8::Value> = match field {
        "body" if !value.is_undefined() => v8::Integer::new(scope, 200).into(),
        _ => v8::undefined(scope).into(),
    };
    let nid = match r.el {
        Some(id) => v8::Number::new(scope, id.to_f64()).into(),
        None => v8::undefined(scope).into(),
    };
    let worker = WorkerLeg::value(scope, r.leg.get());
    let fields = [
        ("name", text(scope, &r.url)),
        ("kind", v8::Integer::new_from_unsigned(scope, r.kind).into()),
        ("nid", nid),
        ("plan", v8::Integer::new_from_unsigned(scope, r.plan).into()),
        ("initiatorType", text(scope, r.initiator)),
        ("startTime", v8::Number::new(scope, r.started).into()),
        ("worker", worker),
        (field, value),
        ("status", status),
    ];
    let desc = v8::Object::new(scope);
    for (k, v) in fields {
        if !v.is_undefined() {
            let k = text(scope, k);
            desc.set(scope, k, v);
        }
    }
    v8::Global::new(scope, v8::Local::<v8::Value>::from(desc))
}

// __dom.fetchCssImages(doc, host): the images the rendering update owes (rendered.rs `take_owed_css_images`) fetched for
// `doc`, each for its `css` (or `body`) Resource Timing entry — none where `doc` is none (a document with no root now,
// the images let go all the same). A browser fetches a `background-image` / `cursor` / `list-style-image` `url()` when a
// rendered element uses it, whether anything looks at the page or not: a page observes it by its service worker's `fetch`
// event (destination `image`) and its entry, and a screenshot draws it (paint/images.rs).
fn fetch_css_images_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let doc = crate::dom::nid_arg(scope, &args, 0);
    let owed = crate::rendered::take_owed_css_images(scope);
    let (Some(doc), Ok(host)) = (doc, v8::Local::<v8::Function>::try_from(args.get(1))) else { return };
    let cid = realm_id(scope);
    for (what, url, referrer) in owed {
        let fetched = match what {
            OwedFetch::Image(kind, initiator) => fetch_css_image(scope, cid, doc, host, kind, initiator, url, referrer),
            OwedFetch::Document(asked) => fetch_css_document(scope, (cid, doc), host, url, asked, referrer),
        };
        if fetched.is_err() {
            return;
        }
    }
}

// …one of them, referred by the sheet that declared it — `referrer` its location, None its document's (CSS Values 4 "fetch
// a style resource": no-cors, credentials `include`, under that sheet's referrer policy where its response set one —
// Referrer Policy §7). Its answer is a controlling service worker's first, whose network error is no image and whose
// fall-through goes to the network, landing as late as its server took (image_requests.rs `css_image_coming`). What it obtained is kept as it came: only a screenshot decodes it, or an image element
// that asks for the URL after. One an image element of the document has, or has coming, is that one: no request, no entry
// (Chrome 159 and Firefox 162, whatever its response's caching says, 2026-12-28).
fn fetch_css_image(scope: &mut v8::PinScope<'_, '_>, cid: i32, doc: NodeId, host: v8::Local<'_, v8::Function>, kind: u32, initiator: &'static str, url: String, referrer: Option<String>) -> Result<(), Terminated> {
    let mode = crate::image_requests::css_mode(kind);
    if crate::image_requests::share_with_css(scope, cid, mode, &url) {
        return Ok(());
    }
    let started = now(scope, host)?;
    let plan = plan_in(realm(scope, cid), kind, None, Some(doc), referrer.as_deref());
    let r = Request { cid, kind, url, el: None, doc: Some(doc), plan, client: None, referrer, integrity: String::new(), preload: None, load: 0, asked: None, initiator, started, leg: Cell::default() };
    if blocked(scope, host, &r)? {
        return Ok(());
    }
    let (mut shared, mut fresh_until) = (None, 0.0);
    let body = if let Some(Taken { response, wait }) = preloaded(scope, host, &r)? {
        // (…one still to come lands with it)
        if wait > 0.0 {
            let tainted = response.as_ref().is_some_and(|response| css_image_tainted(&r, &response.facts()));
            let image = response.and_then(|response| decode_image(&response.body(scope)));
            crate::image_requests::css_image_coming(scope, host, (cid, mode, r.url), image, (tainted, 0.0), None, wait);
            return Ok(());
        }
        response.map(|response| response.into_bytes(scope))
    } else {
        let args = request_args(scope, &r);
        match asked_worker(scope, host, &r, &args)? {
            Some(answer) => {
                let body = worker_body(scope, &answer);
                file(scope, host, &r, Answered::Worker(answer))?;
                body
            }
            // (…a `blob:` URL's its entry's in the blob URL store)
            None => match css_image_answer(scope, host, &r, mode)? {
                None => return Ok(()),
                Some((None, ..)) if crate::fetch_rules::fetch_route(&r.url, 0, "") == crate::fetch_rules::ROUTE_BLOB => scheme_response(scope, host, &r.url)?.map(|(body, _)| body),
                Some((body, tainted, fresh)) => {
                    fresh_until = fresh;
                    shared = Some((mode, tainted));
                    body
                }
            },
        }
    };
    if let Some(body) = body.filter(|b| !b.is_empty()) {
        let arena = realm(scope, cid);
        if let Some(shared) = shared {
            arena.css_image_shared(cid, shared, &r.url, &body, fresh_until);
        }
        arena.css_image_obtained(mode, r.url, |pictures, url| pictures.obtained(mode, url, body, shared));
    }
    Ok(())
}

// …and an SVG document a property names a piece of (sprites.rs), `asked` for so.
fn fetch_css_document(scope: &mut v8::PinScope<'_, '_>, (cid, doc): (i32, NodeId), host: v8::Local<'_, v8::Function>, url: String, asked: AskedFor, referrer: Option<String>) -> Result<(), Terminated> {
    let code = crate::subresources::document_request(realm(scope, cid), &url, asked);
    fetch_timed(scope, (cid, None, doc), host, "css", url, (code, 0), referrer)
}

// …the network's answer to one: its body, whether that taints a canvas, and until when it is fresh — none of one whose server took
// its time, which is coming.
type CssImageAnswer = Option<(Option<Vec<u8>>, bool, f64)>;
fn css_image_answer(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request, mode: crate::image_requests::Mode) -> Result<CssImageAnswer, Terminated> {
    let resp = network_answer(scope, host, r)?;
    let (body, facts, took, fresh_until) = network_body(scope, r, resp.as_ref());
    let tainted = css_image_tainted(r, &facts);
    if took <= 0.0 {
        file(scope, host, r, Answered::Network(resp))?;
        return Ok(Some((body, tainted, fresh_until)));
    }
    let entries = entries_of(scope, r, resp);
    let image = body.as_deref().and_then(decode_image);
    crate::image_requests::css_image_coming(scope, host, (r.cid, mode, r.url.clone()), image, (tainted, fresh_until), entries, took);
    Ok(None)
}

// …whether a response of `facts` to one taints a canvas.
fn css_image_tainted(r: &Request, facts: &Facts) -> bool {
    use crate::subresource_judge::{judge, Consumer, J_IMAGE, SRC_NETWORK, V_CROSS_ORIGIN};
    let consumer = Consumer { kind: J_IMAGE, obtains: 0, module_destination: "", preload_destination: "", integrity: "", body: b"", mode: fields(r.plan).0, quirks: false };
    judge(&consumer, SRC_NETWORK, facts) & V_CROSS_ORIGIN != 0
}

// __dom.fetchTimedResources(el, doc, changed, host): the resources the SVG `<use>` `el` (of document `doc`) fetches as it is
// connected, or as its `href` has `changed` — its external document, and what an instance of that leads to — each once for the
// page (subresources.rs `timed_resources`), fetched in parallel, each its own destination's request (Fetch Metadata) planned by
// its `cors` code (subresource_plan.rs, J_TIMED). A controlling service worker answers each, as any request but a
// plugin's (Handle Fetch), its `fetch` event's answer later (`obtainResume`). Its `load`, or its `error`, is fired at the
// `<use>` as its document lands, or in a task where that has (SVG 2 §15.4: "when the corresponding external resources have
// finished loading"; Chrome 159, where Firefox 162 fires none).
fn fetch_timed_resources_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(3)) else { return };
    let (Some(el), Some(doc)) = (crate::dom::nid_arg(scope, &args, 0), crate::dom::nid_arg(scope, &args, 1)) else { return };
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let url = crate::subresources::use_reference(arena, el, doc);
    if let Some(event) = arena.landings.wait(el, url.as_deref(), args.get(2).is_true()) {
        queue_use_event(scope, event);
    }
    if let Some(url) = url {
        let _ = fetch_timed_of(scope, (cid, el, doc), host, &url);
    }
}
fn fetch_timed_of(scope: &mut v8::PinScope<'_, '_>, (cid, el, doc): (i32, NodeId, NodeId), host: v8::Local<'_, v8::Function>, url: &str) -> Result<(), Terminated> {
    for (initiator, url, code) in crate::subresources::timed_resources(realm(scope, cid), el, url) {
        fetch_timed(scope, (cid, Some(el), doc), host, initiator, url, (code, 0), None)?;
    }
    Ok(())
}

// …one of them: `code` its request's (`timed_resources`), a preload of it taken first, and a same-origin one of
// another origin's URL a network error before any service worker or network (Fetch "main fetch" step 12), filed as one —
// `load` the number of the load it is for, a track's. (`el` its element, none for what CSS names, which `referrer` is the sheet of.)
fn fetch_timed(
    scope: &mut v8::PinScope<'_, '_>,
    (cid, el, doc): (i32, Option<NodeId>, NodeId),
    host: v8::Local<'_, v8::Function>,
    initiator: &'static str,
    url: String,
    (code, load): (u32, u32),
    referrer: Option<String>,
) -> Result<(), Terminated> {
    let started = now(scope, host)?;
    let kind = J_TIMED | code << 8;
    let arena = realm(scope, cid);
    let plan = plan_in(arena, kind, el, Some(doc), referrer.as_deref());
    let client = el.and_then(|el| arena.get(el)).map(|n| n.realm);
    let r = Request { cid, kind, url, el, doc: Some(doc), plan, client, referrer, integrity: String::new(), preload: None, load, asked: None, initiator, started, leg: Cell::default() };
    if blocked(scope, host, &r)? {
        return timed_obtained(scope, host, &r, None, &Facts::default(), None, 0.0);
    }
    if let Some(Taken { response, wait }) = preloaded(scope, host, &r)? {
        let facts = response.as_ref().map(crate::preload_map::Response::facts).unwrap_or_default();
        let body = response.map(|response| response.into_bytes(scope));
        return timed_obtained(scope, host, &r, body.as_deref(), &facts, None, wait);
    }
    if code & 15 == crate::subresources::SAME_ORIGIN_REFUSED {
        file(scope, host, &r, Answered::Network(None))?;
        return timed_obtained(scope, host, &r, None, &Facts::default(), None, 0.0);
    }
    // (…a `data:` or `blob:` URL's its scheme's, no request made)
    if matches!(crate::fetch_rules::fetch_route(&r.url, 0, ""), crate::fetch_rules::ROUTE_DATA | crate::fetch_rules::ROUTE_BLOB) && matches!(initiator, "track" | "other" | "image" | "css") {
        let (body, content_type) = scheme_response(scope, host, &r.url)?.unzip();
        return timed_obtained(scope, host, &r, body.as_deref(), &scheme_facts(content_type.unwrap_or_default()), None, 0.0);
    }
    let Some(r) = dispatch(scope, host, r)? else { return Ok(()) };
    timed_from_network(scope, host, &r)
}
// The file of the `<track>` element `track` of the media element `media` fetched for its load `load`
// (`subresources::track_request`): a preload's, a service worker's or the network's — what it obtains `timed_obtained`'s
// to hand it, as a fetch of its own each time.
pub(crate) fn fetch_track(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, (track, media, doc): (NodeId, NodeId, NodeId), url: String, load: u32) {
    let cid = realm_id(scope);
    let code = crate::subresources::track_request(realm(scope, cid), media, &url);
    let _ = fetch_timed(scope, (cid, Some(track), doc), host, "track", url, (code, load), None);
}
// The body a service worker answered with, asked for as bytes.
fn worker_body(scope: &mut v8::PinScope<'_, '_>, answer: &v8::Global<v8::Value>) -> Option<Vec<u8>> {
    let answer = v8::Local::<v8::Object>::try_from(v8::Local::new(scope, answer)).ok()?;
    member(scope, answer, "bytes").and_then(|b| view_bytes(scope, b))
}
// What the network's answer `resp` to a request comes to: the body the host hands with the facts of an image's or a track's response,
// none for any other, those facts, the time its server took where it was counted (`network_answer`), and
// until when the HTTP cache keeps it fresh, an image's (0 for one it doesn't).
fn network_body(scope: &mut v8::PinScope<'_, '_>, r: &Request, resp: Option<&v8::Global<v8::Value>>) -> (Option<Vec<u8>>, Facts, f64, f64) {
    let resp = resp.map(|resp| v8::Local::new(scope, resp));
    let resp = resp.and_then(|resp| v8::Local::<v8::Object>::try_from(resp).ok());
    let took = slept_of(scope, resp);
    let fresh_until = resp.and_then(|resp| member(scope, resp, "freshUntil")).and_then(|v| v.number_value(scope)).unwrap_or(0.0);
    let facts = crate::subresource_judge::facts_of(scope, resp, r.kind & 0xff, crate::subresource_judge::SRC_NETWORK);
    (resp.and_then(|resp| member(scope, resp, "body")).and_then(|b| view_bytes(scope, b)), facts, took, fresh_until)
}
// …the network's answer to one, and what it obtained (`timed_obtained`).
fn timed_from_network(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request) -> Result<(), Terminated> {
    let resp = network_answer(scope, host, r)?;
    let (body, facts, took, _) = network_body(scope, r, resp.as_ref());
    let entries = entries_of(scope, r, resp);
    timed_obtained(scope, host, r, body.as_deref(), &facts, entries, took)
}
// …what one of them obtained, `body` its body (none for a network error), landing in a task as late as its server took, its
// entry filed then (`entries`: as it arrived, and cancelled; none for one that has filed it, or files none), `took` ms from now: a
// `<use>`'s, the document it references a piece of (sprites.rs), where its status is an ok one and its type XML (Chrome and
// Firefox); an `<image>`'s in one, its image, whatever the status — the document's load waiting for either
// (`use_landed`) — and a track's, its text track's cues (text_tracks.rs `obtained`).
fn timed_obtained(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request, body: Option<&[u8]>, facts: &Facts, entries: Option<[v8::Global<v8::Value>; 2]>, took: f64) -> Result<(), Terminated> {
    if let Some(track) = r.el.filter(|_| r.initiator == "track") {
        if let Some(entries) = entries {
            file_as_landed(scope, host, r, entries, took)?;
        }
        crate::text_tracks::obtained(scope, track, r.load, body.map(<[u8]>::to_vec), took);
        return Ok(());
    }
    let sprite = facts.status.is_some_and(|s| (200..300).contains(&s)) && crate::mime::is_xml(&facts.content_type);
    let body = body.filter(|_| r.initiator == "image" || sprite).map(<[u8]>::to_vec);
    let lands = if r.initiator == "image" { Lands::Image(r.url.clone(), body) } else { Lands::Document((r.url.split('#').next().unwrap_or_default().to_owned(), fields(r.plan).0 == "cors"), body) };
    let (id, data) = landing_task(scope, r.cid, host, lands, entries);
    let gate = queue_gated(scope, None, landed, data, took);
    realm(scope, r.cid).landings.gated(id, gate);
    Ok(())
}
// A landing of realm `cid`'s begun: its number, and the data of its task (`landed`).
fn landing_task<'s>(scope: &mut v8::PinScope<'s, '_>, cid: i32, host: v8::Local<'_, v8::Function>, lands: Lands, entries: Option<[v8::Global<v8::Value>; 2]>) -> (u32, v8::Local<'s, v8::Value>) {
    let id = realm(scope, cid).landings.begin(Landing { lands, gate: None, entries });
    let number = v8::Integer::new_from_unsigned(scope, id).into();
    (id, v8::Array::new_with_elements(scope, &[number, host.into()]).into())
}
// …one the document's load does not wait for, landing in a task `took` ms from now: a hint's (HTML: "A user agent must not
// delay the load event for this link type"), and a media element's or a track's, whose own load has it wait.
fn land_apart(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, cid: i32, lands: Lands, entries: Option<[v8::Global<v8::Value>; 2]>, took: f64) {
    let (_, data) = landing_task(scope, cid, host, lands, entries);
    if let Some(step) = v8::Function::builder(landed).data(data).build(scope) {
        crate::timers::queue_task_in(scope, step, took);
    }
}
// The entry of what `r`'s media element or track fetched filed as its response lands, `took` ms after its request began, ahead
// of what the element's own task does: `entries` as it arrived, and cancelled.
fn file_as_landed(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request, entries: [v8::Global<v8::Value>; 2], took: f64) -> Result<(), Terminated> {
    match r.el.filter(|_| took > 0.0) {
        Some(el) => land_apart(scope, host, r.cid, Lands::Entry(el), Some(entries), took),
        None => {
            let [arrived, _] = entries;
            file_described(scope, host, arrived)?;
        }
    }
    Ok(())
}
// What the element `el` — a link, a media element, a track — fetched and has still to land given up, as it fetches another or
// none: its entry a network error's (Chrome 159 and Firefox 162).
pub(crate) fn landing_dropped(scope: &mut v8::PinScope<'_, '_>, cid: i32, el: NodeId) {
    if let Some(Landing { entries: Some([_, cancelled]), .. }) = realm(scope, cid).landings.take_of(el) {
        file_cancelled(scope, cid, cancelled);
        // (…a link's next of the same URL an entry of its own)
        realm(scope, cid).link_timings.remove(&el);
    }
}
// …a link's prefetch, `from`'s, left to the link `to`, which waits for it too: its landing, or a service worker's answer.
pub(crate) fn prefetch_passed(arena: &mut crate::dom::RealmArena, from: NodeId, to: NodeId) {
    arena.landings.link_passed(from, to);
    for request in arena.obtains.values_mut().filter(|r| r.el == Some(from) && crate::subresource_plan::prefetch(r.plan)) {
        request.el = Some(to);
    }
}
// …over: the `load` of each link that waited for it, or its `error` — none of one disconnected since.
fn prefetch_events(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, el: NodeId, ok: bool) -> Result<(), Terminated> {
    crate::link_loads::prefetch_over(scope, cid, el).into_iter().try_for_each(|el| link_event(scope, host, el, ok))
}
// A task's data, `[value, host]`.
fn with_host<'s>(scope: &mut v8::PinScope<'s, '_>, data: v8::Local<'_, v8::Value>) -> Option<(v8::Local<'s, v8::Value>, v8::Local<'s, v8::Function>)> {
    let data = v8::Local::<v8::Array>::try_from(data).ok()?;
    Some((data.get_index(scope, 0)?, v8::Local::<v8::Function>::try_from(data.get_index(scope, 1)?).ok()?))
}
// A task of `step` the document's load waits for, `due` ms from now: its gate's number (`el` its element, none for none).
fn queue_gated(scope: &mut v8::PinScope<'_, '_>, el: Option<NodeId>, step: impl v8::MapFnTo<v8::FunctionCallback>, data: v8::Local<'_, v8::Value>, due: f64) -> Option<u32> {
    let step = v8::Function::builder(step).data(data).build(scope)?;
    let el = crate::dom::node_value(scope, el);
    let due = v8::Number::new(scope, due.max(0.0)).into();
    crate::dom::call_host_step(scope, "loadGateTask", &[el, step.into(), due])?.uint32_value(scope)
}
// What a `<use>` or a link fetched landed: its entry filed — then a document drawn of from now on, what it leads to fetched, and
// the `load` of every `<use>` that waits for it, or its `error` where it is none; an image in one shown; a link's `load` or
// `error`.
fn landed(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some((id, host)) = with_host(scope, args.data()) else { return };
    let (cid, id) = (realm_id(scope), id.uint32_value(scope).unwrap_or(0));
    let Some(Landing { lands, entries, .. }) = realm(scope, cid).landings.take(id) else { return };
    let filed = entries.map_or(Ok(()), |[arrived, _]| file_described(scope, host, arrived));
    if filed.is_err() {
        return;
    }
    let _ = match lands {
        Lands::Document(asked, body) => sprite_landed(scope, cid, host, asked, body),
        Lands::Image(url, body) => {
            if let Some(body) = body {
                realm(scope, cid).sprite_image_obtained(url, &body);
            }
            Ok(())
        }
        Lands::Link { el, ok } => prefetch_events(scope, cid, host, el, ok),
        Lands::Entry(_) => Ok(()),
        Lands::Preload { id, slot, ok, .. } => preload_landed(scope, host, id, slot, ok),
    };
}
fn sprite_landed(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, asked: crate::sprites::Asked, body: Option<Vec<u8>>) -> Result<(), Terminated> {
    let ok = body.is_some();
    if let Some(body) = body {
        realm(scope, cid).sprite_obtained(asked.clone(), &String::from_utf8_lossy(&body));
        for user in realm(scope, cid).sprite_users() {
            let arena = realm(scope, cid);
            let doc = arena.shadow_including_root(user);
            if let Some(url) = crate::subresources::use_reference(arena, user, doc) {
                fetch_timed_of(scope, (cid, user, doc), host, &url)?;
            }
        }
    }
    // (…none of which asks with CORS)
    if let (url, false) = asked {
        for el in realm(scope, cid).landings.settle(&url, ok) {
            fire_use(scope, (el, url.clone(), ok));
        }
    }
    Ok(())
}
// …a preload's (`run_preload`): the host's slot of its response taken — its cookies stored, its text the asset cache's — and
// its links' events fired, of each whose load task has run and that has planned no other — none of one disconnected since, as a
// prefetch's (Chrome 159 and Firefox 162).
fn preload_landed(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, id: u32, slot: u32, ok: bool) -> Result<(), Terminated> {
    let slot = v8::Integer::new_from_unsigned(scope, slot).into();
    call(scope, host, H_SCRIPT_TAKE, &[slot])?;
    let cid = realm_id(scope);
    for el in preload_ran(realm(scope, cid), id, Ran::Done(ok)) {
        if crate::dom::dom(scope).arena.is_connected(el) {
            link_event(scope, host, el, ok)?;
        }
    }
    Ok(())
}
// __dom.preloadsIn() -> the calling realm's preloads whose responses came in as a script of its document waited, a synchronous
// XMLHttpRequest's: each one's slot taken and its entry filed, ahead of its task, which has its links' events.
fn preloads_in_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let clock = arena.event_loop.now();
    let landed = arena.landings.preloads_in(clock);
    if landed.is_empty() {
        return;
    }
    let Some(host) = crate::dom::call_host_step(scope, "obtainHost", &[]).and_then(|h| v8::Local::<v8::Function>::try_from(h).ok()) else { return };
    for (slot, entries) in landed {
        let slot = v8::Integer::new_from_unsigned(scope, slot).into();
        let filed = entries.map_or(Ok(()), |[arrived, _]| file_described(scope, host, arrived));
        if filed.and_then(|()| call(scope, host, H_SCRIPT_TAKE, &[slot])).is_err() {
            return;
        }
    }
}
// …a link's event.
fn link_event(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, el: NodeId, ok: bool) -> Result<(), Terminated> {
    let (nid, ok) = (v8::Number::new(scope, el.to_f64()).into(), v8::Boolean::new(scope, ok).into());
    call(scope, host, H_LINK_EVENT, &[nid, ok]).map(drop)
}
// The `load` of the `<use>` `el`, or its `error`, for the document `url` it waits for — none where it waits for it no more, or
// is in no document (Chrome 159).
fn fire_use(scope: &mut v8::PinScope<'_, '_>, (el, url, ok): UseEvent) {
    let cid = realm_id(scope);
    if !realm(scope, cid).landings.waited(el, &url) || !crate::dom::dom(scope).arena.is_connected(el) {
        return;
    }
    let el = crate::dom::node_value(scope, Some(el));
    let (ty, no) = (text(scope, if ok { "load" } else { "error" }), v8::Boolean::new(scope, false).into());
    crate::dom::call_host_step(scope, "fireSimpleEvent", &[el, ty, no]);
}
// …in a task, one for all that are due by then.
fn queue_use_event(scope: &mut v8::PinScope<'_, '_>, event: UseEvent) {
    let cid = realm_id(scope);
    if realm(scope, cid).landings.event_due(event) {
        let none = v8::undefined(scope).into();
        queue_gated(scope, None, run_use_events, none, 0.0);
    }
}
fn run_use_events(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    for event in realm(scope, cid).landings.events_due() {
        fire_use(scope, event);
    }
}
// What the `<use>`s, the links and the media elements of realm `cid`'s document fetch still, cancelled as it is aborted (HTML
// "abort a document"): each one's entry a network error's, a `<use>`'s to be fetched again where it is asked for, and the
// `error` of those that wait for it to come — how many the document's load waited for.
pub(crate) fn landings_stop(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> usize {
    let mut waited = 0;
    let host = crate::dom::call_host_step(scope, "obtainHost", &[]).and_then(|h| v8::Local::<v8::Function>::try_from(h).ok());
    for Landing { lands, gate, entries } in realm(scope, cid).landings.take_all() {
        if let Some(gate) = gate {
            crate::load_gates::drop_gate(scope, cid, gate);
            waited += 1;
        }
        if let Some([_, cancelled]) = entries {
            file_cancelled(scope, cid, cancelled);
        }
        let arena = realm(scope, cid);
        match lands {
            Lands::Document((_, true), _) => {}
            Lands::Document((url, false), _) => {
                for el in arena.landings.waiting(&url) {
                    queue_use_event(scope, (el, url.clone(), false));
                }
                realm(scope, cid).timed_resources.remove(&("other", url));
            }
            Lands::Image(url, _) => drop(arena.timed_resources.remove(&("image", url))),
            Lands::Link { el, .. } => {
                arena.link_timings.remove(&el);
                let Some(host) = host else { continue };
                land_apart(scope, host, cid, Lands::Link { el, ok: false }, None, 0.0);
            }
            Lands::Entry(el) => crate::text_tracks::cancelled(scope, el),
            // (…a preload's consumer that comes after has the network error: HTML `preload`)
            Lands::Preload { id, key, slot, .. } => {
                arena.preload_cancelled(&key);
                let links = preload_ran(arena, id, Ran::Done(false));
                let Some(host) = host else { continue };
                let slot = v8::Integer::new_from_unsigned(scope, slot).into();
                let _ = call(scope, host, H_SCRIPT_FORGET, &[slot]);
                for el in links {
                    land_apart(scope, host, cid, Lands::Link { el, ok: false }, None, 0.0);
                }
            }
        }
    }
    waited
}

// `request` handed to the controlling service worker's `fetch` event, its answer the engine's later (`obtainResume`) —
// or, where no worker controls the document (or the URL is no http(s) one), handed back.
fn dispatch(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: Request) -> Result<Option<Request>, Terminated> {
    let cid = r.cid;
    let el = r.el;
    let token = {
        let arena = realm(scope, cid);
        arena.obtain_tokens += 1;
        arena.obtain_tokens
    };
    let mut args = request_args(scope, &r).to_vec();
    args.push(v8::Integer::new_from_unsigned(scope, token).into());
    let integrity = text(scope, &r.integrity);
    args.push(integrity);
    // (…its `Accept` the one Fetch gives a request of none, its plan's: what a worker negotiating a format reads)
    let accept = text(scope, crate::subresource_plan::accept(r.plan));
    args.push(accept);
    // (…kept before the event is dispatched: a worker that is gone answers at once, letting the request through — and its
    // element's object held from before then too, none of the dispatch's own garbage collecting it)
    realm(scope, cid).obtains.insert(token, r);
    let holds = el.map(|el| crate::dom::node_value(scope, Some(el))).filter(|o| !o.is_null()).map(|o| v8::Global::new(scope, o));
    let Some(abort) = call(scope, host, H_SW_DISPATCH, &args)?.and_then(|a| v8::Local::<v8::Function>::try_from(v8::Local::new(scope, a)).ok()) else {
        return Ok(realm(scope, cid).obtains.remove(&token));
    };
    let asked = Asked { _holds: holds, abort: v8::Global::new(scope, abort) };
    // (…unless it was answered already, as it was dispatched)
    if let Some(r) = realm(scope, cid).obtains.get_mut(&token) {
        r.asked = Some(asked);
    }
    Ok(None)
}

// The request of the image coming numbered `coming` (realm `cid`'s) aborted, as "update the image data" aborts it (HTML
// "abort the image request": "abort any instance of the fetching algorithm") — a service worker's `fetch` event that is
// to answer it told where `told`, its request's signal aborted (Service Workers "Create Fetch Event and Dispatch") — and what
// it answers dropped, its entry a network error's (Chrome 159 and Firefox 162, 2026-12-29).
pub(crate) fn drop_image_request(scope: &mut v8::PinScope<'_, '_>, cid: i32, coming: u32, told: bool) {
    let obtains = &mut realm(scope, cid).obtains;
    let Some(token) = obtains.iter().find(|(_, r)| r.kind == crate::subresource_judge::J_IMAGE && r.load == coming).map(|(t, _)| *t) else { return };
    let Some(request) = obtains.remove(&token) else { return };
    let entry = entry_desc(scope, &request, Answered::Network(None));
    file_cancelled(scope, request.cid, entry);
    let Some(abort) = request.asked.filter(|_| told).map(|a| a.abort) else { return };
    let abort = v8::Local::new(scope, abort);
    let recv = v8::undefined(scope).into();
    abort.call(scope, recv, &[]);
}

// `entry`, of a fetch cancelled, filed in the timeline of the document it was made for, realm `realm`'s.
pub(crate) fn file_cancelled(scope: &mut v8::PinScope<'_, '_>, realm: i32, entry: v8::Global<v8::Value>) {
    let Some(context) = crate::dom::dom(scope).realm_contexts.get(&realm).cloned() else { return };
    let context = v8::Local::new(scope, context);
    let scope = &mut v8::ContextScope::new(scope, context);
    let entry = v8::Local::new(scope, entry);
    crate::dom::call_host_step(scope, "fetchCancelled", &[entry]);
}

// __dom.obtainResume(token, answer, redirected, render, host, leg): a service worker's `fetch` event's answer to the request
// `token` named (`fetch_timed`'s, a link's, an image's) — `answer` its facts as an entry reads them (sw-client.js
// `workerAnswerFacts`, `{blocked}` for a network error), `redirected` whether the response it answered with says it was,
// `render` an opaque one's bytes, which an image paints though no script reads them — or null where it let the request
// through, which the network answers then: the request as it was made, whatever its element is now — `leg` its time with the worker
// (resource_timing.rs `WorkerLeg`). An answer Fetch
// "HTTP fetch" step 5.5 does not let answer it is a network error.
fn resume_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(4)) else { return };
    let token = args.get(0).uint32_value(scope).unwrap_or(0);
    let cid = realm_id(scope);
    let Some(r) = realm(scope, cid).obtains.remove(&token) else { return };
    r.leg.set(WorkerLeg::of(scope, args.get(5)));
    if r.kind & 0xff == crate::subresource_judge::J_AUDIO {
        let render = view_bytes(scope, args.get(3));
        let _ = audio_answered(scope, host, &r, v8::Local::<v8::Object>::try_from(args.get(1)).ok(), args.get(2).is_true(), render);
        return;
    }
    if r.kind & 0xff == crate::subresource_judge::J_IMAGE {
        let render = view_bytes(scope, args.get(3));
        let _ = image_answered(scope, host, &r, v8::Local::<v8::Object>::try_from(args.get(1)).ok(), args.get(2).is_true(), render);
        return;
    }
    if r.kind & 0xff == crate::subresource_judge::J_LINK {
        let _ = prefetch_answered(scope, host, &r, v8::Local::<v8::Object>::try_from(args.get(1)).ok(), args.get(2).is_true());
        return;
    }
    let Ok(answer) = v8::Local::<v8::Object>::try_from(args.get(1)) else {
        let _ = timed_from_network(scope, host, &r);
        return;
    };
    let kind = member(scope, answer, "type").map_or_else(|| "default".to_owned(), |t| t.to_rust_string_lossy(scope));
    let blocked = member(scope, answer, "blocked").is_some_and(|v| v.is_true());
    let allowed = crate::fetch_rules::service_worker_response_allowed(fields(r.plan).0, "follow", &kind, args.get(2).is_true());
    // (…its bytes — an opaque one's `render` — where it is a response the request takes)
    let body = if blocked || !allowed { None } else { view_bytes(scope, args.get(3)).filter(|b| !b.is_empty()).or_else(|| member(scope, answer, "bytes").and_then(|b| view_bytes(scope, b))) };
    let answer = if blocked || allowed {
        answer
    } else {
        let refused = v8::Object::new(scope);
        let (k, yes) = (text(scope, "blocked"), v8::Boolean::new(scope, true).into());
        refused.set(scope, k, yes);
        refused
    };
    let facts = crate::subresource_judge::facts_of(scope, Some(answer), r.kind & 0xff, crate::subresource_judge::SRC_SW_EVENT);
    let answer = v8::Global::new(scope, v8::Local::<v8::Value>::from(answer));
    if file(scope, host, &r, Answered::Worker(answer)).is_ok() {
        let _ = timed_obtained(scope, host, &r, body.as_deref(), &facts, None, 0.0);
    }
}

// The font file a face's `url()` source gives (font_files.rs `source_file`), referred by `referrer` — its rule's sheet's
// location, None its document's — the request of a font (cors, credentials same-origin): a preload of it taken first,
// else a controlling service worker's answer, else a `blob:` URL's bytes, else the network's; the answer's bytes the
// file where they are a font's (`judge`: a network error, an empty body none) — the host's decoding of them — and the
// entry of what answered filed, initiator `css`, as Chrome files a font a stylesheet pulled in (none for a preload's).
// Each lands as a task (CSS Font Loading "load()": "continue executing the rest of this algorithm asynchronously … when
// the load operation completes … queue a task", `font_fetch_land`): the network's a download begun in parallel — the
// host's slot (browser.rb `font_fetch_start`), its server's sleeps counted as it is made, landing that much later — a
// preload's as its response is in, a controlling service worker's answered now, landing at once. At once, as Chrome loads them: a `data:` or
// `blob:` URL's, and a file the host's font cache has; and the network's where the host makes no slot.
pub(crate) enum FontFetch {
    Done(Option<String>),
    Flight(FontFlight),
}
// …one under way: its number (the host's slot's, where it has one), how many ms after it began it comes in, what it is
// — a slot, a file already answered, one its document's abort cancelled — and its request, which a slot's entry is filed
// of as it lands.
pub(crate) struct FontFlight {
    pub(crate) id: u32,
    pub(crate) due: f64,
    leg: FontLeg,
    request: Request,
}
enum FontLeg {
    Slot,
    Answered(Option<String>),
    // (…whether its entry, a network error's, is still to file: a slot's)
    Cancelled(bool),
}
impl FontFlight {
    fn answered(file: Option<String>, request: Request, due: f64) -> FontFetch {
        FontFetch::Flight(FontFlight { id: next_slot(), due, leg: FontLeg::Answered(file), request })
    }
    // Whether its document's abort cancelled it: its face's load failed, none of its other sources tried.
    pub(crate) fn cancelled(&self) -> bool {
        matches!(self.leg, FontLeg::Cancelled(_))
    }
}
pub(crate) fn font_fetch_begin(scope: &mut v8::PinScope<'_, '_>, cid: i32, url: &str, referrer: Option<&str>, host: v8::Local<'_, v8::Function>) -> Result<FontFetch, Terminated> {
    use crate::subresource_judge::{facts_of, judge, Consumer, J_FONT, SRC_NETWORK, SRC_SW_SYNC, S_EMPTY, V_OK};
    let consumer = Consumer { kind: J_FONT, obtains: 0, module_destination: "", preload_destination: "", integrity: "", body: b"", mode: "cors", quirks: false };
    let empty = |bytes: &[u8]| if bytes.is_empty() { S_EMPTY } else { 0 };
    let started = now(scope, host)?;
    let plan = plan_in(realm(scope, cid), J_FONT, None, None, referrer);
    let doc = call(scope, host, H_DOCUMENT, &[])?.and_then(|d| v8::Local::new(scope, d).integer_value(scope)).and_then(NodeId::from_i64);
    let r = Request { cid, kind: J_FONT, url: url.to_owned(), el: None, doc, plan, client: None, referrer: referrer.map(str::to_owned), integrity: String::new(), preload: None, load: 0, asked: None, initiator: "css", started, leg: Cell::default() };
    if blocked(scope, host, &r)? {
        return Ok(FontFlight::answered(None, r, 0.0));
    }
    if let Some(Taken { response, wait }) = preloaded(scope, host, &r)? {
        let Some(response) = response else { return Ok(FontFlight::answered(None, r, wait)) };
        let facts = response.facts();
        let body = response.into_bytes(scope);
        if judge(&consumer, SRC_NETWORK | empty(&body), &facts) & V_OK == 0 {
            return Ok(FontFlight::answered(None, r, wait));
        }
        let file = file_of_bytes(scope, host, body)?;
        return Ok(FontFlight::answered(file, r, wait));
    }
    let args = request_args(scope, &r);
    if let Some(answer) = asked_worker(scope, host, &r, &args)? {
        let local = v8::Local::new(scope, &answer);
        let answer_obj = v8::Local::<v8::Object>::try_from(local).ok();
        let bytes = worker_body(scope, &answer);
        let facts = facts_of(scope, answer_obj, J_FONT, SRC_SW_SYNC);
        let ok = judge(&consumer, SRC_SW_SYNC | bytes.as_deref().map_or(S_EMPTY, empty), &facts) & V_OK != 0;
        file(scope, host, &r, Answered::Worker(answer))?;
        let file = match bytes.filter(|_| ok) {
            Some(bytes) => file_of_bytes(scope, host, bytes)?,
            None => None,
        };
        return Ok(FontFlight::answered(file, r, 0.0));
    }
    match crate::fetch_rules::fetch_route(url, 0, "") {
        crate::fetch_rules::ROUTE_BLOB => {
            return match scheme_response(scope, host, url)? {
                Some((bytes, _)) => file_of_bytes(scope, host, bytes).map(FontFetch::Done),
                None => Ok(FontFetch::Done(None)),
            };
        }
        // (…a `data:` URL's decoded where it is asked, as Chrome loads one: no network to wait for)
        crate::fetch_rules::ROUTE_NETWORK => {
            let slot = next_slot();
            let mut start = args.to_vec();
            start.push(v8::Integer::new_from_unsigned(scope, slot).into());
            match call(scope, host, H_FONT_START, &start)?.map(|g| v8::Local::new(scope, g)) {
                Some(slept) if slept.is_number() => {
                    let due = slept_ms(scope, slept);
                    return Ok(FontFetch::Flight(FontFlight { id: slot, due, leg: FontLeg::Slot, request: r }));
                }
                Some(answer) if answer.is_object() => return font_answered(scope, host, &r, answer).map(FontFetch::Done),
                _ => {}
            }
        }
        _ => {}
    }
    // (…the network's, where it is asked: the host decodes the file it fetched — `{path, meta}` — and gives its
    // response's facts for the entry)
    let got = call(scope, host, H_FONT_NETWORK, &args)?.map(|g| v8::Local::new(scope, g));
    match got {
        Some(got) => font_answered(scope, host, &r, got).map(FontFetch::Done),
        None => {
            file(scope, host, &r, Answered::Network(None))?;
            Ok(FontFetch::Done(None))
        }
    }
}
// The file a font's `url()` source has already where nothing need be fetched for it — the host's font cache's (another
// document of the process fetched it) — none where it would be fetched, or answered by a preload or a controlling service
// worker: a look that makes no request and files no entry (font_resolve.rs: a `unicode-range` face measured as a
// character first asks for it, its load then begun, which answers at once with this file).
pub(crate) fn font_known(scope: &mut v8::PinScope<'_, '_>, cid: i32, url: &str, referrer: Option<&str>, host: v8::Local<'_, v8::Function>) -> Result<Option<String>, Terminated> {
    if crate::fetch_rules::fetch_route(url, 0, "") != crate::fetch_rules::ROUTE_NETWORK {
        return Ok(None);
    }
    if call(scope, host, H_CONTROLLER, &[])?.is_some_and(|c| v8::Local::new(scope, c).uint32_value(scope).unwrap_or(0) != 0) {
        return Ok(None);
    }
    if crate::csp::request_may_be_blocked(realm(scope, cid), url, "font") {
        return Ok(None);
    }
    let plan = plan_in(realm(scope, cid), crate::subresource_judge::J_FONT, None, None, referrer);
    let r = Request { cid, kind: crate::subresource_judge::J_FONT, url: url.to_owned(), el: None, doc: None, plan, client: None, referrer: referrer.map(str::to_owned), integrity: String::new(), preload: None, load: 0, asked: None, initiator: "css", started: 0.0, leg: Cell::default() };
    if realm(scope, cid).preload_of(url) {
        return Ok(None);
    }
    let args = request_args(scope, &r);
    let known = call(scope, host, H_FONT_KNOWN, &args)?;
    Ok(text_of(scope, known))
}
// …its file as it lands, none where it gave none: a slot's response taken (its cookies stored) and its entry filed, timed
// from as it began to now — one cancelled filed as a network error.
pub(crate) fn font_fetch_land(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, flight: FontFlight) -> Result<Option<String>, Terminated> {
    match flight.leg {
        FontLeg::Answered(file) => Ok(file),
        FontLeg::Cancelled(false) => Ok(None),
        FontLeg::Cancelled(true) => file(scope, host, &flight.request, Answered::Network(None)).map(|()| None),
        FontLeg::Slot => {
            let slot = v8::Integer::new_from_unsigned(scope, flight.id).into();
            match call(scope, host, H_SCRIPT_TAKE, &[slot])?.map(|g| v8::Local::new(scope, g)) {
                Some(answer) => font_answered(scope, host, &flight.request, answer),
                None => file(scope, host, &flight.request, Answered::Network(None)).map(|()| None),
            }
        }
    }
}
// …or let go of, unanswered (`cancel`: its document's abort — HTML "abort a document": "cancel any instances of the fetch
// algorithm" — which lands it as a network error; else its document gone, nothing to land it).
pub(crate) fn font_fetch_drop(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, flight: &mut FontFlight, cancel: bool) -> Result<(), Terminated> {
    let slot = matches!(flight.leg, FontLeg::Slot);
    flight.leg = if cancel { FontLeg::Cancelled(slot) } else { FontLeg::Answered(None) };
    if !slot {
        return Ok(());
    }
    let slot = v8::Integer::new_from_unsigned(scope, flight.id).into();
    call(scope, host, H_SCRIPT_FORGET, &[slot]).map(drop)
}
// …the host's answer to a font's request, `{path, meta}`: the file it decoded, and its response's facts for the entry.
fn font_answered(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request, got: v8::Local<'_, v8::Value>) -> Result<Option<String>, Terminated> {
    let got = v8::Local::<v8::Object>::try_from(got).ok();
    let path = got.and_then(|g| member(scope, g, "path")).filter(|p| p.is_string()).map(|p| p.to_rust_string_lossy(scope));
    let meta = got.and_then(|g| member(scope, g, "meta")).filter(|m| !m.is_null()).map(|m| v8::Global::new(scope, m));
    file(scope, host, r, Answered::Network(meta))?;
    Ok(path)
}
// …the file a font's bytes are, as the host decodes them: none where they are no font.
fn file_of_bytes(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, bytes: Vec<u8>) -> Result<Option<String>, Terminated> {
    let bytes = crate::blob_data::byte_array(scope, bytes);
    let path = call(scope, host, H_FONT_BYTES, &[bytes])?;
    Ok(text_of(scope, path))
}
// The text a host step answered, none where it answered no string.
pub(crate) fn text_of(scope: &mut v8::PinScope<'_, '_>, answer: Option<v8::Global<v8::Value>>) -> Option<String> {
    answer.map(|a| v8::Local::new(scope, a)).filter(|a| a.is_string()).map(|a| a.to_rust_string_lossy(scope))
}

// What the `<link>` `el`'s fetch of `url` (of document `doc`) comes to — whether its resource loads, none where a
// controlling service worker is to answer it — `kind` its consumer's (J_LINK, what it obtains in the high bits), `plan`
// and `integrity` its request's as its fetch began (link_loads.rs `as_it_begins`; a modulepreload's of no `integrity`
// attribute its import map's), `module_destination` a modulepreload's `as` destination (empty for none):
//   - a style sheet: the one its owner obtains, which the cascade and `.sheet` read too (`link_sheet`, sheet_fetch.rs);
//   - a preload of no plan (its URL none the network answers): run as it is obtained, and committed (`run_preload`);
//   - a prefetch: a controlling service worker's `fetch` event's, whose answer the engine takes later and fires the
//     link's event for (none), else the network's;
// (a modulepreload comes nowhere here: its fetch is its module map's, module_map.rs `preload_begin`, even of a link
// that is a style sheet too, whose sheet's is this one's)
// a `data:` or `blob:` URL carries its own body, judged by its MIME type — a style sheet's `text/css` — one that does not
// parse, or names no blob, a network error (Fetch), the link's load an `error` whatever it obtains;
// its verdict the engine's (`judge`: what the link obtains, its integrity) and its entry filed. (`blob`: what its `blob:`
// URL named as its fetch was planned, where that was read then)
#[allow(clippy::too_many_arguments)]
pub(crate) fn link_obtain(
    scope: &mut v8::PinScope<'_, '_>,
    cid: i32,
    host: v8::Local<'_, v8::Function>,
    (el, doc): (NodeId, NodeId),
    url: String,
    kind: u32,
    (plan, integrity): (u32, String),
    module_destination: &str,
    blob: Option<&Option<SchemeBody>>,
) -> Result<Option<bool>, Terminated> {
    use crate::link_resource::{OBTAINS_PRELOAD, OBTAINS_STYLESHEET};
    let obtains = kind >> 8;
    // (…a style sheet's as its fetch began, when its link was connected)
    let took = if obtains & OBTAINS_STYLESHEET != 0 { crate::sheet_fetch::flight_took(realm(scope, cid), el) } else { 0.0 };
    let started = now(scope, host)? - took;
    let client = realm(scope, cid).get(el).map(|n| n.realm);
    let r = Request { cid, kind, url, el: Some(el), doc: Some(doc), plan, client, referrer: None, integrity, preload: None, load: 0, asked: None, initiator: "link", started, leg: Cell::default() };
    let route = crate::fetch_rules::fetch_route(&r.url, 0, "");
    let scheme = matches!(route, crate::fetch_rules::ROUTE_DATA | crate::fetch_rules::ROUTE_BLOB);
    // (…a style sheet's its owner's to check, once for every reader of it: sheet_fetch.rs `sheet_refused`; a preload's as
    // it is run: `run_preload`)
    if obtains & OBTAINS_STYLESHEET == 0 && (scheme || obtains & OBTAINS_PRELOAD == 0) && blocked(scope, host, &r)? {
        return Ok(Some(false));
    }
    if scheme {
        let preload_destination = if obtains & OBTAINS_PRELOAD != 0 { crate::script::preload_destination(&preload_as(scope, el, cid)).unwrap_or("") } else { "" };
        let integrity = if obtains & OBTAINS_STYLESHEET != 0 { crate::sheet_fetch::owner_integrity(realm(scope, cid), el) } else { r.integrity.clone() };
        let answer = match blob {
            Some(blob) => blob.clone(),
            None => scheme_response(scope, host, &r.url)?,
        };
        Ok(Some(answer.is_some_and(|answer| link_scheme(scope, &Request { integrity, ..r }, answer, (module_destination, preload_destination)))))
    } else if obtains & OBTAINS_STYLESHEET != 0 {
        let integrity = crate::sheet_fetch::owner_integrity(realm(scope, cid), el);
        link_sheet(scope, host, &Request { integrity, ..r }).map(Some)
    } else if obtains & OBTAINS_PRELOAD != 0 {
        // (…a preload of no plan — its URL none the network answers — run as it is obtained, and committed)
        let destination = crate::script::preload_destination(&preload_as(scope, el, cid)).unwrap_or("");
        let r = Request { preload: Some((destination, 0, realm(scope, cid).event_loop.now())), ..r };
        run_preload(scope, host, r)
    } else {
        match dispatch(scope, host, r)? {
            None => Ok(None),
            Some(r) => prefetch_verdict(scope, host, &r, None, false),
        }
    }
}

// The verdict on what answered a link's request (`judge`), from `source` — `bytes` its body's (none asked for where the
// request has no integrity), `destinations` a modulepreload's and a preload's.
fn link_verdict(scope: &mut v8::PinScope<'_, '_>, r: &Request, facts: &crate::subresource_judge::Facts, source: u32, bytes: Option<v8::Local<'_, v8::Value>>, mode: &str, destinations: (&str, &str)) -> bool {
    let body = match bytes.filter(|_| !r.integrity.is_empty()) {
        Some(b) if b.is_string() => b.to_rust_string_lossy(scope).into_bytes(),
        Some(b) => view_bytes(scope, b).unwrap_or_default(),
        None => Vec::new(),
    };
    link_verdict_of(scope, r, facts, source, &body, mode, destinations)
}
// …its body's bytes `body` (none asked for where the request has no integrity).
fn link_verdict_of(scope: &mut v8::PinScope<'_, '_>, r: &Request, facts: &crate::subresource_judge::Facts, source: u32, body: &[u8], mode: &str, (module_destination, preload_destination): (&str, &str)) -> bool {
    use crate::subresource_judge::{judge, Consumer, V_OK};
    let quirks = realm(scope, r.cid).document_mode(r.doc).0;
    let consumer = Consumer { kind: r.kind & 0xff, obtains: r.kind >> 8, module_destination, preload_destination, integrity: &r.integrity, body, mode, quirks };
    judge(&consumer, source, facts) & V_OK != 0
}

// The network's answer to a prefetch, its server's time counted: whether it loads, its entry filed — none of one whose server took
// its time, which is to land that much later (`land_link`).
fn link_from_network(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request) -> Result<Option<bool>, Terminated> {
    use crate::subresource_judge::{facts_of, SRC_NETWORK};
    let mut args = request_args(scope, r).to_vec();
    args.push(v8::Boolean::new(scope, true).into());
    let resp = call(scope, host, H_FETCH, &args)?.map(|resp| v8::Local::new(scope, resp));
    let resp = resp.and_then(|resp| v8::Local::<v8::Object>::try_from(resp).ok());
    let took = slept_of(scope, resp);
    let facts = facts_of(scope, resp, r.kind & 0xff, SRC_NETWORK);
    let bytes = resp.and_then(|resp| member(scope, resp, "body_bytes"));
    let ok = link_verdict(scope, r, &facts, SRC_NETWORK, bytes, "no-cors", ("", ""));
    let answered = Answered::Network(resp.map(|resp| v8::Global::new(scope, v8::Local::<v8::Value>::from(resp))));
    if took <= 0.0 {
        file(scope, host, r, answered)?;
        return Ok(Some(ok));
    }
    let entries = [entry_desc(scope, r, answered), entry_desc(scope, r, Answered::Network(None))];
    if let Some(el) = r.el {
        land_apart(scope, host, r.cid, Lands::Link { el, ok }, Some(entries), took);
    }
    Ok(None)
}

// A controlled prefetch's answer (`obtainResume`): its verdict and entry (`prefetch_verdict`), and its element's `load`
// or `error` fired.
fn prefetch_answered(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request, answer: Option<v8::Local<'_, v8::Object>>, redirected: bool) -> Result<(), Terminated> {
    let ok = prefetch_verdict(scope, host, r, answer, redirected)?;
    match (r.el, ok) {
        (Some(el), Some(ok)) => prefetch_events(scope, r.cid, host, el, ok),
        _ => Ok(()),
    }
}
// …whether a prefetch loads: its answer — the worker's, as an entry reads it (`redirected` whether the response it
// answered with says it was), or none where it let the request through, which the network answers then, the request as
// it was made — a response Fetch lets answer it, whatever its status (HTML's prefetch "process the linked resource"),
// whose bytes match its integrity; its entry what answered, a refused answer's a network error. None of one the network's
// server took its time over, which is to land (`link_from_network`).
fn prefetch_verdict(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request, answer: Option<v8::Local<'_, v8::Object>>, redirected: bool) -> Result<Option<bool>, Terminated> {
    use crate::subresource_judge::{facts_of, SRC_SW_EVENT};
    let Some(answer) = answer else { return link_from_network(scope, host, r) };
    let mut facts = facts_of(scope, Some(answer), r.kind & 0xff, SRC_SW_EVENT);
    facts.redirected = redirected;
    let bytes = member(scope, answer, "bytes");
    let ok = link_verdict(scope, r, &facts, SRC_SW_EVENT, bytes, fields(r.plan).0, ("", ""));
    let answered = if ok {
        answer
    } else {
        let refused = v8::Object::new(scope);
        let (k, yes) = (text(scope, "blocked"), v8::Boolean::new(scope, true).into());
        refused.set(scope, k, yes);
        refused
    };
    file(scope, host, r, Answered::Worker(v8::Global::new(scope, v8::Local::<v8::Value>::from(answered))))?;
    Ok(Some(ok))
}

// A `<link rel=preload>`'s plan of its fetch (HTML `preload`): its preload key — its document, URL, destination and
// request — the request it made, that fetch's number, which links of one request share, how far its fetch is (`Ran`), whether its load task
// ran, and whether the parser planned it as it inserted the link (`early`). Kept by the link (`RealmArena::link_preloads`)
// until it plans another, its document loads anew (preload_map.rs `forget_preloads`) or it goes.
pub(crate) struct LinkPreload {
    key: crate::preload_map::Key,
    request: Request,
    id: u32,
    // (…in whose order the links of one fetch have their events)
    made: u32,
    ran: Ran,
    loaded: bool,
    early: bool,
}
// …its fetch yet to run; run, its response still to come in; or in, and whether it loads.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Ran {
    Not,
    Landing,
    Done(bool),
}
impl LinkPreload {
    pub(crate) fn doc(&self) -> NodeId {
        self.key.doc()
    }
}

// The `as` of a link, for the destination of a preload of it.
fn preload_as(scope: &mut v8::PinScope<'_, '_>, el: NodeId, cid: i32) -> String {
    realm(scope, cid).get(el).and_then(|n| n.plain_attr("as")).unwrap_or("").to_owned()
}

// The `<link rel=preload>` `el`'s (of document `doc`) plan of its fetch of `url` — its request's `plan` and `integrity`
// as its fetch begins, its destination its `as`'s — made now where it has none of this key, or its load task ran and its
// response is neither still to come nor kept in the map: a link inserted again, or another of the same request, has its
// event of the fetch there is (Chrome 159 and Firefox 162: one request, whatever its caching, where HTML's `preload` makes
// one for each) — the entry put in its document's map, pending (preload_map.rs), which a consumer that comes first runs. A
// later plan of another key withdraws the one before it, which no consumer took — but the parser's (`early`) had begun,
// and runs (Chrome: its first `href`'s fetched too). A URL the network does not answer (`data:`, `blob:`) is planned none
// — its task obtains it as any link's — and lets the plan before it go.
#[allow(clippy::too_many_arguments)]
pub(crate) fn link_preload_plan(
    scope: &mut v8::PinScope<'_, '_>,
    cid: i32,
    host: v8::Local<'_, v8::Function>,
    (el, doc): (NodeId, NodeId),
    url: String,
    kind: u32,
    (plan, integrity): (u32, String),
    early: bool,
) -> Result<(), Terminated> {
    let Some(destination) = crate::script::preload_destination(&preload_as(scope, el, cid)) else { return Ok(()) };
    let key = crate::preload_map::Key::new(doc, &url, destination, plan);
    let network = crate::fetch_rules::fetch_route(&url, 0, "") == crate::fetch_rules::ROUTE_NETWORK;
    let arena = realm(scope, cid);
    if network && arena.link_preloads.get(&el).is_some_and(|p| p.key == key && !p.loaded) {
        return Ok(());
    }
    let kept = network && arena.preload_kept(&key);
    let there = arena.link_preloads.values().find(|p| p.key == key && p.request.integrity == integrity && (p.ran != Ran::Done(true) || kept) && p.ran != Ran::Done(false));
    let there = there.map(|p| (p.request.clone(), p.id, p.ran));
    if let Some(before) = arena.link_preloads.remove(&el).filter(|p| !network || p.key != key && p.ran == Ran::Not) {
        // (…another link's too left to it)
        let shared = arena.link_preloads.values().any(|p| p.id == before.id);
        let pending = if shared { None } else { arena.preload_take_pending(&before.key, |r| r.preload.is_some_and(|(_, id, _)| id == before.id)) };
        if let Some(request) = pending.filter(|_| network && before.early) {
            run_preload(scope, host, request)?;
        }
    }
    if !network {
        return Ok(());
    }
    let started = now(scope, host)?;
    let arena = realm(scope, cid);
    arena.obtain_tokens += 1;
    let made = arena.obtain_tokens;
    if let Some((request, id, ran)) = there {
        arena.link_preloads.insert(el, LinkPreload { key, request, id, made, ran, loaded: false, early });
        return Ok(());
    }
    let client = arena.get(el).map(|n| n.realm);
    let request = Request { cid, kind, url, el: Some(el), doc: Some(doc), plan, client, referrer: None, integrity: integrity.clone(), preload: Some((destination, made, arena.event_loop.now())), load: 0, asked: None, initiator: "link", started, leg: Cell::default() };
    arena.preload_begin(key.clone(), integrity, request.clone());
    arena.link_preloads.insert(el, LinkPreload { key, request, id: made, made, ran: Ran::Not, loaded: false, early });
    Ok(())
}

// The number of the link `el`'s latest plan of a preload, none for none: a load task of an earlier one fires nothing.
pub(crate) fn link_preload_id(arena: &crate::dom::RealmArena, el: NodeId) -> Option<u32> {
    arena.link_preloads.get(&el).map(|p| p.id)
}

// What the link's planned preload came to — whether it loads — as its load task runs: its fetch run now where no consumer
// ran it first — once, the plan's — or none where its response is still to come in, its event its landing's
// (`preload_landed`), or has been told already.
pub(crate) fn link_preload_run(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, el: NodeId) -> Result<Option<bool>, Terminated> {
    let Some(p) = realm(scope, cid).link_preloads.get_mut(&el).filter(|p| !p.loaded) else { return Ok(None) };
    p.loaded = true;
    let (ran, id, key) = (p.ran, p.id, p.key.clone());
    match ran {
        Ran::Done(ok) => return Ok(Some(ok)),
        Ran::Landing => return Ok(None),
        Ran::Not => {}
    }
    let pending = realm(scope, cid).preload_take_pending(&key, |r| r.preload.is_some_and(|(_, i, _)| i == id));
    let request = match pending {
        Some(r) => r,
        None => realm(scope, cid).link_preloads[&el].request.clone(),
    };
    run_preload(scope, host, request)
}

// A preload's fetch run (`link_preload_run`, or a consumer that came first: preload_map.rs `consume`): a controlling
// service worker's answer (any destination's: Handle Fetch), else — a style sheet's or a classic script's, which their
// consumers fetch through the asset cache — the asset cache's, else the network's; its verdict for the link
// (`link_verdict`: its `nosniff`, its integrity), its entry filed, and the response committed to its document's map —
// a network error's included, as one that fails its integrity is (Fetch "main fetch") — for the first fetch that
// matches it. Whether it loads — none of one whose server takes its time: its request made now, in parallel, the host's
// slot (browser.rb `script_fetch_start`) read ahead for the consumers, which wait until it is in (`Taken::wait`), its entry and
// its link's event as it lands (`preload_landed`).
pub(crate) fn run_preload(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: Request) -> Result<Option<bool>, Terminated> {
    use crate::subresource_judge::{facts_of, SRC_ASSET, SRC_NETWORK, SRC_SW_SYNC, S_NO_BODY};
    let (destination, id, began) = r.preload.unwrap_or(("", 0, realm(scope, r.cid).event_loop.now()));
    // (…one its document's CSP blocks no entry of the map's, so its consumer makes a request of its own — one a nonce lets
    // through, where the preload had none: a script of a page whose preloads its server writes no nonce on. HTML's
    // `preload` has the entry answer a network error; Chrome and Firefox both run the script, measured 2026-12-22)
    if blocked(scope, host, &r)? {
        preload_ran(realm(scope, r.cid), id, Ran::Done(false));
        return Ok(Some(false));
    }
    let kind = r.kind & 0xff;
    let mut args = request_args(scope, &r).to_vec();
    let (binary, integrity) = (v8::Boolean::new(scope, true).into(), text(scope, &r.integrity));
    args.extend([binary, integrity]);
    // (…the network's: its slot's answer, and how many ms after now it is in)
    let (slot, mut wait) = (next_slot(), 0.0);
    let (ok, facts, answered, response) = if let Some(answer) = asked_worker(scope, host, &r, &args)? {
        let local = v8::Local::new(scope, &answer);
        let obj = v8::Local::<v8::Object>::try_from(local).ok();
        let bytes = obj.and_then(|a| member(scope, a, "bytes"));
        let no_body = if bytes.is_none() { S_NO_BODY } else { 0 };
        let facts = facts_of(scope, obj, kind, SRC_SW_SYNC);
        let ok = link_verdict(scope, &r, &facts, SRC_SW_SYNC | no_body, bytes, "no-cors", ("", destination));
        let response = crate::preload_map::response_of(scope, obj);
        (ok, facts, Answered::Worker(answer), response)
    } else if matches!(destination, "style" | "script") && crate::fetch_rules::fetch_route(&r.url, 0, "") == crate::fetch_rules::ROUTE_NETWORK {
        let got;
        (got, wait) = preload_from_network(scope, host, &r, began, slot, true)?;
        let got = got.map(|g| v8::Local::new(scope, g)).and_then(|g| v8::Local::<v8::Array>::try_from(g).ok());
        let mut at = [None; 3];
        if let Some(g) = got {
            for (k, slot) in at.iter_mut().enumerate() {
                *slot = g.get_index(scope, k as u32).filter(|v| !v.is_null_or_undefined());
            }
        }
        let [body, meta, bytes] = at;
        let meta = meta.and_then(|m| v8::Local::<v8::Object>::try_from(m).ok());
        let facts = facts_of(scope, meta, kind, SRC_ASSET);
        let no_body = if body.is_none() { S_NO_BODY } else { 0 };
        let ok = link_verdict(scope, &r, &facts, SRC_ASSET | no_body, bytes.or(body), "no-cors", ("", destination));
        // (…the body the cache holds: its bytes, where they are not its text's UTF-8)
        let held = match (bytes, body) {
            (Some(b), _) => view_bytes(scope, b).map(Body::Bytes),
            (None, Some(t)) => Some(Body::Text(v8::Global::new(scope, t))),
            (None, None) => None,
        };
        let response = match (crate::preload_map::response_of(scope, meta), held) {
            (Some(resp), Some(held)) => Some(resp.with_body(held)),
            (None, Some(held)) => Some(crate::preload_map::Response::of_body(held)),
            (resp, None) => resp,
        };
        (ok, facts, Answered::Network(meta.map(|m| v8::Global::new(scope, v8::Local::<v8::Value>::from(m)))), response)
    } else {
        let resp;
        (resp, wait) = preload_from_network(scope, host, &r, began, slot, false)?;
        let resp = resp.map(|resp| v8::Local::new(scope, resp)).and_then(|resp| v8::Local::<v8::Object>::try_from(resp).ok());
        let facts = facts_of(scope, resp, kind, SRC_NETWORK);
        let bytes = resp.and_then(|resp| member(scope, resp, "body_bytes"));
        let ok = link_verdict(scope, &r, &facts, SRC_NETWORK, bytes, "no-cors", ("", destination));
        let response = crate::preload_map::response_of(scope, resp);
        (ok, facts, Answered::Network(resp.map(|resp| v8::Global::new(scope, v8::Local::<v8::Value>::from(resp)))), response)
    };
    let entries = if wait > 0.0 {
        Some([entry_desc(scope, &r, answered), entry_desc(scope, &r, Answered::Network(None))])
    } else {
        file(scope, host, &r, answered)?;
        None
    };
    if let Some(resp) = response.as_ref().filter(|_| destination == "script" && reports_hash(scope, &r)) {
        let body = resp.body(scope);
        report_hash(scope, &r, &facts, 0, &body);
    }
    let response = response.filter(|resp| r.integrity.is_empty() || !crate::integrity::integrity_refuses(&resp.body(scope), &r.integrity, resp.opaque()));
    let arena = realm(scope, r.cid);
    let due_at = arena.event_loop.now() + wait;
    let key = r.doc.map(|doc| crate::preload_map::Key::new(doc, &r.url, destination, r.plan));
    if let Some(key) = &key {
        arena.preload_commit(key.clone(), r.integrity.clone(), response, due_at);
    }
    let (Some(entries), Some(key)) = (entries, key) else {
        preload_ran(arena, id, Ran::Done(ok));
        return Ok(Some(ok));
    };
    preload_ran(arena, id, Ran::Landing);
    land_apart(scope, host, r.cid, Lands::Preload { id, key, slot, due_at, ok }, Some(entries), wait);
    Ok(None)
}
// The network's answer to the preload `r`, its request made now as the host's slot `slot`, dated as it was planned, at
// `began` — the asset cache's (`asset`: `[text, facts, bytes]`), else the network's response — and how many ms after now it is
// in, whole ones: one that is taken, one still to come read where it is.
fn preload_from_network(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request, began: f64, slot: u32, asset: bool) -> Result<(Option<v8::Global<v8::Value>>, f64), Terminated> {
    let clock = realm(scope, r.cid).event_loop.now();
    let mut args = request_args(scope, r).to_vec();
    let slot = v8::Integer::new_from_unsigned(scope, slot).into();
    args.extend([v8::Boolean::new(scope, asset).into(), v8::Number::new(scope, began).into(), slot]);
    let started = call(scope, host, H_SCRIPT_START, &args)?;
    let slept = started.as_ref().map(|s| v8::Local::new(scope, s)).filter(|s| s.is_number()).map(|s| slept_ms(scope, s));
    let wait = slept.map_or(0.0, |slept| crate::timers::whole_ms_until(clock, began + slept));
    let answer = match slept {
        None => started,
        Some(_) if wait > 0.0 => return Ok((call(scope, host, H_SCRIPT_PEEK, &[slot])?, wait)),
        Some(_) => call(scope, host, H_SCRIPT_TAKE, &[slot])?,
    };
    if asset {
        held_text_in(scope, host, answer.as_ref())?;
    }
    Ok((answer, 0.0))
}
// How far the fetch of number `id` is, told to the links whose plan it is: those whose load tasks have run, in order, their
// event due where it is done.
fn preload_ran(arena: &mut crate::dom::RealmArena, id: u32, ran: Ran) -> Vec<NodeId> {
    let mut loaded = Vec::new();
    for (&el, plan) in arena.link_preloads.iter_mut().filter(|(_, p)| p.id == id) {
        plan.ran = ran;
        if plan.loaded {
            loaded.push((plan.made, el));
        }
    }
    loaded.sort_unstable_by_key(|&(made, _)| made);
    loaded.into_iter().map(|(_, el)| el).collect()
}

// …a style sheet's (`link_obtain`): the one its owner obtains — the preload its request takes, the controlling service
// worker's answer, the asset cache's (sheet_fetch.rs, the cascade's and `.sheet`'s readers sharing each), else the
// network's — judged as the link's (`link_verdict`: a style sheet's type), its entry filed but a preload's (the
// preload's alone).
fn link_sheet(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request) -> Result<bool, Terminated> {
    use crate::subresource_judge::{facts_of, SRC_ASSET, SRC_NETWORK, SRC_SW_SYNC, S_NO_BODY};
    let (Some(el), cid) = (r.el, r.cid) else { return Ok(false) };
    let owner = crate::sheet_fetch::Owner { id: el, doc: r.doc };
    if let Some(preloaded) = crate::sheet_fetch::owner_preload(scope, cid, host, owner, &r.url, r.plan)? {
        let Some(resp) = preloaded else { return Ok(false) };
        let body = if r.integrity.is_empty() { Vec::new() } else { resp.body(scope).into_owned() };
        return Ok(link_verdict_of(scope, r, &resp.facts(), SRC_NETWORK, &body, "no-cors", ("", "")));
    }
    let (answer, leg) = crate::sheet_fetch::worker_answer(scope, cid, host, &r.url, r.plan, &r.integrity, None, Some(owner), false)?;
    r.leg.set(leg);
    if let Some(answer) = answer {
        let local = v8::Local::new(scope, &answer);
        let obj = v8::Local::<v8::Object>::try_from(local).ok();
        let no_body = if obj.and_then(|a| member(scope, a, "body")).is_none() { S_NO_BODY } else { 0 };
        let bytes = obj.and_then(|a| member(scope, a, "body_bytes").or_else(|| member(scope, a, "body")));
        let facts = facts_of(scope, obj, r.kind & 0xff, SRC_SW_SYNC);
        let ok = link_verdict(scope, r, &facts, SRC_SW_SYNC | no_body, bytes, "no-cors", ("", ""));
        file(scope, host, r, Answered::Worker(answer))?;
        return Ok(ok);
    }
    if crate::fetch_rules::fetch_route(&r.url, 0, "") != crate::fetch_rules::ROUTE_NETWORK {
        return link_from_network(scope, host, r).map(|ok| ok == Some(true));
    }
    let Some(response) = crate::sheet_fetch::asset(scope, cid, host, &r.url, r.plan, Some(owner), None)? else {
        file(scope, host, r, Answered::Network(None))?;
        return Ok(false);
    };
    let local = v8::Local::new(scope, &response);
    let array = v8::Local::<v8::Array>::try_from(local).ok();
    let mut at = [None; 3];
    if let Some(g) = array {
        for (k, slot) in at.iter_mut().enumerate() {
            *slot = g.get_index(scope, k as u32).filter(|v| !v.is_null_or_undefined());
        }
    }
    let [body, meta, bytes] = at;
    let meta = meta.and_then(|m| v8::Local::<v8::Object>::try_from(m).ok());
    let facts = facts_of(scope, meta, r.kind & 0xff, SRC_ASSET);
    let no_body = if body.is_none() { S_NO_BODY } else { 0 };
    let ok = link_verdict(scope, r, &facts, SRC_ASSET | no_body, bytes.or(body), "no-cors", ("", ""));
    file(scope, host, r, Answered::Network(meta.map(|m| v8::Global::new(scope, v8::Local::<v8::Value>::from(m)))))?;
    Ok(ok)
}

// …a `data:` or a `blob:` URL's: its body, as its MIME type makes it what the link obtains (`link_verdict`) — no entry,
// as no network scheme files one.
fn link_scheme(scope: &mut v8::PinScope<'_, '_>, r: &Request, (body, content_type): SchemeBody, destinations: (&str, &str)) -> bool {
    let stylesheet = (r.kind >> 8) & crate::link_resource::OBTAINS_STYLESHEET != 0;
    if stylesheet && crate::fetch_rules::fetch_route(&r.url, 0, "") == crate::fetch_rules::ROUTE_DATA && crate::mime::parse(&content_type).is_none_or(|m| m.essence != "text/css") {
        return false;
    }
    let body = if r.integrity.is_empty() { Vec::new() } else { body };
    link_verdict_of(scope, r, &scheme_facts(content_type), crate::subresource_judge::SRC_SCHEME, &body, "no-cors", destinations)
}

// A classic script's source text: the host's own (its response read as UTF-8, which it is), or decoded.
pub(crate) enum ScriptText {
    Host(v8::Global<v8::Value>),
    Decoded(String),
}
// What a classic script's fetch landed as: whether its response is one to run (`judge`: none for a network error, a status
// not ok, a refused response, a body its `integrity` does not match), its source text — decoded as its Content-Type's
// charset or else the document's says (script.rs `classic_script_encoding`), the host's own text where that is its UTF-8 —
// and the description of its Resource Timing entry for the bindings to file once the load completes, null where it files
// none (a scheme URL's, an element's second).
pub(crate) type Landed = (bool, ScriptText, Option<v8::Global<v8::Value>>);

// A classic script's request as "prepare the script element" makes it: its element, its preparation-time document, its
// `src` (resolved; none where it does not resolve, the raw attribute its URL then), whether the parser prepares it, its
// plan and its integrity metadata.
pub(crate) struct ClassicRequest {
    pub(crate) el: NodeId,
    pub(crate) doc: NodeId,
    src: Option<String>,
    parser: bool,
    plan: u32,
    integrity: String,
    // (…when on the event loop's clock it began, where that is not now: script_fetch.rs `began_at`)
    pub(crate) began: Option<f64>,
    // (…a parser-blocking one's, which the parser waits on: the work of its request the page's time, as a fetch a script
    // waits inside is — its Resource Timing entry of a duration, WPT resource-timing/status-codes-create-entry —
    // where another's is the network's alone, `H_SCRIPT_START`)
    pub(crate) blocking: bool,
}
impl ClassicRequest {
    // …as the element `el` is now: its plan (its CORS setting, its referrer policy, its client) and its integrity metadata.
    pub(crate) fn of_element(arena: &crate::dom::RealmArena, el: NodeId, doc: NodeId, src: Option<String>, parser: bool) -> ClassicRequest {
        let integrity = arena.get(el).and_then(|n| n.plain_attr("integrity")).unwrap_or("").to_owned();
        let plan = plan_in(arena, crate::subresource_judge::J_CLASSIC_SCRIPT, Some(el), Some(doc), None);
        ClassicRequest { el, doc, src, parser, plan, integrity, began: None, blocking: false }
    }
}
// …its fetch begun (`classic_script_begin`): the request the engine made of it, and the leg that answers it.
pub(crate) struct ClassicFetch {
    request: Request,
    parser: bool,
    pub(crate) leg: Leg,
}
// The leg that answers it: one that has — a `data:` or `blob:` URL's scheme fetch, a preload its request took — a
// controlling service worker's, which is asked as it lands, the network's the host's slot's (its number, and the virtual
// time its server took, which `H_SCRIPT_START` answers), or the host's answer from memory as it began (the asset cache's, `[text, facts, bytes]`; none for a URL that
// resolves to none).
pub(crate) enum Leg {
    // (…a preload's once its response is in, so many ms after it began)
    Answered(Landed, f64),
    // (…a parser-blocking one's dated: the clock it is dated to have begun at, which a request the worker lets through to
    // the network is dated by, as the network's slot is — `since`)
    Worker(Option<f64>),
    Slot(u32, f64),
    Host(Option<v8::Global<v8::Value>>),
}

// What a `data:` or a `blob:` URL's scheme fetch makes (Fetch "scheme fetch"): its body and its Content-Type — a data:
// URL's MIME type, a blob's type as it was given — None for a network error (no comma, a body that is no base64, a
// blob: URL that names none).
pub(crate) type SchemeBody = (Vec<u8>, String);
pub(crate) fn scheme_response(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, url: &str) -> Result<Option<SchemeBody>, Terminated> {
    if crate::fetch_rules::fetch_route(url, 0, "") == crate::fetch_rules::ROUTE_DATA {
        return Ok(crate::data_url::process(url).map(|(mime, body)| (body, mime)));
    }
    let u = text(scope, url);
    let blob = call(scope, host, H_BLOB, &[u])?.map(|b| v8::Local::new(scope, b));
    let blob = blob.and_then(|b| v8::Local::<v8::Object>::try_from(b).ok());
    let Some(bytes) = blob.and_then(|b| member(scope, b, "bytes")).and_then(|b| view_bytes(scope, b)) else { return Ok(None) };
    let content_type = blob.and_then(|b| member(scope, b, "type")).map_or_else(String::new, |t| t.to_rust_string_lossy(scope));
    Ok(Some((bytes, content_type)))
}
// …and the facts its verdict is made of: a basic 200 response of that Content-Type.
pub(crate) fn scheme_facts(content_type: String) -> crate::subresource_judge::Facts {
    crate::subresource_judge::Facts { response_type: "basic".to_owned(), status: Some(200), content_type, ..Default::default() }
}

// HTML "fetch a classic script" begun — in parallel, its network leg the host's slot's, landing later (script_fetch.rs) — from a `data:`
// or a `blob:` URL its scheme's, read now, as no network delays it; else the preload its request takes (no entry of its
// own); else, a service worker controlling the document, its answer asked as it lands; else — the parser's — the
// cross-visit asset cache's, or the network's. Its errors are muted where its response is of another origin (the report of
// an exception thrown in it reads its URL's).
pub(crate) fn classic_script_begin(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, request: ClassicRequest) -> Result<ClassicFetch, Terminated> {
    use crate::fetch_rules::{fetch_route, ROUTE_BLOB, ROUTE_DATA};
    use crate::subresource_judge::{J_CLASSIC_SCRIPT, SRC_NETWORK, SRC_SCHEME};
    let ClassicRequest { el, doc, src, parser, plan, integrity, began, blocking } = request;
    let url = match &src {
        Some(u) => u.clone(),
        None => realm(scope, cid).get(el).and_then(crate::script::script_source).unwrap_or("").to_owned(),
    };
    let client = realm(scope, cid).get(el).map(|n| n.realm);
    let mut r = Request { cid, kind: J_CLASSIC_SCRIPT, url, el: Some(el), doc: Some(doc), plan, client, referrer: None, integrity, preload: None, load: 0, asked: None, initiator: "script", started: 0.0, leg: Cell::default() };
    // (…one its document's Content Security Policy blocks a network error, before anything answers it: Fetch "main fetch"
    // step 7)
    if crate::csp::script_element_request_blocked(scope, el, &r.url, |_| r.integrity.clone(), parser) {
        return Ok(ClassicFetch { request: r, parser, leg: Leg::Answered((false, ScriptText::Decoded(String::new()), None), 0.0) });
    }
    // (…a scheme URL's: its response scheme fetch makes, none where that is a network error, or refused)
    if src.as_deref().is_some_and(|u| matches!(fetch_route(u, 0, ""), ROUTE_DATA | ROUTE_BLOB)) {
        let none = (false, ScriptText::Decoded(String::new()), None);
        let Some((bytes, content_type)) = scheme_response(scope, host, &r.url)? else { return Ok(ClassicFetch { request: r, parser, leg: Leg::Answered(none, 0.0) }) };
        let facts = scheme_facts(content_type.clone());
        let v = classic_verdict(scope, cid, &r, &facts, SRC_SCHEME, &bytes);
        let leg = if v & crate::subresource_judge::V_OK == 0 {
            Leg::Answered(none, 0.0)
        } else {
            let charset = document_charset(scope, r.doc);
            Leg::Answered((true, ScriptText::Decoded(decode_classic(&bytes, &content_type, &charset)), None), 0.0)
        };
        return Ok(ClassicFetch { request: r, parser, leg });
    }
    // (…its Resource Timing entry begun as it began — a scanned one's as its parse did — on the page's clock)
    let clock = realm(scope, cid).event_loop.now();
    let since = began.map(|began| (clock - began).max(0.0));
    r.started = now(scope, host)? - since.unwrap_or(0.0);
    if let Some(Taken { response, wait }) = crate::preload_map::consume(scope, cid, (doc, &r.url, "script", plan), &r.integrity, host)? {
        let landed = match response {
            Some(resp) => {
                let judged_by_bytes = !r.integrity.is_empty() || reports_hash(scope, &r);
                let bytes = if judged_by_bytes { resp.body(scope).into_owned() } else { Vec::new() };
                let v = classic_verdict(scope, cid, &r, &resp.facts(), SRC_NETWORK, &bytes);
                let content_type = resp.header("content-type").unwrap_or("").to_owned();
                let from = resp.url().to_owned();
                let body = match resp.into_body() {
                    Body::Bytes(bytes) => (true, Some(bytes), None),
                    Body::Text(text) => (false, None, Some(text)),
                };
                classic_answer(scope, cid, &r, (v, content_type, None, from), body)
            }
            None => classic_answer(scope, cid, &r, (0, String::new(), None, String::new()), (false, None, None)),
        };
        return Ok(ClassicFetch { request: r, parser, leg: Leg::Answered(landed, wait) });
    }
    if controlled(scope, host)? {
        return Ok(ClassicFetch { request: r, parser, leg: Leg::Worker(blocking.then_some(clock - since.unwrap_or(0.0))) });
    }
    // (…the parser's from the cross-visit asset cache, an inserted one's from the network: the host's slot's, or its
    // memory's answer at once)
    let mut args = request_args(scope, &r).to_vec();
    let id = next_slot();
    let (parser_arg, began_arg, id_arg): (v8::Local<v8::Value>, v8::Local<v8::Value>, v8::Local<v8::Value>) =
        (script_kind(scope, parser, blocking), v8::Number::new(scope, clock - since.unwrap_or(0.0)).into(), v8::Integer::new_from_unsigned(scope, id).into());
    args.extend([parser_arg, began_arg, id_arg]);
    let leg = match call(scope, host, H_SCRIPT_START, &args)? {
        Some(slept) if v8::Local::new(scope, &slept).is_number() => Leg::Slot(id, slept_ms(scope, v8::Local::new(scope, &slept))),
        answer => {
            if parser {
                held_text_in(scope, host, answer.as_ref())?;
            }
            Leg::Host(answer)
        }
    };
    Ok(ClassicFetch { request: r, parser, leg })
}
// What a script's request `H_SCRIPT_START` makes is of: an inserted one's (false), the parser's (true) — a parser-blocking
// one's `H_SCRIPT_BLOCKING`, the parser waiting inside it.
const H_SCRIPT_BLOCKING: u32 = 3;
fn script_kind<'s>(scope: &mut v8::PinScope<'s, '_>, parser: bool, blocking: bool) -> v8::Local<'s, v8::Value> {
    if blocking { v8::Integer::new_from_unsigned(scope, H_SCRIPT_BLOCKING).into() } else { v8::Boolean::new(scope, parser).into() }
}
// Whether a service worker controls the calling realm's document.
pub(crate) fn controlled(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>) -> Result<bool, Terminated> {
    let handle = call(scope, host, H_CONTROLLER, &[])?;
    Ok(handle.is_some_and(|h| v8::Local::new(scope, h).int32_value(scope).unwrap_or(0) != 0))
}
// A host slot's number, the engine's for every realm of the process: the host files the fetch under it
// (browser.rb `script_fetch_start`), which answers the time its server took at once — one call per fetch begun.
pub(crate) fn next_slot() -> u32 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed).wrapping_add(1).max(1)
}
// …that time, the virtual milliseconds its server's sleeps came to (none for one not a finite positive number).
pub(crate) fn slept_ms(scope: &mut v8::PinScope<'_, '_>, slept: v8::Local<'_, v8::Value>) -> f64 {
    slept.number_value(scope).filter(|ms| ms.is_finite() && *ms > 0.0).unwrap_or(0.0)
}
// The virtual time its network leg took — its server's sleeps — or what is left of its preload's, 0 for any other leg.
pub(crate) fn classic_script_delay(fetch: &ClassicFetch) -> f64 {
    if let Leg::Slot(_, wait) | Leg::Answered(_, wait) = fetch.leg { wait } else { 0.0 }
}
// …and its answer let go of, its fetch cancelled — by its document's abort (`aborted`) its entry a network error's (Chrome
// 159 and Firefox 162).
pub(crate) fn classic_script_drop(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, fetch: ClassicFetch, aborted: bool) -> Result<(), Terminated> {
    if let Leg::Slot(id, _) = fetch.leg {
        if aborted {
            file(scope, host, &fetch.request, Answered::Network(None))?;
        }
        let id = v8::Integer::new_from_unsigned(scope, id).into();
        call(scope, host, H_SCRIPT_FORGET, &[id])?;
    }
    Ok(())
}
// The entry of a style sheet's fetch its document's abort cancelled, a network error's: of the `<link>` `el` — of an `@import`,
// none — to `url`, its request `plan`, `took` ms after it began.
pub(crate) fn sheet_cancelled(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, el: Option<NodeId>, (url, plan): (String, u32), took: f64) -> Result<(), Terminated> {
    use crate::subresource_judge::{J_LINK, J_SHEET};
    let started = now(scope, host)? - took;
    let kind = if el.is_some() { J_LINK | crate::link_resource::OBTAINS_STYLESHEET << 8 } else { J_SHEET };
    let r = Request { cid, kind, url, el, doc: None, plan, client: None, referrer: None, integrity: String::new(), preload: None, load: 0, asked: None, initiator: "link", started, leg: Cell::default() };
    file(scope, host, &r, Answered::Network(None))
}

// …landed: what answered — its leg's, a controlling worker's asked now (`{bytes}`, `{blocked}` for none that is a
// response), the network's where it let the request through — judged, its source text decoded, its entry described.
pub(crate) fn classic_script_land(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, fetch: ClassicFetch) -> Result<Landed, Terminated> {
    use crate::subresource_judge::{facts_of, J_CLASSIC_SCRIPT, SRC_ASSET, SRC_NETWORK, SRC_SW_SYNC, S_NO_BODY};
    let ClassicFetch { request: r, parser, leg } = fetch;
    let response = match leg {
        Leg::Answered(landed, _) => return Ok(landed),
        Leg::Host(answer) => answer,
        Leg::Slot(id, _) => {
            let id = v8::Integer::new_from_unsigned(scope, id).into();
            let answer = call(scope, host, H_SCRIPT_TAKE, &[id])?;
            if parser {
                held_text_in(scope, host, answer.as_ref())?;
            }
            answer
        }
        Leg::Worker(dated) => {
            let mut sw_args = request_args(scope, &r).to_vec();
            let (binary, integrity_value) = (v8::Boolean::new(scope, true).into(), text(scope, &r.integrity));
            sw_args.extend([binary, integrity_value]);
            let sw = asked_worker(scope, host, &r, &sw_args)?;
            let sw_obj = sw.as_ref().map(|g| v8::Local::new(scope, g)).and_then(|l| v8::Local::<v8::Object>::try_from(l).ok());
            let blocked = sw_obj.and_then(|o| member(scope, o, "blocked")).is_some_and(|b| b.is_true());
            let sw_bytes = sw_obj.and_then(|o| member(scope, o, "bytes")).and_then(|b| view_bytes(scope, b));
            if let (Some(answer), true) = (sw.clone(), blocked) {
                // (…an answer that is no ok one is still a response, whose status its entry reports; a network error has none)
                return Ok(classic_answer(scope, cid, &r, (0, String::new(), Some(Answered::Worker(answer)), String::new()), (false, None, None)));
            }
            if let (Some(answer), Some(bytes)) = (sw, sw_bytes) {
                let facts = facts_of(scope, sw_obj, J_CLASSIC_SCRIPT, SRC_SW_SYNC);
                let v = classic_verdict(scope, cid, &r, &facts, SRC_SW_SYNC, &bytes);
                let content_type = header_of(scope, sw_obj, "content-type");
                let from = url_of(scope, sw_obj);
                return Ok(classic_answer(scope, cid, &r, (v, content_type, Some(Answered::Worker(answer)), from), (true, Some(bytes), None)));
            }
            // (…let through to the network: a parser-blocking one's dated as its slot would have been, its server's sleeps
            // counted as the request is made and only what is left of them past its date run on the event loop — its
            // parser waiting at nesting level zero, as the worker was asked: Browser#planned_external_asset)
            let mut args = request_args(scope, &r).to_vec();
            if let (true, Some(began)) = (parser, dated) {
                let since = (realm(scope, cid).event_loop.now() - began).max(0.0);
                args.push(v8::Number::new(scope, since).into());
            }
            call(scope, host, if parser { H_ASSET } else { H_FETCH }, &args)?
        }
    };
    // (…the parser's from the cross-visit asset cache — `[text, facts, bytes]`, its entry sized by its text where the cache
    // kept no facts — an inserted one's from the network)
    let response = response.map(|g| v8::Local::new(scope, g));
    let (body, meta, kept, source) = if parser {
        let got = response.and_then(|g| v8::Local::<v8::Array>::try_from(g).ok());
        let mut at = [None; 3];
        if let Some(g) = got {
            for (k, slot) in at.iter_mut().enumerate() {
                *slot = g.get_index(scope, k as u32).filter(|v| !v.is_null_or_undefined());
            }
        }
        let [body, meta, kept] = at;
        (body, meta.and_then(|m| v8::Local::<v8::Object>::try_from(m).ok()), kept, SRC_ASSET)
    } else {
        let resp = response.and_then(|g| v8::Local::<v8::Object>::try_from(g).ok());
        let body = resp.map(|o| member(scope, o, "body").unwrap_or_else(|| text(scope, "")));
        let kept = resp.and_then(|o| member(scope, o, "body_bytes"));
        (body, resp, kept, SRC_NETWORK)
    };
    let facts = facts_of(scope, meta, J_CLASSIC_SCRIPT, source);
    let no_body = if body.is_none() { S_NO_BODY } else { 0 };
    let kept = kept.and_then(|b| view_bytes(scope, b));
    let judged_by_bytes = !r.integrity.is_empty() || reports_hash(scope, &r);
    let bytes = if judged_by_bytes { kept.clone().unwrap_or_else(|| body.map_or_else(Vec::new, |b| b.to_rust_string_lossy(scope).into_bytes())) } else { Vec::new() };
    let v = classic_verdict(scope, cid, &r, &facts, source | no_body, &bytes);
    let content_type = header_of(scope, meta, "content-type");
    let from = url_of(scope, meta);
    let answered = match (source, meta) {
        (SRC_ASSET, None) => Answered::Text(body.map(|b| v8::Global::new(scope, b))),
        (_, meta) => Answered::Network(meta.map(|m| v8::Global::new(scope, v8::Local::<v8::Value>::from(m)))),
    };
    let host_text = body.map(|b| v8::Global::new(scope, b));
    Ok(classic_answer(scope, cid, &r, (v, content_type, Some(answered), from), (false, kept, host_text)))
}
// Whether a Content Security Policy asks for the hash of a response to `r`, a script's request (csp.rs `hashes`).
fn reports_hash(scope: &mut v8::PinScope<'_, '_>, r: &Request) -> bool {
    crate::csp::reports_hash(realm(scope, r.client.unwrap_or(r.cid)), "script")
}
// …which is reported, of the response of `facts` from `source` and its body's bytes `bytes`: a network error's is not,
// nor a response its integrity metadata refuses.
fn report_hash(scope: &mut v8::PinScope<'_, '_>, r: &Request, facts: &crate::subresource_judge::Facts, source: u32, bytes: &[u8]) {
    let cross_origin = facts.tainted || facts.response_type == "opaque";
    let refused = facts.network_error || source & crate::subresource_judge::S_NO_BODY != 0 || crate::integrity::integrity_refuses(bytes, &r.integrity, cross_origin);
    if !refused && reports_hash(scope, r) {
        crate::csp::response_hashed(scope, r.client.unwrap_or(r.cid), &r.url, "script", || (!cross_origin).then(|| bytes.to_vec()));
    }
}
// The verdict on a classic script's response (`judge`), its body's bytes `bytes` checked against its integrity metadata
// (none asked of a request with none) and its hash reported.
fn classic_verdict(scope: &mut v8::PinScope<'_, '_>, cid: i32, r: &Request, facts: &crate::subresource_judge::Facts, source: u32, bytes: &[u8]) -> u32 {
    use crate::subresource_judge::{judge, Consumer, J_CLASSIC_SCRIPT};
    report_hash(scope, r, facts, source, bytes);
    let bytes = if r.integrity.is_empty() { &[][..] } else { bytes };
    let quirks = realm(scope, cid).document_mode(r.doc).0;
    let consumer = Consumer { kind: J_CLASSIC_SCRIPT, obtains: 0, module_destination: "", preload_destination: "", integrity: &r.integrity, body: bytes, mode: "no-cors", quirks };
    judge(&consumer, source, facts)
}
// A document's encoding — none for no document (a worker's) — which a classic script's source text is decoded by where its
// Content-Type names none, and a style sheet's environment encoding.
pub(crate) fn document_charset(scope: &mut v8::PinScope<'_, '_>, doc: Option<NodeId>) -> String {
    doc.map_or_else(String::new, |d| crate::dom::dom(scope).arena.document_states.encoding(d).to_owned())
}
fn decode_classic(bytes: &[u8], content_type: &str, charset: &str) -> String {
    let encoding = crate::script::classic_script_encoding(content_type, charset);
    let e = encoding_rs::Encoding::for_label(encoding.as_bytes()).unwrap_or(encoding_rs::UTF_8);
    e.decode(bytes).0.into_owned()
}
// What a classic script's fetch answered: its verdict, its Content-Type, what answered it, for its entry — none of a
// preload's — and its response's URL, '' where that is its request's; and its body: `served` bytes (a preload's, a
// worker's), else the host's text, with the bytes it kept where they are not its text's UTF-8.
#[allow(clippy::type_complexity)]
fn classic_answer(
    scope: &mut v8::PinScope<'_, '_>,
    cid: i32,
    r: &Request,
    (v, content_type, answered, from): (u32, String, Option<Answered>, String),
    (served, raw, host_text): (bool, Option<Vec<u8>>, Option<v8::Global<v8::Value>>),
) -> Landed {
    use crate::subresource_judge::{V_CROSS_ORIGIN, V_OK};
    let ok = v & V_OK != 0;
    let body = if !ok {
        ScriptText::Decoded(String::new())
    } else {
        // (…served bytes decoded, and the host's text where its UTF-8 is not their encoding)
        let charset = document_charset(scope, r.doc);
        let utf8 = crate::script::classic_script_encoding(&content_type, &charset) == "UTF-8";
        match (served || !utf8, raw, host_text) {
            (false, _, Some(text)) => ScriptText::Host(text),
            (_, Some(bytes), _) => ScriptText::Decoded(decode_classic(&bytes, &content_type, &charset)),
            (_, None, Some(text)) => {
                let text = v8::Local::new(scope, text).to_rust_string_lossy(scope);
                ScriptText::Decoded(decode_classic(text.as_bytes(), &content_type, &charset))
            }
            (_, None, None) => ScriptText::Decoded(String::new()),
        }
    };
    if ok {
        let muted = v & V_CROSS_ORIGIN != 0;
        let arena = realm(scope, cid);
        crate::script::note_muted(arena, &r.url, muted);
        // (…its base URL its response's; a muted one's about:blank, which shows the page nothing of where it came from:
        // HTML "creating a classic script")
        let base = if muted { "about:blank".to_owned() } else { from };
        if let Some(el) = r.el {
            if base.is_empty() || base == r.url {
                arena.script_bases.remove(&el);
            } else {
                arena.script_bases.insert(el, base);
            }
        }
    }
    // (Once per element: a script appended while the parser is still running is fetched by both.)
    let (Some(answered), Some(el)) = (answered, r.el) else { return (ok, body, None) };
    let arena = realm(scope, cid);
    if arena.get(el).is_none_or(|n| n.element_flags & crate::element_flags::SCRIPT_TIMING_FILED != 0) {
        return (ok, body, None);
    }
    if let Some(n) = arena.get_mut_quietly(el) {
        n.element_flags |= crate::element_flags::SCRIPT_TIMING_FILED;
    }
    (ok, body, Some(entry_desc(scope, r, answered)))
}
// …a response object's URL, '' for none.
fn url_of(scope: &mut v8::PinScope<'_, '_>, obj: Option<v8::Local<'_, v8::Object>>) -> String {
    obj.and_then(|o| member(scope, o, "url")).map_or_else(String::new, |u| u.to_rust_string_lossy(scope))
}
// …and its header `name`, '' for none.
fn header_of(scope: &mut v8::PinScope<'_, '_>, obj: Option<v8::Local<'_, v8::Object>>, name: &str) -> String {
    let headers = obj.and_then(|o| member(scope, o, "headers")).and_then(|h| v8::Local::<v8::Object>::try_from(h).ok());
    headers.and_then(|h| crate::fetch_rules::response_header(scope, h, name)).unwrap_or_default()
}

// "Update the image data"'s fetch of request `load` of the image element `el` (of document `doc`, realm `cid`'s) for
// `url` (image_requests.rs `stable_state`): one its document has coming for another image already joined (image_requests.rs
// `join`), no request made; else the preload of it first (Fetch "fetch": "consume a preloaded resource", no
// worker, no network and no entry of its own) — its response judged (`judge`, J_IMAGE by its request's mode: an opaque
// one a cors request may not use) and decoded here — else a controlling service worker's `fetch` event (destination
// `image`), the request pending until it answers (`image_answered`); else the network's (`image_from_network`). What it
// comes to lands as an element task (image_requests.rs `land_*`).
pub(crate) fn obtain_image(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, cid: i32, el: NodeId, doc: NodeId, url: String, load: u32) {
    use crate::subresource_judge::{judge, Consumer, J_IMAGE, SRC_NETWORK, V_CROSS_ORIGIN, V_OK};
    let arena = realm(scope, cid);
    let plan = plan_in(arena, J_IMAGE, Some(el), Some(doc), None);
    let client = arena.get(el).map(|n| n.realm);
    let Ok(started) = now(scope, host) else { return };
    let network = crate::fetch_rules::fetch_route(&url, 0, "") == crate::fetch_rules::ROUTE_NETWORK;
    let mut r = Request { cid, kind: J_IMAGE, url, el: Some(el), doc: Some(doc), plan, client, referrer: None, integrity: String::new(), preload: None, load: 0, asked: None, initiator: "img", started, leg: Cell::default() };
    if let Some(body) = crate::media_document::take_body(realm(scope, cid), &r.url) {
        r.load = crate::image_requests::begin_coming(scope, cid, el, load, &r.url, false);
        let decoded = decode_image(&body);
        crate::image_requests::land_decoded(scope, r.load, decoded, false, 0.0);
        return;
    }
    let Ok(blocked) = blocked(scope, host, &r) else { return };
    // (…and one of a scheme that fetches nothing, `mailto:`)
    // (…and one a `srcset` or a `<picture>` selected that is mixed content)
    let mixed = realm(scope, cid).mixed_image_set(client.unwrap_or(cid), el, &r.url);
    let refused = blocked || mixed || network && !(r.url.starts_with("http:") || r.url.starts_with("https:"));
    if !refused && network && crate::image_requests::join(scope, cid, el, load, &r.url) {
        return;
    }
    r.load = crate::image_requests::begin_coming(scope, cid, el, load, &r.url, network && !refused);
    if refused {
        crate::image_requests::land_decoded(scope, r.load, None, false, 0.0);
        return;
    }
    let Ok(preloaded) = preloaded(scope, host, &r) else { return };
    if let Some(Taken { response, wait }) = preloaded {
        let consumer = Consumer { kind: J_IMAGE, obtains: 0, module_destination: "", preload_destination: "", integrity: "", body: b"", mode: fields(plan).0, quirks: false };
        let verdict = response.as_ref().map_or(0, |r| judge(&consumer, SRC_NETWORK, &r.facts()));
        let decoded = response.filter(|_| verdict & V_OK != 0).and_then(|r| decode_image(&r.body(scope)));
        crate::image_requests::land_decoded(scope, r.load, decoded, verdict & V_CROSS_ORIGIN != 0, wait);
        return;
    }
    let Ok(controlled) = controlled(scope, host) else { return };
    if !controlled || crate::fetch_rules::fetch_route(&r.url, crate::fetch_rules::FETCH_CONTROLLED, "") != crate::fetch_rules::ROUTE_SERVICE_WORKER {
        let _ = image_from_network(scope, host, &r);
        return;
    }
    // (…none answered at once: the network's)
    if let Ok(Some(r)) = dispatch(scope, host, r) {
        let _ = image_from_network(scope, host, &r);
    }
}
// The network's answer to the image request `r`: a `blob:` one its blob, read
// from this VM's blob URL store (the host has none of its bytes) — one revoked since the source was set is gone
// (Chrome: `error`); an http(s) one fetched and decoded on a thread of the host's own (`H_IMAGE_START`) — a page's images
// all at once, beside its script, as a browser fetches them — handed back as it is done (image_requests.rs
// `imageFetchLand`), landing as far after it began as its server took; else — a data: one, decoded host-side, or one no
// thread would start for — at once (`H_LOAD_IMAGE`), the same way (`land_fetched`).
fn image_from_network(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request) -> Result<(), Terminated> {
    let (cid, url, coming, plan) = (r.cid, r.url.as_str(), r.load, r.plan);
    if crate::fetch_rules::fetch_route(url, 0, "") == crate::fetch_rules::ROUTE_BLOB {
        let u = text(scope, url);
        let blob = call(scope, host, H_BLOB, &[u])?;
        let blob = blob.map(|b| v8::Local::new(scope, b)).and_then(|b| v8::Local::<v8::Object>::try_from(b).ok());
        let bytes = blob.and_then(|b| member(scope, b, "bytes")).and_then(|b| view_bytes(scope, b));
        let decoded = bytes.as_deref().and_then(decode_image);
        crate::image_requests::land_decoded(scope, coming, decoded, false, 0.0);
        return Ok(());
    }
    let start = (r.started, r.leg.get(), plan);
    fn request<'s>(scope: &mut v8::PinScope<'s, '_>, url: &str, plan: u32, cid: i32) -> [v8::Local<'s, v8::Value>; 3] {
        [text(scope, url), v8::Integer::new_from_unsigned(scope, plan).into(), v8::Integer::new(scope, cid).into()]
    }
    if crate::fetch_rules::fetch_route(url, 0, "") == crate::fetch_rules::ROUTE_NETWORK {
        let began = realm(scope, cid).event_loop.now();
        let mut args = request(scope, url, plan, cid).to_vec();
        args.push(v8::Number::new(scope, began).into());
        let id = call(scope, host, H_IMAGE_START, &args)?.and_then(|id| v8::Local::new(scope, id).uint32_value(scope)).unwrap_or(0);
        if id > 0 {
            crate::image_requests::begin_host_fetch(scope, cid, id, coming, url, start);
            return Ok(());
        }
    }
    let args = request(scope, url, plan, cid);
    let result = call(scope, host, H_LOAD_IMAGE, &args)?.map(|r| v8::Local::new(scope, r));
    let result = result.and_then(|r| v8::Local::<v8::Object>::try_from(r).ok());
    crate::image_requests::land_fetched(scope, host, coming, url, start, result)
}
// …and its entry filed (performance.js `recordResourceTiming`): its initiator, its no-cors-ness and whether it is filed
// at all the engine's (resource_timing.rs, J_IMAGE); the response's facts the host kept — its Server-Timing, its content
// encoding, whether its cache served it — else, a response it kept none of, its size alone; a broken load a network
// error, a response that arrived but decoded to no image one that did arrive.
pub(crate) fn file_image(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, el: NodeId, url: &str, start: Start, result: Option<v8::Local<'_, v8::Object>>) -> Result<(), Terminated> {
    let entry = image_entry(scope, el, url, start, result).into();
    call(scope, host, H_FILE, &[entry]).map(drop)
}
// …its description.
pub(crate) fn image_entry<'s>(scope: &mut v8::PinScope<'s, '_>, el: NodeId, url: &str, (started, leg, plan): Start, result: Option<v8::Local<'_, v8::Object>>) -> v8::Local<'s, v8::Object> {
    let flag = |scope: &mut v8::PinScope<'_, '_>, k: &str| result.and_then(|r| member(scope, r, k)).is_some_and(|v| v.boolean_value(scope));
    let fetched = result.is_some() && !flag(scope, "unsupported");
    let entry = v8::Object::new(scope);
    let set = |scope: &mut v8::PinScope<'_, '_>, k: &str, v: v8::Local<'_, v8::Value>| {
        let k = text(scope, k);
        entry.set(scope, k, v);
    };
    let (name, kind) = (text(scope, url), v8::Integer::new_from_unsigned(scope, crate::subresource_judge::J_IMAGE).into());
    set(scope, "name", name);
    set(scope, "kind", kind);
    let plan = v8::Integer::new_from_unsigned(scope, plan).into();
    set(scope, "plan", plan);
    let nid = v8::Number::new(scope, el.to_f64()).into();
    set(scope, "nid", nid);
    let broken = fetched && flag(scope, "broken");
    let broken = v8::Boolean::new(scope, broken).into();
    set(scope, "broken", broken);
    let start = v8::Number::new(scope, started).into();
    set(scope, "startTime", start);
    let worker = WorkerLeg::value(scope, leg);
    set(scope, "worker", worker);
    if let Some(result) = result.filter(|_| fetched) {
        match member(scope, result, "meta") {
            Some(meta) => set(scope, "resp", meta),
            None => {
                let encoded = member(scope, result, "encoded").and_then(|e| e.int32_value(scope)).unwrap_or(0);
                let encoded = v8::Integer::new(scope, encoded).into();
                set(scope, "encoded", encoded);
                set(scope, "decoded", encoded);
                let ok = v8::Integer::new(scope, 200).into();
                set(scope, "status", ok);
            }
        }
    }
    entry
}
// …an image's bytes decoded (image_decode.rs `decode`): none where they are no image, or none at all.
pub(crate) fn decode_image(bytes: &[u8]) -> Option<crate::image_decode::Bitmap> {
    if bytes.is_empty() {
        return None;
    }
    match std::panic::catch_unwind(|| crate::image_decode::decode(bytes, None)) {
        Ok(crate::image_decode::Decoded::Bitmap(b)) => Some(b),
        _ => None,
    }
}

// A controlled image's answer (`obtainResume`), for a request no later one aborted: none — the request let through —
// the network's (`image_from_network`); else judged as the request's mode makes it, its entry the answer's (a network
// error's one of its times), its body decoded — an opaque one's `render` — and landed.
fn image_answered(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request, answer: Option<v8::Local<'_, v8::Object>>, redirected: bool, render: Option<Vec<u8>>) -> Result<(), Terminated> {
    use crate::subresource_judge::{facts_of, judge, Consumer, J_IMAGE, SRC_SW_EVENT, V_CROSS_ORIGIN, V_OK};
    if !realm(scope, r.cid).image_awaited(r.load) {
        return Ok(());
    }
    let Some(answer) = answer else {
        return image_from_network(scope, host, r);
    };
    let mut facts = facts_of(scope, Some(answer), J_IMAGE, SRC_SW_EVENT);
    facts.redirected = redirected;
    let consumer = Consumer { kind: J_IMAGE, obtains: 0, module_destination: "", preload_destination: "", integrity: "", body: b"", mode: fields(r.plan).0, quirks: false };
    let verdict = judge(&consumer, SRC_SW_EVENT, &facts);
    let bytes = if verdict & V_OK != 0 { render.filter(|b| !b.is_empty()).or_else(|| member(scope, answer, "bytes").and_then(|b| view_bytes(scope, b))) } else { None };
    let answered = if bytes.is_some() {
        answer
    } else {
        let refused = v8::Object::new(scope);
        let (k, yes) = (text(scope, "blocked"), v8::Boolean::new(scope, true).into());
        refused.set(scope, k, yes);
        refused
    };
    file(scope, host, r, Answered::Worker(v8::Global::new(scope, v8::Local::<v8::Value>::from(answered))))?;
    let decoded = bytes.as_deref().and_then(decode_image);
    crate::image_requests::land_decoded(scope, r.load, decoded, verdict & V_CROSS_ORIGIN != 0, 0.0);
    Ok(())
}

// Fetching the selected resource `url` of the media element `el` (of document `doc`, realm `cid`'s) under its load `load`
// (media.rs `fetch_selected`): what it came to — the resource, a failure, or a controlling service worker's `fetch` event
// to answer it (`audio_answered`, which hands the outcome to media.rs `fetched`):
//   - a video's: a controlling service worker's answer (destination `video`), whose empty body is a failed decode, never
//     the network's; else the network's (the host's, as an image's: its CORS verdict and taint); else a scheme's; its
//     first frame decoded (video.rs `decode`);
//   - an audio's, fetched but not decoded: a controlling service worker's `fetch` event (the fetch IS the observable),
//     else the network's, else a scheme's — its verdict (`judge`: one Fetch allows its mode, no HTTP 4xx / 5xx, and one
//     with no media data at all errs too) its readiness, its duration read off its container (audio.rs);
// its entry the answer's or the response's. With it, how long the network's server took — its sleeps, counted as a script
// fetch's are (Browser#media_bytes) — the virtual ms after the fetch began it lands at.
pub(crate) fn fetch_media(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, cid: i32, el: NodeId, doc: NodeId, url: String, load: u32) -> (MediaFetched, f64) {
    let video = realm(scope, cid).get(el).is_some_and(|n| n.is_html_named("video"));
    if let Some(body) = video.then(|| crate::media_document::take_body(realm(scope, cid), &url)).flatten() {
        return (decoded_video(scope, &body, false).map_or(MediaFetched::Failed, MediaFetched::Arrived), 0.0);
    }
    let kind = if video { crate::subresource_judge::J_VIDEO } else { crate::subresource_judge::J_AUDIO };
    let Ok(started) = now(scope, host) else { return (MediaFetched::Failed, 0.0) };
    let plan = plan_in(realm(scope, cid), kind, Some(el), Some(doc), None);
    let r = Request { cid, kind, url, el: Some(el), doc: Some(doc), plan, client: None, referrer: None, integrity: String::new(), preload: None, load, asked: None, initiator: if video { "video" } else { "audio" }, started, leg: Cell::default() };
    let mut took = 0.0;
    if !matches!(blocked(scope, host, &r), Ok(false)) {
        return (MediaFetched::Failed, took);
    }
    let done = if video { fetch_video(scope, host, &r, &mut took).map(|v| v.map_or(MediaFetched::Failed, MediaFetched::Arrived)) } else { fetch_audio(scope, host, r, &mut took) };
    (done.unwrap_or(MediaFetched::Failed), took)
}
// …the time a host's `{…, slept}` answer says its server took.
fn slept_of(scope: &mut v8::PinScope<'_, '_>, got: Option<v8::Local<'_, v8::Object>>) -> f64 {
    got.and_then(|g| member(scope, g, "slept")).and_then(|v| v.number_value(scope)).filter(|v| v.is_finite()).unwrap_or(0.0)
}

// What fetching a media element's resource came to: the resource, a failure — or a worker's to answer.
pub(crate) enum MediaFetched {
    Arrived(crate::media::MediaResource),
    Failed,
    Pending,
}

fn fetch_video(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request, took: &mut f64) -> Result<Option<crate::media::MediaResource>, Terminated> {
    use crate::subresource_judge::{facts_of, judge, Consumer, J_VIDEO, SRC_SW_SYNC, S_EMPTY, V_CROSS_ORIGIN, V_OK};
    let mut args = request_args(scope, r).to_vec();
    let (binary, integrity) = (v8::Boolean::new(scope, true).into(), text(scope, ""));
    args.extend([binary, integrity]);
    let (bytes, tainted) = if let Some(answer) = asked_worker(scope, host, r, &args)? {
        let local = v8::Local::new(scope, &answer);
        let obj = v8::Local::<v8::Object>::try_from(local).ok();
        file(scope, host, r, Answered::Worker(answer))?;
        // (…an intercepted response with an empty body a failed decode — never the network's for bytes the worker
        // answered — as a refused one is)
        let bytes = obj.and_then(|o| member(scope, o, "bytes")).and_then(|b| view_bytes(scope, b));
        let empty = bytes.as_ref().is_none_or(Vec::is_empty);
        let facts = facts_of(scope, obj, J_VIDEO, SRC_SW_SYNC);
        let consumer = Consumer { kind: J_VIDEO, obtains: 0, module_destination: "", preload_destination: "", integrity: "", body: b"", mode: fields(r.plan).0, quirks: false };
        let verdict = judge(&consumer, SRC_SW_SYNC | if empty { S_EMPTY } else { 0 }, &facts);
        if verdict & V_OK == 0 {
            return Ok(None);
        }
        (bytes, verdict & V_CROSS_ORIGIN != 0)
    } else if crate::fetch_rules::fetch_route(&r.url, 0, "") == crate::fetch_rules::ROUTE_NETWORK {
        // (…the network's, with the CORS verdict and taint the host's image loader makes: `{bytes, tainted, meta}`, none
        // for a failed load)
        let args = request_args(scope, r);
        let got = call(scope, host, H_MEDIA_BYTES, &args)?.map(|g| v8::Local::new(scope, g));
        let got = got.and_then(|g| v8::Local::<v8::Object>::try_from(g).ok());
        *took = slept_of(scope, got);
        let meta = got.and_then(|g| member(scope, g, "meta")).map(|m| v8::Global::new(scope, m));
        let entries = [entry_desc(scope, r, Answered::Network(meta)), entry_desc(scope, r, Answered::Network(None))];
        file_as_landed(scope, host, r, entries, *took)?;
        let bytes = got.and_then(|g| member(scope, g, "bytes")).and_then(|b| view_bytes(scope, b));
        (bytes, got.and_then(|g| member(scope, g, "tainted")).is_some_and(|t| t.is_true()))
    } else {
        // (…a scheme's, which never taints)
        (scheme_response(scope, host, &r.url)?.map(|(body, _)| body), false)
    };
    Ok(bytes.and_then(|bytes| decoded_video(scope, &bytes, tainted)))
}
// The video whose file `bytes` is, its first frame decoded: none for one that can't be.
fn decoded_video(scope: &mut v8::PinScope<'_, '_>, bytes: &[u8], tainted: bool) -> Option<crate::media::MediaResource> {
    if bytes.is_empty() {
        return None;
    }
    let video = std::panic::catch_unwind(|| crate::video::decode(bytes)).ok().flatten()?;
    let frame = crate::dom::u8_clamped_array(scope, video.rgba);
    let frame = crate::image_requests::Pixels::of(scope, frame);
    Some(crate::media::MediaResource::Video { width: f64::from(video.width), height: f64::from(video.height), duration: video.duration, tainted, frame })
}

fn fetch_audio(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: Request, took: &mut f64) -> Result<MediaFetched, Terminated> {
    let ctrl = call(scope, host, H_CONTROLLER, &[])?.and_then(|c| v8::Local::new(scope, c).uint32_value(scope)).unwrap_or(0);
    let r = if ctrl != 0 && crate::fetch_rules::fetch_route(&r.url, crate::fetch_rules::FETCH_CONTROLLED, "") == crate::fetch_rules::ROUTE_SERVICE_WORKER {
        match dispatch(scope, host, r)? {
            None => return Ok(MediaFetched::Pending),
            Some(r) => r,
        }
    } else {
        r
    };
    audio_from_network(scope, host, &r, took)
}
// …from the network (or a scheme): its readiness, or a failure.
fn audio_from_network(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request, took: &mut f64) -> Result<MediaFetched, Terminated> {
    use crate::fetch_rules::{fetch_route, ROUTE_BLOB, ROUTE_DATA, ROUTE_NETWORK};
    use crate::subresource_judge::{facts_of, SRC_NETWORK, SRC_SCHEME};
    let blocked = || Facts { network_error: true, ..Default::default() };
    match fetch_route(&r.url, 0, "") {
        ROUTE_DATA | ROUTE_BLOB => {
            let bytes = scheme_response(scope, host, &r.url)?.map(|(b, _)| b);
            let facts = if bytes.is_some() { Facts { status: Some(200), ..Default::default() } } else { blocked() };
            Ok(audio_settled(r, &facts, SRC_SCHEME, bytes.as_deref()))
        }
        ROUTE_NETWORK => {
            // (…the network's `{bytes, meta}`: its facts — none for a network error — and its bytes, none for a status
            // that is no resource's)
            let args = request_args(scope, r);
            let got = call(scope, host, H_MEDIA_BYTES, &args)?.map(|g| v8::Local::new(scope, g));
            let got = got.and_then(|g| v8::Local::<v8::Object>::try_from(g).ok());
            *took = slept_of(scope, got);
            let meta = got.and_then(|g| member(scope, g, "meta"));
            let answered = Answered::Network(meta.map(|m| v8::Global::new(scope, m)));
            let entries = [entry_desc(scope, r, answered), entry_desc(scope, r, Answered::Network(None))];
            file_as_landed(scope, host, r, entries, *took)?;
            let meta = meta.and_then(|m| v8::Local::<v8::Object>::try_from(m).ok());
            let bytes = got.and_then(|g| member(scope, g, "bytes")).and_then(|b| view_bytes(scope, b));
            let facts = if meta.is_some() { facts_of(scope, meta, r.kind & 0xff, SRC_NETWORK) } else { blocked() };
            Ok(audio_settled(r, &facts, SRC_NETWORK, bytes.as_deref()))
        }
        _ => Ok(audio_settled(r, &blocked(), SRC_NETWORK, None)),
    }
}
// …its verdict, `bytes` its body: a usable one's resource — its duration its container's (audio.rs), +Infinity where it
// says none — a refused one a failure, as an image is (Chrome 159 and Firefox 162).
fn audio_settled(r: &Request, facts: &crate::subresource_judge::Facts, source: u32, bytes: Option<&[u8]>) -> MediaFetched {
    use crate::subresource_judge::{judge, Consumer, J_AUDIO, S_EMPTY, V_OK};
    let consumer = Consumer { kind: J_AUDIO, obtains: 0, module_destination: "", preload_destination: "", integrity: "", body: b"", mode: fields(r.plan).0, quirks: false };
    let empty = bytes.is_none_or(<[u8]>::is_empty);
    if judge(&consumer, source | if empty { S_EMPTY } else { 0 }, facts) & V_OK == 0 || bytes.is_some_and(|bytes| image::guess_format(bytes).is_ok()) {
        return MediaFetched::Failed;
    }
    let duration = bytes.and_then(crate::audio::duration).unwrap_or(f64::INFINITY);
    MediaFetched::Arrived(crate::media::MediaResource::Audio { duration })
}
// A controlled audio's answer (`obtainResume`): none — the request let through — the network's; else the answer's
// verdict (an empty one's no media data), its entry filed; the outcome handed to the element (media.rs `fetched`).
fn audio_answered(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, r: &Request, answer: Option<v8::Local<'_, v8::Object>>, redirected: bool, render: Option<Vec<u8>>) -> Result<(), Terminated> {
    use crate::subresource_judge::{facts_of, SRC_SW_EVENT};
    let mut took = 0.0;
    let done = match answer {
        None => audio_from_network(scope, host, r, &mut took)?,
        Some(answer) => {
            file(scope, host, r, Answered::Worker(v8::Global::new(scope, v8::Local::<v8::Value>::from(answer))))?;
            let bytes = render.filter(|b| !b.is_empty()).or_else(|| member(scope, answer, "bytes").and_then(|b| view_bytes(scope, b)));
            let mut facts = facts_of(scope, Some(answer), r.kind & 0xff, SRC_SW_EVENT);
            facts.redirected = redirected;
            audio_settled(r, &facts, SRC_SW_EVENT, bytes.as_deref())
        }
    };
    if let Some(el) = r.el {
        crate::media::fetched(scope, r.cid, el, r.load, done, took, host);
    }
    Ok(())
}

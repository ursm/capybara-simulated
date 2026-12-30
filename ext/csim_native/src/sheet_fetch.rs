// A style sheet as fetched for a URL — a `<link>`'s and an `<?xml-stylesheet?>`'s, the cascade's sheets and `@import`s —
// and a `<link rel=stylesheet>`'s load: the engine's ladder (subresource_obtain.rs's host steps reach past it).
//   - a `data:` URL of CSS, a `blob:` URL's blob;
//   - the preload its request takes (preload_map.rs), its owner's once for the sheet it obtains;
//   - a controlling service worker's answer (destination `style`), one dispatch per request for the sheet its owner
//     obtains — the cascade, `.sheet` and the link's load share it — an `@import`'s per document and controller;
//   - the network's, through the asset cache the host keeps per document, a failure its owner's for the sheet it obtains
//     (the cache keeps none: Chrome's memory cache keeps no error).
// Judged by the engine (subresource_judge.rs `judge`, J_SHEET: a style sheet's type, its integrity against its owner's
// request's metadata, kept per what answered for the sheet), and decoded as CSS Syntax "decode" has it (text_codec.rs
// `stylesheet_encoding`), the encoding it decoded in kept by URL — an `@import`'s environment.
//
// A sheet owner's request (`SheetRequest`) is the one of the sheet it obtains (`NodeData::sheet_gen`): its integrity as it
// obtained it — a change of it after is no trigger to fetch again — and what its readers share. Kept by the owner
// (`RealmArena::sheet_requests`) until it goes; a realm's own (`RealmSheets`) until its page goes (`forget`).

use std::collections::HashMap;
use rustc_hash::FxHashMap;
use std::rc::Rc;

use crate::dom::{realm, NodeId};
use crate::font_files::Terminated;
use crate::resource_timing::WorkerLeg;
use crate::subresource_judge::{facts_of, judge, Consumer, Facts, J_CSS_MODULE, J_SHEET, SRC_ASSET, SRC_NETWORK, SRC_SCHEME, SRC_SW_SYNC, S_NO_BODY, V_CROSS_ORIGIN, V_FETCHED, V_OK};
use crate::subresource_obtain::{call, now, H_ASSET, H_CONTROLLER, H_DOCUMENT, H_FILE};
use crate::subresource_plan::{destination_bits, plan_in, PLAN_REQUEST};
use crate::timers::whole_ms_until;

// A sheet's owner, and its node document (its request's client's).
#[derive(Clone, Copy)]
pub(crate) struct Owner {
    pub(crate) id: NodeId,
    pub(crate) doc: Option<NodeId>,
}

#[derive(Default)]
pub(crate) struct SheetRequest {
    sheet_gen: u32,
    integrity: String,
    verdicts: FxHashMap<u32, u32>,
    // (…the preload it took, by request — `"{plan & PLAN_REQUEST} {url}"` — None for a network error, and when it is in, on
    // the clock)
    preload: Option<(String, Option<Rc<crate::preload_map::Response>>, f64)>,
    // (…a controlling service worker's answers, by request)
    answers: HashMap<String, WorkerAnswer>,
    // (…a fetch through the asset cache that failed, and what it answered)
    failed: Option<(String, Option<v8::Global<v8::Value>>)>,
    // (…and what the fetch its link began as it was connected answered — the cache's at once, or its slot's as its load task
    // took it: `fetch_begin` — which its readers take rather than ask the cache again)
    answered: Option<(String, v8::Global<v8::Value>)>,
    // (…and how long that slot's took on the clock, in ms, as its load task lands: its entry's start that long before)
    took: f64,
    // (…a `blob:` URL's sheet texts, by URL, `charset` and integrity)
    blob_texts: HashMap<String, Option<String>>,
    // (…and whether it made none — its policy, its integrity metadata or its URL refused — which asking again would only
    // fetch again)
    pub(crate) made_none: bool,
    // (…and whether its document's abort cancelled its fetch: a network error, whatever asks)
    cancelled: bool,
    // (…and whether its link's load task has processed it yet — HTML "process the linked resource" makes its sheet, which
    // nothing reads before: `fetch_land` — and whether the cascade was handed none for it as it waited, which it is to be
    // handed again)
    pub(crate) processed: bool,
    pub(crate) read_unprocessed: bool,
    // (…and whether its document's CSP list refused it as it was asked, once: `sheet_refused`)
    refused: Option<bool>,
}

// A realm's own: the encodings its sheets decoded in, by URL; the service worker answers of an `@import` and of a CSS
// module script (`css_module_text`, its answer's bytes), by controller and request; an `@import`'s `blob:` sheets' texts.
#[derive(Default)]
pub(crate) struct RealmSheets {
    // A `<link>`'s fetch of its sheet under way, begun as it was connected (`fetch_begin`): the host's slot, by owner —
    // and the owners whose fetch its document's abort cancelled (`fetches_abort`).
    flights: FxHashMap<NodeId, LinkFlight>,
    cancelled: rustc_hash::FxHashSet<NodeId>,
    // …and an `@import`'s fetch under way, by request — `"{plan & PLAN_REQUEST} {url}"` — whoever's sheet asked for it
    // first (`resolve_imports`).
    import_flights: HashMap<String, ImportFlight>,
    // …and what one of those answered, taken as it came in — a failure too — kept for the fetch that hands its sheet over
    // (`asset`) — the asset memo keeps no `no-store` response, which that fetch made again, on the clock — and for another
    // owner's import still under way with its key, which reads it as it lands rather than fetch again. Dropped as the last
    // of those has read it or its tree is let go of (`drop_unjoined`): a later import of the request fetches it again
    // (Chrome 159 and Firefox 162: one request for two links importing one `no-store` sheet in flight together, its
    // failure theirs both, and a second for a link made once they had let it go — csim-bench wk65 `G9` – `G11`).
    import_answers: HashMap<String, v8::Global<v8::Value>>,
    // …and a preload's response a sheet of the document took, by request, for the others that ask for it before it has
    // landed, and for the imports it lands for (`take_preload`): one request (Chrome 159 and Firefox 162, 2026-12-29),
    // where one made once it has landed asks again, a `no-store` response's (Chrome and HTML; Firefox shares it still).
    preloaded: HashMap<String, Preloaded>,
    // …and the `@import` tree of an owner's sheet as it was last made, which its load waits for (`imports_due`).
    trees: FxHashMap<NodeId, ImportTree>,
    encodings: HashMap<String, &'static str>,
    answers: HashMap<String, WorkerAnswer>,
    blob_texts: HashMap<String, Option<String>>,
    // The locations of its sheets that are not origin-clean (`tells_of_fetches`).
    unclean: rustc_hash::FxHashSet<String>,
}

impl RealmSheets {
    // The `@import` answers no tree's import under way joined any more let go of (`import_answers`).
    fn drop_unjoined(&mut self) {
        let trees = &self.trees;
        self.import_answers.retain(|key, _| joined(trees, key));
    }
    // …the preloads' responses landed by `clock` that no import waits for, too.
    fn drop_landed(&mut self, clock: f64) {
        let trees = &self.trees;
        self.preloaded.retain(|key, taken| taken.due_at > clock || joined(trees, key));
    }
}
// …whether an import of `trees` under way joined the fetch of request `key`.
fn joined(trees: &FxHashMap<NodeId, ImportTree>, key: &str) -> bool {
    trees.values().any(|t| t.under_way.iter().any(|i| i.key.as_deref() == Some(key)))
}
// …the response, None for a network error, and when it is in, on the clock.
#[derive(Clone)]
struct Preloaded {
    response: Option<Rc<crate::preload_map::Response>>,
    due_at: f64,
}
// …what of it is to land, its request — `"{plan & PLAN_REQUEST} {url}"` — and when it began and its response comes in, on the
// clock.
struct LinkFlight {
    lands: LinkLands,
    request: String,
    began: f64,
    due_at: f64,
}
// …the host's slot, or the response of the preload its link took, None for a network error — kept here, as the link's request
// (`SheetRequest`) is made anew where it is disconnected or disabled before the response lands, and is handed it then.
enum LinkLands {
    Slot(u32),
    Preload(Option<Rc<crate::preload_map::Response>>),
}
impl LinkFlight {
    fn slot(&self) -> Option<u32> {
        match self.lands {
            LinkLands::Slot(slot) => Some(slot),
            LinkLands::Preload(_) => None,
        }
    }
}
// …an `@import`'s: the host's slot, none of a preload's.
#[derive(Clone, Copy)]
struct ImportFlight {
    slot: Option<u32>,
    began: f64,
    due_at: f64,
}
// The `@import`s a sheet owner's sheet `made` (its id and rev, sheet_feed.rs `make`) asked for, its whole tree as far as
// it is known: those still under way, handed to the style engine — their rules applied — only as its owner's load task
// lands them (`imports_land`), each level's own then asked for in turn; when the last of them comes in, as late as their
// servers took; whether one failed. In a document of mode `quirks`; none `made`, a CSSOM rule's or an
// `<?xml-stylesheet?>`'s, handed over at once.
pub(crate) struct ImportTree {
    owner: Option<(NodeId, (u32, u32))>,
    quirks: bool,
    under_way: Vec<Import>,
    due_at: f64,
    failed: bool,
}
// …one of them: its request (url, referrer) — its key, where its fetch is a flight of its own — the environment it is
// decoded in, how deep in the tree it is, when the sheet importing it came in, which its fetch is dated by, and
// whether it is a network error with no fetch: its document's CSP list refuses it, its document's abort cancelled it.
struct Import {
    url: String,
    referrer: Option<String>,
    key: Option<String>,
    env: Option<String>,
    depth: usize,
    since: f64,
    refused: bool,
}

// How many ms after now the response of the `<link>` `el`'s style sheet at `url` comes in, its request `plan`: HTML "fetch
// and process the linked resource" begun as the link is connected, in parallel — the host's slot (browser.rb
// `script_fetch_start`, the asset cache's flight for its document, which its load task takes: `fetch_land`), its server's
// sleeps counted as the request is made — one a preload scanner saw dated as its parse began (`scanned`) — and its load
// task queued that much later (link_loads.rs) — or its preload's response, still to land. 0 for none begun: a scheme's, a
// preload's that is in, a controlling worker's, one the cache answers at once.
pub(crate) fn fetch_begin(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, el: NodeId, url: &str, plan: u32, scanned: bool) -> Result<f64, Terminated> {
    // (…a network error at once of one its document's policy refuses: `fetch_land`)
    if sheet_refused(scope, cid, el, Some(url)) {
        forget_flight(scope, cid, host, el)?;
        return Ok(0.0);
    }
    // (…the one under way, where its link asks again for the request it made: what is left of it)
    let key = format!("{} {url}", plan & PLAN_REQUEST);
    let arena = realm(scope, cid);
    let clock = arena.event_loop.now();
    if let Some(flight) = arena.realm_state(cid).and_then(|s| s.sheet_fetches.flights.get(&el)).filter(|flight| flight.request == key) {
        return Ok(whole_ms_until(clock, flight.due_at));
    }
    forget_flight(scope, cid, host, el)?;
    // (…none where its response is in at once — a scheme's (sheet_feed.rs `fetched_sheet` reads one at once), its sheet's
    // answer kept, a preload's, the asset cache's: its sheet processed as it begins, its `load` its task's still — as
    // Chrome and Firefox expose a sheet the memory cache holds before the script after it runs (WPT
    // css/cssom/HTMLLinkElement-load-event.html))
    if crate::fetch_rules::fetch_route(url, 0, "") != crate::fetch_rules::ROUTE_NETWORK {
        return Ok(0.0);
    }
    if realm(scope, cid).sheet_requests.get(&el).and_then(|r| r.answered.as_ref()).is_some_and(|(k, _)| *k == key) {
        return Ok(processed_now(realm(scope, cid), cid, el));
    }
    let doc = crate::node_handle::node_document_of(scope, el);
    if let Some(response) = owner_preload(scope, cid, host, Owner { id: el, doc }, url, plan)? {
        let arena = realm(scope, cid);
        let due_at = request_of(arena, el).preload.as_ref().map_or(clock, |(.., due_at)| *due_at);
        if due_at <= clock {
            return Ok(processed_now(arena, cid, el));
        }
        if let Some(s) = arena.realm_state_mut(cid) {
            s.sheet_fetches.flights.insert(el, LinkFlight { lands: LinkLands::Preload(response), request: key, began: clock, due_at });
        }
        return Ok(whole_ms_until(clock, due_at));
    }
    if call(scope, host, H_CONTROLLER, &[])?.is_some_and(|c| v8::Local::new(scope, c).uint32_value(scope).unwrap_or(0) != 0) {
        return Ok(0.0);
    }
    let began = crate::script_fetch::began_at(realm(scope, cid), cid, scanned);
    match begin_flight(scope, cid, host, Some(el), url, plan, None, began)? {
        Flight::Slot(slot, due) => {
            if let Some(s) = realm(scope, cid).realm_state_mut(cid) {
                s.sheet_fetches.flights.insert(el, LinkFlight { lands: LinkLands::Slot(slot), request: key, began, due_at: clock + due });
            }
            Ok(due)
        }
        Flight::Answered(answer) => {
            let answer = v8::Local::new(scope, answer);
            keep_answer(scope, cid, el, url, plan, answer);
            Ok(processed_now(realm(scope, cid), cid, el))
        }
        Flight::None => Ok(0.0),
    }
}
// …the owner's sheet processed from now (sheet_feed.rs `fetched_sheet`) — the cascade made stale for it where it was
// handed without it, its key the same (one never handed it since it was connected is stale already, its key moved).
fn processed_now(arena: &mut crate::dom::RealmArena, cid: i32, el: NodeId) -> f64 {
    let request = request_of(arena, el);
    request.processed = true;
    if std::mem::take(&mut request.read_unprocessed) {
        arena.stale_cascade(cid, true);
    }
    0.0
}
// A style resource's fetch begun in parallel (`begin_flight`): the host's slot and how many ms after now its response
// comes in; the asset cache's answer at once; or none.
enum Flight {
    Slot(u32, f64),
    Answered(v8::Global<v8::Value>),
    None,
}
// …the host's slot (browser.rb `script_fetch_start`, the asset cache's flight for the document, which a fetch of the
// request made later joins: `asset_request`), the request of the client of `el` (none: the document's), its server's sleeps
// counted as it is made, dated as it `began` on the clock — a preload scanner's as its parse began, an `@import`'s as the
// sheet that imports it came in — referred by `referrer` where it names one of its own (an `@import`'s, the location of
// the sheet importing it).
#[allow(clippy::too_many_arguments)]
fn begin_flight(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, el: Option<NodeId>, url: &str, plan: u32, referrer: Option<&str>, began: f64) -> Result<Flight, Terminated> {
    use crate::subresource_obtain::{next_slot, slept_ms, H_SCRIPT_START};
    let arena = realm(scope, cid);
    let clock = arena.event_loop.now();
    let client = match el.and_then(|el| arena.get(el)).map(|n| n.realm) {
        Some(c) => v8::Integer::new(scope, c).into(),
        None => v8::undefined(scope).into(),
    };
    let id = next_slot();
    let referrer = match referrer {
        Some(r) => text_value(scope, r),
        None => v8::null(scope).into(),
    };
    let args = [
        text_value(scope, url),
        v8::Integer::new_from_unsigned(scope, plan).into(),
        referrer,
        client,
        v8::Boolean::new(scope, true).into(),
        v8::Number::new(scope, began).into(),
        v8::Integer::new_from_unsigned(scope, id).into(),
    ];
    let Some(started) = call(scope, host, H_SCRIPT_START, &args)? else { return Ok(Flight::None) };
    if !v8::Local::new(scope, &started).is_number() {
        return Ok(Flight::Answered(started));
    }
    let slept = slept_ms(scope, v8::Local::new(scope, started));
    Ok(Flight::Slot(id, (began + slept - clock).max(0.0)))
}

// What became of an owner's `@import` tree as its load task runs (`imports_land`): its next level due so many ms after now;
// or all of it in — loaded, or not: one failed — a network error, a status not ok, a type not text/css — its owner's
// `error` (HTML "update a style block" and the link's "process the linked resource": its critical subresources failed to
// obtain, Chrome and Firefox `serr`, rv-sh-probe `q11_import_fail`), or its document's abort cancelled what was under way.
pub(crate) enum TreeLanded {
    Next(f64),
    Done(bool),
}
// The owner `el`'s `@import` tree as its load task runs: the ones under way landed — their slots taken (the document's
// asset memo, their cookies) — and handed to the style engine, their own `@import`s asked for and fetched in parallel,
// dated as their sheets came in (`hand_over`).
pub(crate) fn imports_land(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, el: NodeId) -> Result<TreeLanded, Terminated> {
    let Some(state) = realm(scope, cid).realm_state_mut(cid) else { return Ok(TreeLanded::Done(true)) };
    let cancelled = state.sheet_fetches.cancelled.remove(&el);
    let Some(mut tree) = state.sheet_fetches.trees.remove(&el) else { return Ok(TreeLanded::Done(!cancelled)) };
    let mut landed = std::mem::take(&mut tree.under_way);
    if cancelled {
        state.sheet_fetches.drop_unjoined();
        landed.iter_mut().for_each(|import| import.refused = true);
        tree.failed = true;
    }
    let moved = !landed.is_empty();
    hand_over(scope, cid, host, landed, true, &mut tree)?;
    let arena = realm(scope, cid);
    if moved {
        arena.rules_handed(cid);
    }
    if tree.under_way.is_empty() {
        return Ok(TreeLanded::Done(!tree.failed));
    }
    let next = whole_ms_until(arena.event_loop.now(), tree.due_at);
    if let Some(s) = arena.realm_state_mut(cid) {
        s.sheet_fetches.trees.insert(el, tree);
    }
    Ok(TreeLanded::Next(next))
}
// The `@import` tree of the owner's sheet let go of: its sheet was made again of a block that imports nothing, which its
// connection asks nothing of (link_loads.rs).
pub(crate) fn imports_forget(arena: &mut crate::dom::RealmArena, cid: i32, el: NodeId) {
    if let Some(s) = arena.realm_state_mut(cid) {
        s.sheet_fetches.trees.remove(&el);
        s.sheet_fetches.cancelled.remove(&el);
        s.sheet_fetches.drop_unjoined();
    }
}
// …how many ms after now the owner's load task is to run for its `@import` tree — the sheet `made` — -1 where it has none
// (sheet_feed.rs `imports_due`).
pub(crate) fn imports_due(arena: &mut crate::dom::RealmArena, cid: i32, el: NodeId, made: (u32, u32)) -> f64 {
    let clock = arena.event_loop.now();
    let Some(tree) = arena.realm_state(cid).and_then(|s| s.sheet_fetches.trees.get(&el)).filter(|t| t.owner.is_some_and(|(_, of)| of == made)) else { return -1.0 };
    whole_ms_until(clock, tree.due_at)
}
// Whether the `<link>` `el`'s fetch of `url` begun as it was connected, its request `plan`, is in as its load task runs —
// not where its document's abort cancelled it, or its policy refused it, a network error: its slot taken — its response the document's asset
// memo's, its cookies stored — and its sheet processed from here, the cascade's and `.sheet`'s to read (sheet_feed.rs
// `fetched_sheet`); none begun, its load obtains its sheet as it is.
pub(crate) fn fetch_land(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, el: NodeId, url: &str, plan: u32) -> Result<bool, Terminated> {
    let arena = realm(scope, cid);
    let cancelled = arena.realm_state_mut(cid).is_some_and(|s| s.sheet_fetches.cancelled.remove(&el));
    processed_now(arena, cid, el);
    let request = request_of(arena, el);
    request.cancelled |= cancelled;
    if cancelled || request.refused == Some(true) {
        return Ok(false);
    }
    let Some(flight) = arena.realm_state_mut(cid).and_then(|s| s.sheet_fetches.flights.remove(&el)) else { return Ok(true) };
    let took = arena.event_loop.now() - flight.began;
    request_of(arena, el).took = took;
    if let Some(s) = arena.realm_state_mut(cid) {
        s.sheet_fetches.drop_landed(flight.due_at);
    }
    let slot = match flight.lands {
        LinkLands::Slot(slot) => slot,
        LinkLands::Preload(response) => {
            request_of(realm(scope, cid), el).preload = Some((flight.request, response, flight.due_at));
            return Ok(true);
        }
    };
    let id = v8::Integer::new_from_unsigned(scope, slot).into();
    if let Some(answer) = call(scope, host, crate::subresource_obtain::H_SCRIPT_TAKE, &[id])? {
        let answer = v8::Local::new(scope, answer);
        keep_answer(scope, cid, el, url, plan, answer);
    }
    Ok(true)
}
// …and how long it took, which its load files its entry by (`SheetRequest::took`): once.
pub(crate) fn flight_took(arena: &mut crate::dom::RealmArena, el: NodeId) -> f64 {
    std::mem::take(&mut request_of(arena, el).took)
}
// …what answered the fetch, kept for the sheet its owner obtains: an answer of the asset cache's shape alone.
fn keep_answer(scope: &mut v8::PinScope<'_, '_>, cid: i32, el: NodeId, url: &str, plan: u32, answer: v8::Local<'_, v8::Value>) {
    if !answer.is_array() {
        return;
    }
    let answer = v8::Global::new(scope, answer);
    request_of(realm(scope, cid), el).answered = Some((format!("{} {url}", plan & PLAN_REQUEST), answer));
}
// The sheet owners whose fetches realm `cid`'s document's abort cancels (HTML "abort a document": "cancel any instances
// of the fetch algorithm") — a `<link>`'s own, a `<style>`'s or a `<link>`'s `@import`s — their slots let go of: each a
// network error, its load task to run at once (link_loads.rs `sheetLoadsAbort`).
pub(crate) fn fetches_abort(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>) -> Result<Vec<NodeId>, Terminated> {
    let clock = realm(scope, cid).event_loop.now();
    let Some(state) = realm(scope, cid).realm_state_mut(cid) else { return Ok(Vec::new()) };
    let fetches = &mut state.sheet_fetches;
    let mut owners: Vec<NodeId> = fetches.flights.keys().copied().collect();
    let flights: Vec<(NodeId, LinkFlight)> = fetches.flights.drain().collect();
    let mut slots: Vec<u32> = flights.iter().filter_map(|(_, flight)| flight.slot()).collect();
    // (…and the owners whose `@import` tree has a fetch under way: their load tasks' to fire `error`, rv-sh-probe
    // `q16_stop_style_import`, Firefox `stopped serr lerr`)
    owners.extend(fetches.trees.iter().filter(|(_, t)| t.under_way.iter().any(|i| i.key.as_ref().is_some_and(|k| fetches.import_flights.contains_key(k)))).map(|(&el, _)| el));
    let mut imports: Vec<(String, ImportFlight)> = fetches.import_flights.drain().collect();
    imports.sort_by(|(a, x), (b, y)| x.began.total_cmp(&y.began).then_with(|| x.slot.cmp(&y.slot)).then_with(|| a.cmp(b)));
    slots.extend(imports.iter().filter_map(|(_, flight)| flight.slot));
    fetches.preloaded.clear();
    fetches.cancelled.extend(owners.iter().copied());
    for id in slots {
        let id = v8::Integer::new_from_unsigned(scope, id).into();
        call(scope, host, crate::subresource_obtain::H_SCRIPT_FORGET, &[id])?;
    }
    // (…each one's entry a network error's: Chrome 159 and Firefox 162 — none of a preload's, which is its own link's)
    let links = flights.into_iter().filter(|(_, flight)| flight.slot().is_some()).map(|(el, flight)| (Some(el), flight.request, flight.began));
    for (el, request, began) in links.chain(imports.into_iter().filter(|(_, flight)| flight.slot.is_some()).map(|(request, flight)| (None, request, flight.began))) {
        flight_cancelled(scope, cid, host, el, &request, clock - began)?;
    }
    // (…in tree order, the order their errors come in)
    let arena = realm(scope, cid);
    owners.sort_by(|&a, &b| arena.tree_order(a, b).unwrap_or(std::cmp::Ordering::Equal));
    owners.dedup();
    Ok(owners)
}
// The fetch of its sheet the `<link>` `el` had under way in another document than realm `cid`'s, which it was moved here out of,
// cancelled as this document's begins — its entry there a network error's (Chrome 159, which makes a request for each, as HTML
// does; Firefox 162 goes on with the first) — in the realms answered, whose load task of it
// is to do nothing.
pub(crate) fn fetches_elsewhere_cancel(scope: &mut v8::PinScope<'_, '_>, cid: i32, el: NodeId) -> Result<Vec<i32>, Terminated> {
    let arena = realm(scope, cid);
    let under_way = |arena: &crate::dom::RealmArena, other: i32| arena.realm_state(other).is_some_and(|s| s.sheet_fetches.flights.contains_key(&el));
    let mut elsewhere = arena.realm_ids();
    elsewhere.retain(|&other| other != cid && under_way(arena, other));
    for &other in &elsewhere {
        let arena = realm(scope, cid);
        let clock = arena.event_loop.now();
        let Some(flight) = arena.realm_state_mut(other).and_then(|s| s.sheet_fetches.flights.remove(&el)) else { continue };
        let Some(id) = flight.slot() else { continue };
        let Some(context) = crate::dom::dom(scope).realm_contexts.get(&other).cloned() else { continue };
        let context = v8::Local::new(scope, context);
        let scope = &mut v8::ContextScope::new(scope, context);
        let Some(host) = crate::dom::call_host_step(scope, "obtainHost", &[]).and_then(|h| v8::Local::<v8::Function>::try_from(h).ok()) else { continue };
        let id = v8::Integer::new_from_unsigned(scope, id).into();
        call(scope, host, crate::subresource_obtain::H_SCRIPT_FORGET, &[id])?;
        flight_cancelled(scope, other, host, Some(el), &flight.request, clock - flight.began)?;
    }
    Ok(elsewhere)
}
// The entry of a cancelled fetch of `request` — the `<link>` `el`'s, none an `@import`'s — `took` ms after it began.
fn flight_cancelled(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, el: Option<NodeId>, request: &str, took: f64) -> Result<(), Terminated> {
    let Some((plan, url)) = request.split_once(' ') else { return Ok(()) };
    crate::subresource_obtain::sheet_cancelled(scope, cid, host, el, (url.to_owned(), plan.parse().unwrap_or(0)), took)?;
    // (…its next of the same URL an entry of its own: `landing_dropped`)
    if let Some(el) = el {
        realm(scope, cid).link_timings.remove(&el);
    }
    Ok(())
}
// …and one a later fetch of the link's superseded (its `href` changed), or that came in as the link had none: let go of.
pub(crate) fn forget_flight(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, el: NodeId) -> Result<(), Terminated> {
    let Some(state) = realm(scope, cid).realm_state_mut(cid) else { return Ok(()) };
    state.sheet_fetches.cancelled.remove(&el);
    let Some(LinkFlight { lands: LinkLands::Slot(id), .. }) = state.sheet_fetches.flights.remove(&el) else { return Ok(()) };
    let id = v8::Integer::new_from_unsigned(scope, id).into();
    call(scope, host, crate::subresource_obtain::H_SCRIPT_FORGET, &[id]).map(drop)
}

// A sheet as a response of it makes it: its text — None where it failed (none, none to use, or one that is no style
// sheet: a status not ok, a type not text/css outside quirks mode), which makes an empty sheet (sheet_feed.rs
// `fetched_sheet`, `hand_over`) — whether it is CORS-same-origin, which makes the sheet origin-clean (CSSOM; HTML's link "process the
// linked resource": a response of type `basic` or `cors`, an HTTP error's too, none of another origin nor a network
// error), its location (the URL its response came from — a redirect's last, a worker's answer's — `url` for a
// scheme's), its `Referrer-Policy`, the host's facts of the response (`meta`) and the worker's answer (`answer`), its
// request's time with that worker (`leg`), and whether the network answered.
pub(crate) struct Sheet {
    pub(crate) text: Option<String>,
    pub(crate) clean: bool,
    pub(crate) location: String,
    policy: Option<String>,
    meta: Option<v8::Global<v8::Value>>,
    answer: Option<v8::Global<v8::Value>>,
    leg: Option<WorkerLeg>,
    network: bool,
}
impl Sheet {
    fn none(url: &str) -> Sheet {
        Sheet { text: None, clean: false, location: url.to_owned(), policy: None, meta: None, answer: None, leg: None, network: false }
    }
    // …of `verdict` on a response whose text is `text`.
    fn of_verdict(verdict: u32, text: Option<String>, location: String) -> Sheet {
        let text = text.filter(|_| verdict & V_OK != 0);
        Sheet { text, clean: verdict & (V_FETCHED | V_CROSS_ORIGIN) == V_FETCHED, location, policy: None, meta: None, answer: None, leg: None, network: false }
    }
}

fn text_value<'s>(scope: &mut v8::PinScope<'s, '_>, s: &str) -> v8::Local<'s, v8::Value> {
    v8::String::new(scope, s).map_or_else(|| v8::undefined(scope).into(), Into::into)
}
fn member<'s>(scope: &mut v8::PinScope<'s, '_>, obj: v8::Local<'_, v8::Object>, k: &str) -> Option<v8::Local<'s, v8::Value>> {
    let k = v8::String::new(scope, k)?;
    obj.get(scope, k.into()).filter(|v| !v.is_null_or_undefined())
}
fn string_member(scope: &mut v8::PinScope<'_, '_>, obj: Option<v8::Local<'_, v8::Object>>, k: &str) -> Option<String> {
    obj.and_then(|o| member(scope, o, k)).map(|v| v.to_rust_string_lossy(scope))
}
// …a body's bytes: a view's, or a text's UTF-8.
fn bytes_of(scope: &mut v8::PinScope<'_, '_>, v: Option<v8::Local<'_, v8::Value>>) -> Option<Vec<u8>> {
    let v = v?;
    if v.is_string() {
        return Some(v.to_rust_string_lossy(scope).into_bytes());
    }
    crate::subresource_obtain::view_bytes(scope, v)
}
// …a response object's header `name` (its `headers`, a plain object).
fn header(scope: &mut v8::PinScope<'_, '_>, obj: Option<v8::Local<'_, v8::Object>>, name: &str) -> Option<String> {
    let headers = obj.and_then(|o| member(scope, o, "headers")).and_then(|h| v8::Local::<v8::Object>::try_from(h).ok())?;
    crate::fetch_rules::response_header(scope, headers, name)
}

// The owner `id`'s request of the sheet it obtains now, made where it has none of its sheet's count.
pub(crate) fn request_of(arena: &mut crate::dom::RealmArena, id: NodeId) -> &mut SheetRequest {
    let (sheet_gen, integrity) = arena.get(id).map_or((0, String::new()), |n| (n.sheet_gen, n.plain_attr("integrity").unwrap_or("").to_owned()));
    if arena.sheet_requests.get(&id).is_none_or(|r| r.sheet_gen != sheet_gen) {
        arena.sheet_requests.insert(id, SheetRequest { sheet_gen, integrity, ..Default::default() });
    }
    arena.sheet_requests.get_mut(&id).expect("just made")
}

// Whether a `<link>` or an `<?xml-stylesheet?>` makes a sheet of `url` even where its fetch fails: one of a scheme Fetch
// knows, or a `javascript:` URL (Chrome makes one of any URL, Firefox none of another scheme).
pub(crate) fn makes_sheet(url: &str) -> bool {
    ada_url::Url::parse(url, None).is_ok_and(|u| matches!(u.protocol(), "http:" | "https:" | "data:" | "blob:" | "about:" | "file:" | "javascript:"))
}

// Whether the CSP list of its document refuses the sheet the owner `id` obtains now — a `<style>`'s block (`url` none:
// HTML "update a style block", step 4), or its request for `url` (Fetch "main fetch") — asked once per sheet, as its
// block is updated or its request made, whichever of its readers comes first: a policy added later governs none of what
// came before it.
pub(crate) fn sheet_refused(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, url: Option<&str>) -> bool {
    if let Some(refused) = request_of(realm(scope, cid), id).refused {
        return refused;
    }
    let refused = match url {
        Some(url) => crate::csp::request_blocked(scope, cid, url, destination_bits("style"), Some(id)),
        None => {
            let blocked = realm(scope, cid).csp_style_block_blocked(id);
            crate::csp::flush_of(scope, id);
            blocked
        }
    };
    let request = request_of(realm(scope, cid), id);
    request.refused = Some(refused);
    request.made_none |= refused;
    refused
}

// What the realm's sheets are judged and decoded in: its document (its mode a quirks one's), and the encoding it is in.
struct Env {
    doc: Option<NodeId>,
    charset: String,
}
fn env(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>) -> Result<Env, Terminated> {
    let doc = call(scope, host, H_DOCUMENT, &[])?.and_then(|d| v8::Local::new(scope, d).integer_value(scope)).and_then(NodeId::from_i64);
    let charset = crate::subresource_obtain::document_charset(scope, doc);
    Ok(Env { doc, charset })
}

// The verdict on a sheet's response (`judge`, J_SHEET) from `source` — `body` its bytes, hashed where its owner's request
// has integrity metadata — kept per source for the sheet its owner obtains, which it makes none of where that metadata is
// what refuses it.
fn judge_sheet(scope: &mut v8::PinScope<'_, '_>, cid: i32, env: &Env, owner: Option<Owner>, facts: &Facts, source: u32, body: &dyn Fn() -> Vec<u8>) -> u32 {
    let quirks = realm(scope, cid).document_mode(env.doc).0;
    let verdict = |integrity: &str| {
        let bytes = if integrity.is_empty() { Vec::new() } else { body() };
        let consumer = Consumer { kind: J_SHEET, obtains: 0, module_destination: "", preload_destination: "", integrity, body: &bytes, mode: "no-cors", quirks };
        judge(&consumer, source, facts)
    };
    let Some(owner) = owner else { return verdict("") };
    let request = request_of(realm(scope, cid), owner.id);
    if request.integrity.is_empty() {
        return verdict("");
    }
    if let Some(&v) = request.verdicts.get(&source) {
        return v;
    }
    let integrity = request.integrity.clone();
    let v = verdict(&integrity);
    let refused = v & V_OK == 0 && verdict("") & V_OK != 0;
    let request = request_of(realm(scope, cid), owner.id);
    request.verdicts.insert(source, v);
    request.made_none |= refused;
    v
}

// CSS Syntax "decode" of a sheet's bytes (text_codec.rs `stylesheet_encoding`): by its Content-Type's charset, an opening
// `@charset`, its environment's encoding — its owner's `charset`, else the importing sheet's or its document's — else
// UTF-8, a BOM's over all; the encoding it decoded with kept by `url`.
fn decode(scope: &mut v8::PinScope<'_, '_>, cid: i32, env: &Env, url: &str, bytes: &[u8], content_type: &str, owner: Option<Owner>, environment: Option<&str>) -> String {
    let charset = owner.and_then(|o| realm(scope, cid).get(o.id).and_then(|n| n.plain_attr("charset")).map(str::to_owned)).unwrap_or_default();
    let (text, encoding) = crate::text_codec::decode_stylesheet(bytes, content_type, &charset, environment.unwrap_or(&env.charset));
    if let Some(s) = realm(scope, cid).realm_state_mut(cid) {
        s.sheet_fetches.encodings.insert(url.to_owned(), encoding);
    }
    text
}

// The sheet at `url`: `owner` its `<link>`, whose request it is — none for an `@import`'s, an `<?xml-stylesheet?>`'s;
// `environment` the encoding of the sheet importing it, `referrer` that sheet's location. Its referrer policy noted at
// its location, which the requests it is responsible for are made under (url_ops.rs `note_sheet_policy`).
pub(crate) fn fetch(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, owner: Option<Owner>, url: &str, environment: Option<&str>, referrer: Option<&str>) -> Result<Sheet, Terminated> {
    let sheet = style_sheet(scope, cid, host, owner, url, environment, referrer)?;
    let arena = realm(scope, cid);
    arena.note_sheet_policy(&sheet.location, sheet.policy.as_deref());
    if let Some(state) = arena.realm_state_mut(cid).filter(|_| sheet.text.is_some()) {
        let unclean = &mut state.sheet_fetches.unclean;
        if sheet.clean {
            unclean.remove(&sheet.location);
        } else {
            unclean.insert(sheet.location.clone());
        }
    }
    Ok(sheet)
}
// Whether the page may see that the sheet at `location` fetched what it names: its origin-clean flag is set (CSS Values
// 4 "fetch a style resource": "If sheet's origin-clean flag is set, set req's initiator type to "css"" — a request of
// none files no entry: another origin's no-cors sheet says nothing of what is in it). The document's own, None, always
// is.
pub(crate) fn tells_of_fetches(arena: &crate::dom::RealmArena, cid: i32, location: Option<&str>) -> bool {
    location.is_none_or(|at| arena.realm_state(cid).is_none_or(|s| !s.sheet_fetches.unclean.contains(at)))
}
fn style_sheet(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, owner: Option<Owner>, url: &str, environment: Option<&str>, referrer: Option<&str>) -> Result<Sheet, Terminated> {
    use crate::fetch_rules::{fetch_route, ROUTE_BLOB, ROUTE_DATA};
    let env = env(scope, host)?;
    match fetch_route(url, 0, "") {
        ROUTE_DATA => return Ok(Sheet { text: data_sheet_text(scope, cid, &env, url, owner, environment), clean: true, ..Sheet::none(url) }),
        ROUTE_BLOB => {
            let text = blob_sheet_text(scope, cid, host, &env, url, owner, environment)?;
            return Ok(Sheet { clean: text.is_some(), text: text.flatten(), ..Sheet::none(url) });
        }
        _ => {}
    }
    if owner.is_some_and(|o| request_of(realm(scope, cid), o.id).cancelled) {
        return Ok(Sheet::none(url));
    }
    if let Some(sheet) = preloaded_sheet(scope, cid, host, &env, url, owner, environment, referrer)? {
        return Ok(sheet);
    }
    let (sheet, leg) = worker_sheet(scope, cid, host, &env, url, owner, referrer)?;
    if let Some(sheet) = sheet {
        return Ok(sheet);
    }
    Ok(Sheet { network: true, leg, ..network_sheet(scope, cid, host, &env, url, owner, environment, referrer)? })
}

// The plan of a sheet's request: its owner's (its `crossorigin`, its `referrerpolicy`), else the importing sheet's policy.
fn sheet_plan(scope: &mut v8::PinScope<'_, '_>, cid: i32, owner: Option<Owner>, referrer: Option<&str>) -> u32 {
    plan_in(realm(scope, cid), J_SHEET, owner.map(|o| o.id), owner.and_then(|o| o.doc), referrer)
}

// …a `data:` URL's: its body where its MIME type is `text/css` — none where it fails its owner's integrity (a network
// error) — decoded.
fn data_sheet_text(scope: &mut v8::PinScope<'_, '_>, cid: i32, env: &Env, url: &str, owner: Option<Owner>, environment: Option<&str>) -> Option<String> {
    let (mime, body) = crate::data_url::process(url)?;
    if crate::mime::parse(&mime).is_none_or(|m| m.essence != "text/css") {
        return None;
    }
    if owner.is_some() {
        let facts = Facts { response_type: "default".to_owned(), content_type: mime.clone(), ..Default::default() };
        if judge_sheet(scope, cid, env, owner, &facts, SRC_SCHEME, &|| body.clone()) == 0 {
            return None;
        }
    }
    Some(decode(scope, cid, env, url, &body, &mime, owner, environment))
}

// …a `blob:` URL's: its blob's bytes, as their type makes them a sheet (`judge`), decoded — None within where it does not,
// None for no blob at all, a network error — once per URL, `charset` and
// integrity for its owner, per URL and environment for an `@import`.
#[allow(clippy::too_many_arguments)]
fn blob_sheet_text(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, env: &Env, url: &str, owner: Option<Owner>, environment: Option<&str>) -> Result<Option<Option<String>>, Terminated> {
    let key = match owner {
        Some(o) => {
            let charset = realm(scope, cid).get(o.id).and_then(|n| n.plain_attr("charset")).unwrap_or("").to_owned();
            let integrity = request_of(realm(scope, cid), o.id).integrity.clone();
            format!("{url}\0{charset}\0{integrity}")
        }
        None => format!("{url}\0{}\0", environment.unwrap_or("")),
    };
    let known = match owner {
        Some(o) => request_of(realm(scope, cid), o.id).blob_texts.get(&key).cloned(),
        None => realm(scope, cid).realm_state_mut(cid).and_then(|s| s.sheet_fetches.blob_texts.get(&key).cloned()),
    };
    if let Some(text) = known {
        return Ok(Some(text));
    }
    let Some((bytes, content_type)) = crate::subresource_obtain::scheme_response(scope, host, url)? else { return Ok(None) };
    let facts = crate::subresource_obtain::scheme_facts(content_type.clone());
    let verdict = judge_sheet(scope, cid, env, owner, &facts, SRC_SCHEME, &|| bytes.clone());
    let text = (verdict & V_OK != 0).then(|| decode(scope, cid, env, url, &bytes, &content_type, owner, environment));
    match owner {
        Some(o) => {
            request_of(realm(scope, cid), o.id).blob_texts.insert(key, text.clone());
        }
        None => {
            if let Some(s) = realm(scope, cid).realm_state_mut(cid) {
                s.sheet_fetches.blob_texts.insert(key, text.clone());
            }
        }
    }
    Ok(Some(text))
}

// …the preload its request takes (Fetch "fetch": "consume a preloaded resource") — its owner's taken once for the sheet
// it obtains, so its every reader has the one response — judged and decoded as the network's is: None where none
// matched.
#[allow(clippy::too_many_arguments)]
fn preloaded_sheet(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, env: &Env, url: &str, owner: Option<Owner>, environment: Option<&str>, referrer: Option<&str>) -> Result<Option<Sheet>, Terminated> {
    let Some(response) = sheet_preload(scope, cid, host, env, url, owner, referrer)? else { return Ok(None) };
    let Some(resp) = response else {
        // (…a preload's network error: no sheet, as the text has it for any — Chrome none, Firefox an empty one)
        if let Some(owner) = owner {
            request_of(realm(scope, cid), owner.id).made_none = true;
        }
        return Ok(Some(Sheet::none(url)));
    };
    let (facts, body) = (resp.facts(), resp.body(scope));
    let verdict = judge_sheet(scope, cid, env, owner, &facts, SRC_NETWORK, &|| body.to_vec());
    let text = (verdict & V_OK != 0).then(|| decode(scope, cid, env, url, &body, resp.header("content-type").unwrap_or(""), owner, environment));
    let location = if resp.url().is_empty() { url.to_owned() } else { resp.url().to_owned() };
    let mut sheet = Sheet::of_verdict(verdict, text, location);
    sheet.policy = resp.header("referrer-policy").map(str::to_owned);
    Ok(Some(sheet))
}
// …the response itself: Some(None) for a network error, None where none matched.
fn sheet_preload(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, env: &Env, url: &str, owner: Option<Owner>, referrer: Option<&str>) -> Result<Option<Option<Rc<crate::preload_map::Response>>>, Terminated> {
    let plan = sheet_plan(scope, cid, owner, referrer);
    let Some(owner) = owner else {
        // (…the one its import joined, landed now: `begin_import`)
        let key = format!("{} {url}", plan & PLAN_REQUEST);
        if let Some(fetches) = realm(scope, cid).realm_state_mut(cid).map(|s| &mut s.sheet_fetches) {
            if let Some(taken) = fetches.preloaded.get(&key).cloned() {
                fetches.drop_landed(taken.due_at);
                return Ok(Some(taken.response));
            }
        }
        let Some(doc) = env.doc else { return Ok(None) };
        return Ok(take_preload(scope, cid, host, (doc, url, plan), "")?.map(|taken| taken.response));
    };
    owner_preload(scope, cid, host, owner, url, plan)
}
// …an owner's, taken once for the sheet it obtains (by its request, `plan`) — kept where one matched.
pub(crate) fn owner_preload(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, owner: Owner, url: &str, plan: u32) -> Result<Option<Option<Rc<crate::preload_map::Response>>>, Terminated> {
    let key = format!("{} {url}", plan & PLAN_REQUEST);
    let request = request_of(realm(scope, cid), owner.id);
    if let Some((k, resp, _)) = &request.preload {
        if *k == key {
            return Ok(Some(resp.clone()));
        }
    }
    let integrity = request.integrity.clone();
    let Some(doc) = owner.doc else { return Ok(None) };
    let Some(taken) = take_preload(scope, cid, host, (doc, url, plan), &integrity)? else { return Ok(None) };
    request_of(realm(scope, cid), owner.id).preload = Some((key, taken.response.clone(), taken.due_at));
    Ok(Some(taken.response))
}
// …the preload itself, consumed for a request of `doc` — or the one another of its sheets took, still to land, for one of no
// `integrity` metadata of its own (`RealmSheets::preloaded`).
fn take_preload(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, (doc, url, plan): (NodeId, &str, u32), integrity: &str) -> Result<Option<Preloaded>, Terminated> {
    let key = format!("{} {url}", plan & PLAN_REQUEST);
    let clock = realm(scope, cid).event_loop.now();
    if let Some(fetches) = realm(scope, cid).realm_state_mut(cid).map(|s| &mut s.sheet_fetches) {
        fetches.drop_landed(clock);
        if let Some(taken) = fetches.preloaded.get(&key).filter(|_| integrity.is_empty()) {
            return Ok(Some(taken.clone()));
        }
    }
    let Some(taken) = crate::preload_map::consume(scope, cid, (doc, url, "style", plan), integrity, host)? else { return Ok(None) };
    // (…its fetch, run only now, may have taken time of the clock)
    let due_at = realm(scope, cid).event_loop.now() + taken.wait;
    let taken = Preloaded { response: taken.response.map(Rc::new), due_at };
    if let Some(s) = realm(scope, cid).realm_state_mut(cid).filter(|_| due_at > clock) {
        s.sheet_fetches.preloaded.insert(key, taken.clone());
    }
    Ok(Some(taken))
}

// …a controlling service worker's answer — its sheet at the URL of the response it answered with, its text as it
// answered it — None where none controls the document, or none answered — and its request's time with the worker.
fn worker_sheet(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, env: &Env, url: &str, owner: Option<Owner>, referrer: Option<&str>) -> Result<(Option<Sheet>, Option<WorkerLeg>), Terminated> {
    let plan = sheet_plan(scope, cid, owner, referrer);
    let integrity = owner.map(|o| request_of(realm(scope, cid), o.id).integrity.clone()).unwrap_or_default();
    let (answer, leg) = worker_answer(scope, cid, host, url, plan, &integrity, referrer, owner, false)?;
    let Some(answer) = answer else { return Ok((None, leg)) };
    let local = v8::Local::new(scope, &answer);
    let obj = v8::Local::<v8::Object>::try_from(local).ok();
    let body = string_member(scope, obj, "body");
    let raw = obj.and_then(|o| member(scope, o, "body_bytes").or_else(|| member(scope, o, "body")));
    let bytes = bytes_of(scope, raw).unwrap_or_default();
    let facts = facts_of(scope, obj, J_SHEET, SRC_SW_SYNC);
    let no_body = if body.is_none() { S_NO_BODY } else { 0 };
    let verdict = judge_sheet(scope, cid, env, owner, &facts, SRC_SW_SYNC | no_body, &|| bytes.clone());
    let location = string_member(scope, obj, "url").filter(|u| !u.is_empty()).unwrap_or_else(|| url.to_owned());
    let mut sheet = Sheet::of_verdict(verdict, body, location);
    sheet.policy = string_member(scope, obj, "referrerPolicy");
    (sheet.answer, sheet.leg) = (Some(answer), leg);
    Ok((Some(sheet), leg))
}
// …the answer itself, asked once per request: for the sheet its owner obtains, or (an `@import`'s, a CSS module script's)
// per controller, integrity and referrer in the realm — none asked of an uncontrolled document (a claim since may make it
// controlled: none kept then) — with its request's time with the worker (none answered: it let the request through).
// Its body its text `body`, or its bytes `bytes` where `binary`.
type WorkerAnswer = (Option<v8::Global<v8::Value>>, Option<WorkerLeg>);
#[allow(clippy::too_many_arguments)]
pub(crate) fn worker_answer(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, url: &str, plan: u32, integrity: &str, referrer: Option<&str>, owner: Option<Owner>, binary: bool) -> Result<WorkerAnswer, Terminated> {
    let ctrl = call(scope, host, H_CONTROLLER, &[])?.and_then(|c| v8::Local::new(scope, c).uint32_value(scope)).unwrap_or(0);
    if ctrl == 0 {
        return Ok((None, None));
    }
    let key = match owner {
        Some(_) => format!("{} {url}", plan & PLAN_REQUEST),
        None => format!("{ctrl} {} {binary} {integrity} {} {url}", plan & PLAN_REQUEST, referrer.unwrap_or("")),
    };
    let known = match owner {
        Some(o) => request_of(realm(scope, cid), o.id).answers.get(&key).cloned(),
        None => realm(scope, cid).realm_state_mut(cid).and_then(|s| s.sheet_fetches.answers.get(&key).cloned()),
    };
    if let Some(answer) = known {
        return Ok(answer);
    }
    let r = match referrer {
        Some(r) => text_value(scope, r),
        None => v8::null(scope).into(),
    };
    let args = [text_value(scope, url), v8::Integer::new_from_unsigned(scope, plan).into(), r, v8::undefined(scope).into(), v8::Boolean::new(scope, binary).into(), text_value(scope, integrity)];
    let answer = crate::subresource_obtain::sw_answer(scope, host, crate::subresource_obtain::H_SW_ANSWER, &args)?;
    match owner {
        Some(o) => {
            request_of(realm(scope, cid), o.id).answers.insert(key, answer.clone());
        }
        None => {
            if let Some(s) = realm(scope, cid).realm_state_mut(cid) {
                s.sheet_fetches.answers.insert(key, answer.clone());
            }
        }
    }
    Ok(answer)
}

// …the network's, through the asset cache (its body, its facts, its bytes where they are not its text's UTF-8),
// judged on the facts of the response it got — a body the host kept no facts for a response all the same — decoded;
// its location the URL its response came from, which the encoding it decoded in is kept by too.
#[allow(clippy::too_many_arguments)]
fn network_sheet(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, env: &Env, url: &str, owner: Option<Owner>, environment: Option<&str>, referrer: Option<&str>) -> Result<Sheet, Terminated> {
    let plan = sheet_plan(scope, cid, owner, referrer);
    let Some(response) = asset(scope, cid, host, url, plan, owner, referrer)? else { return Ok(Sheet::none(url)) };
    let local = v8::Local::new(scope, &response);
    let Ok(array) = v8::Local::<v8::Array>::try_from(local) else { return Ok(Sheet::none(url)) };
    let mut at = [None; 3];
    for (k, slot) in at.iter_mut().enumerate() {
        *slot = array.get_index(scope, k as u32).filter(|v| !v.is_null_or_undefined());
    }
    let [body, meta, bytes] = at;
    let facts_obj = meta.and_then(|m| v8::Local::<v8::Object>::try_from(m).ok());
    let facts = facts_of(scope, facts_obj, J_SHEET, SRC_ASSET);
    let raw = bytes_of(scope, bytes.or(body)).unwrap_or_default();
    let no_body = if body.is_none() { S_NO_BODY } else { 0 };
    let verdict = judge_sheet(scope, cid, env, owner, &facts, SRC_ASSET | no_body, &|| raw.clone());
    let body_text = body.map(|b| b.to_rust_string_lossy(scope));
    let location = string_member(scope, facts_obj, "url").filter(|u| !u.is_empty()).unwrap_or_else(|| url.to_owned());
    let mut sheet = Sheet::of_verdict(verdict, body_text, location.clone());
    if sheet.text.is_some() {
        let content_type = header(scope, facts_obj, "content-type").unwrap_or_default();
        sheet.text = Some(decode(scope, cid, env, url, &raw, &content_type, owner, environment));
    }
    if location != url {
        if let Some(s) = realm(scope, cid).realm_state_mut(cid) {
            if let Some(&e) = s.sheet_fetches.encodings.get(url) {
                s.sheet_fetches.encodings.insert(location, e);
            }
        }
    }
    sheet.policy = header(scope, facts_obj, "referrer-policy");
    sheet.meta = facts_obj.map(|m| v8::Global::new(scope, v8::Local::<v8::Value>::from(m)));
    Ok(sheet)
}
// …the asset cache's response itself — an owner's fetch made once for the sheet it obtains where it failed (the cache
// keeps none: the readers of one sheet's fetch share its failure), an `@import`'s the answer its flight brought
// (`import_answers`) — none where there is no cache.
pub(crate) fn asset(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, url: &str, plan: u32, owner: Option<Owner>, referrer: Option<&str>) -> Result<Option<v8::Global<v8::Value>>, Terminated> {
    let key = format!("{} {url}", plan & PLAN_REQUEST);
    if owner.is_none() {
        if let Some(fetches) = realm(scope, cid).realm_state_mut(cid).map(|s| &mut s.sheet_fetches) {
            if let Some(answer) = fetches.import_answers.get(&key).cloned() {
                fetches.drop_unjoined();
                return Ok(Some(answer));
            }
        }
    }
    if let Some(o) = owner {
        let request = request_of(realm(scope, cid), o.id);
        if let Some((k, answered)) = &request.answered {
            if *k == key {
                return Ok(Some(answered.clone()));
            }
        }
        if let Some((k, failed)) = &request.failed {
            if *k == key {
                return Ok(failed.clone());
            }
        }
    }
    let client = match owner.and_then(|o| realm(scope, cid).get(o.id).map(|n| n.realm)) {
        Some(c) => v8::Integer::new(scope, c).into(),
        None => v8::undefined(scope).into(),
    };
    let r = match referrer {
        Some(r) => text_value(scope, r),
        None => v8::null(scope).into(),
    };
    // (…a fetch of it under way joined for its answer, none of what is left of its server's time waited out: that is its
    // owner's load's to wait for, never the cascade's, which a sleep run on the event loop would let any task in under —
    // Chrome and Firefox `inl dcl a.js-ran t50 st load`, rv-r13-probe `s5_stylemedia`)
    let (since, waits) = (v8::undefined(scope).into(), v8::Boolean::new(scope, false).into());
    let args = [text_value(scope, url), v8::Integer::new_from_unsigned(scope, plan).into(), r, client, since, waits];
    let response = call(scope, host, H_ASSET, &args)?;
    if let Some(o) = owner {
        let failed = response.as_ref().map(|r| v8::Local::new(scope, r)).and_then(|r| v8::Local::<v8::Array>::try_from(r).ok()).is_none_or(|a| a.get_index(scope, 0).is_none_or(|b| b.is_null_or_undefined()));
        let request = request_of(realm(scope, cid), o.id);
        match (failed, &response) {
            (true, _) => request.failed = Some((key, response.clone())),
            // (…kept for its other readers: its load, the fetch its connection would begin — one the cascade made first)
            (false, Some(answer)) => request.answered = Some((key, answer.clone())),
            _ => {}
        }
    }
    Ok(response)
}

// The integrity metadata of the owner `id`'s request of the sheet it obtains now (a `<link>`'s load takes it too).
pub(crate) fn owner_integrity(arena: &mut crate::dom::RealmArena, id: NodeId) -> String {
    request_of(arena, id).integrity.clone()
}

// A CSS module script's text at `url` (HTML "fetch a single module script", destination `style`, mode `cors`): the sheet
// a declarative shadow root's `shadowrootadoptedstylesheets` adopts — its response's body where it is a CSS module
// script's (`judge`, J_CSS_MODULE: its MIME type `text/css` exactly, quirks mode or not), UTF-8-decoded whatever its
// charset, `@charset` or a UTF-16 BOM says (Encoding's "UTF-8 decode", which removes a UTF-8 BOM alone). A `data:` URL's,
// a `blob:` URL's, a controlling service worker's answer (asked once per URL in the realm, as the module map would:
// `worker_answer`), else the network's through the asset cache — None for none.
pub(crate) fn css_module_text(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, url: &str) -> Result<Option<String>, Terminated> {
    use crate::fetch_rules::{fetch_route, ROUTE_BLOB, ROUTE_DATA};
    let judged = |facts: &Facts, source: u32| judge(&Consumer { mode: "cors", ..Consumer::of(J_CSS_MODULE) }, source, facts) & V_OK != 0;
    let bytes = match fetch_route(url, 0, "") {
        ROUTE_DATA => {
            let Some((mime, body)) = crate::data_url::process(url) else { return Ok(None) };
            judged(&crate::subresource_obtain::scheme_facts(mime), SRC_SCHEME).then_some(body)
        }
        ROUTE_BLOB => {
            let Some((bytes, content_type)) = crate::subresource_obtain::scheme_response(scope, host, url)? else { return Ok(None) };
            judged(&crate::subresource_obtain::scheme_facts(content_type), SRC_SCHEME).then_some(bytes)
        }
        _ => {
            let plan = plan_in(realm(scope, cid), J_CSS_MODULE, None, None, None);
            if let (Some(answer), _) = worker_answer(scope, cid, host, url, plan, "", None, None, true)? {
                let local = v8::Local::new(scope, &answer);
                let obj = v8::Local::<v8::Object>::try_from(local).ok();
                let raw = obj.and_then(|o| member(scope, o, "bytes"));
                let no_body = if raw.is_none() { S_NO_BODY } else { 0 };
                let facts = facts_of(scope, obj, J_CSS_MODULE, SRC_SW_SYNC);
                judged(&facts, SRC_SW_SYNC | no_body).then(|| bytes_of(scope, raw).unwrap_or_default())
            } else {
                let Some(response) = asset(scope, cid, host, url, plan, None, None)? else { return Ok(None) };
                let local = v8::Local::new(scope, &response);
                let Ok(array) = v8::Local::<v8::Array>::try_from(local) else { return Ok(None) };
                let [body, meta, raw] = [0, 1, 2].map(|k| array.get_index(scope, k).filter(|v| !v.is_null_or_undefined()));
                let facts = facts_of(scope, meta.and_then(|m| v8::Local::<v8::Object>::try_from(m).ok()), J_CSS_MODULE, SRC_ASSET);
                let no_body = if body.is_none() { S_NO_BODY } else { 0 };
                // (…its bytes, where the host kept them — none where they are the UTF-8 of its text)
                judged(&facts, SRC_ASSET | no_body).then(|| bytes_of(scope, raw.or(body)).unwrap_or_default())
            }
        }
    };
    Ok(bytes.map(|b| encoding_rs::UTF_8.decode_with_bom_removal(&b).0.into_owned()))
}
// The encoding realm `cid`'s sheet at `url` decoded in (an `@import`'s environment: CSS Cascade 5 §2.2).
pub(crate) fn encoding_of(arena: &mut crate::dom::RealmArena, cid: i32, url: &str) -> Option<&'static str> {
    arena.realm_state_mut(cid).and_then(|s| s.sheet_fetches.encodings.get(url).copied())
}

// The sheets the style engine's `@import`s wait for — `waiting` (url, referrer), each referred by the location of the
// sheet importing it (none its document's: a `<style>`'s, CSS Values 4 "fetch a style resource") — fetched and handed
// over until none is: each request fetched once however many sheets make it, its entry filed (`file_import`), decoded in
// the encoding of the sheet that imports it (CSS Cascade 5 §2.2: `environment` the first ones'), handed to the engine
// (dom.rs `style_import_in`). An import CYCLE would ask for ever, so a chain deeper than any real page nests is answered
// with nothing.
// One that fails is an empty sheet, its rule's `styleSheet`, as a `<link>`'s is (sheet_feed.rs `fetched_sheet`): Chrome and
// Firefox, whatever failed its fetch. (One whose URL doesn't parse is fetched by no one, its sheet made with its rule: sheets.rs
// `Loader`.)
// Each is fetched in parallel (`begin_import`), dated as the sheet importing it came in; one of the sheet `made` of
// `owner`, a `<style>`'s or a `<link>`'s, is handed over as its owner's load task lands it — its rules none before, nor
// its Resource Timing entry — however soon its response came in (`ImportTree`, `imports_land`): Chrome and Firefox,
// rv-sh-probe `q12_link_import_gcs`, `q14_nested_import`. A CSSOM rule's, an `<?xml-stylesheet?>`'s, have no load task:
// theirs at once.
const IMPORT_DEPTH_LIMIT: usize = 16;
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_imports(
    scope: &mut v8::PinScope<'_, '_>,
    cid: i32,
    host: v8::Local<'_, v8::Function>,
    waiting: Vec<(String, Option<String>)>,
    doc: Option<NodeId>,
    environment: Option<String>,
    owner: Option<(NodeId, (u32, u32))>,
) -> Result<(), Terminated> {
    if waiting.is_empty() {
        if let (Some((el, _)), Some(s)) = (owner, realm(scope, cid).realm_state_mut(cid)) {
            s.sheet_fetches.trees.remove(&el);
        }
        return Ok(());
    }
    let arena = realm(scope, cid);
    let quirks = arena.document_mode(doc).0;
    let now_at = crate::script_fetch::began_at(arena, cid, false);
    let mut tree = ImportTree { owner, quirks, under_way: Vec::new(), due_at: now_at, failed: false };
    let imports = waiting.into_iter().map(|(url, referrer)| Import { url, referrer, key: None, env: environment.clone(), depth: 0, since: now_at, refused: false }).collect();
    let Some((el, _)) = owner else {
        return hand_over(scope, cid, host, imports, false, &mut tree);
    };
    hand_over(scope, cid, host, imports, false, &mut tree)?;
    if let Some(s) = realm(scope, cid).realm_state_mut(cid) {
        s.sheet_fetches.trees.insert(el, tree);
    }
    Ok(())
}
// …`imports` fetched and handed over, level by level — or, where the tree is an owner's sheet's (`made`), begun and left
// in `tree`'s `under_way` for its load task: the ones it lands (`landing`) handed over, their own begun and left.
fn hand_over(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, imports: Vec<Import>, landing: bool, tree: &mut ImportTree) -> Result<(), Terminated> {
    type Request = (String, Option<String>);
    let owned = tree.owner.is_some();
    let controlled = call(scope, host, H_CONTROLLER, &[])?.is_some_and(|c| v8::Local::new(scope, c).uint32_value(scope).unwrap_or(0) != 0);
    let mut fetched: HashMap<Request, (String, bool, String, f64)> = HashMap::new();
    let mut pending = imports;
    let mut defer = owned && !landing;
    while !pending.is_empty() {
        let mut next: Vec<Import> = Vec::new();
        for mut import in pending {
            let request = (import.url.clone(), import.referrer.clone());
            if !fetched.contains_key(&request) {
                // (…its policy asked as its fetch begins, not again as it lands; its owner's nonce none of its own: Chrome
                // 159 and Firefox 162)
                import.refused |= (defer || !landing) && crate::csp::request_blocked(scope, cid, &import.url, destination_bits("style"), None);
                let arrives = if import.refused { import.since } else { begin_import(scope, cid, host, &mut import, controlled)? };
                tree.due_at = tree.due_at.max(arrives);
                if defer {
                    tree.under_way.push(import);
                    continue;
                }
                let sheet = if import.refused {
                    Sheet::none(&import.url)
                } else {
                    let started = now(scope, host)? - (realm(scope, cid).event_loop.now() - import.since);
                    let sheet = fetch(scope, cid, host, None, &import.url, import.env.as_deref(), import.referrer.as_deref())?;
                    if tells_of_fetches(realm(scope, cid), cid, import.referrer.as_deref()) {
                        file_import(scope, host, tree.owner.map(|(el, _)| el), &import.url, started, &sheet)?;
                    }
                    sheet
                };
                tree.failed |= sheet.text.is_none();
                fetched.insert(request.clone(), (sheet.text.unwrap_or_default(), sheet.clean, sheet.location, arrives));
            }
            let (text, clean, location, arrives) = &fetched[&request];
            let text = Some(text.as_str()).filter(|_| import.depth < IMPORT_DEPTH_LIMIT);
            // (…none further where the engine's hand-over panicked: its exception what the op ends with)
            let mut children = None;
            let (url, referrer) = (&import.url, import.referrer.as_deref());
            crate::dom::style_op(scope, cid, |scope| children = Some(crate::dom::style_import_in(scope, cid, url, referrer, text, tree.quirks, *clean, location)));
            let Some(children) = children else { return Ok(()) };
            let encoding = encoding_of(realm(scope, cid), cid, url).map(str::to_owned).or_else(|| import.env.clone());
            for (url, referrer) in children {
                if !next.iter().any(|i| i.url == url && i.referrer == referrer) {
                    next.push(Import { url, referrer, key: None, env: encoding.clone(), depth: import.depth + 1, since: *arrives, refused: false });
                }
            }
        }
        pending = next;
        defer = owned;
    }
    Ok(())
}
// …an `@import`'s fetch begun in parallel where none of its request is under way — the host's slot, dated as the sheet
// importing it came in — or joined: when its response comes in on the clock. One whose response is in is taken as it is
// (its slot's answer kept for the fetches that then read it: `import_answers`), nothing left of it to wait for — and one
// whose flight another import took asks for nothing, its answer kept for it. None is begun in a document a service worker
// controls (`controlled`), whose answer is asked for as it is handed over (`worker_sheet`), but a preload's joined.
fn begin_import(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, import: &mut Import, controlled: bool) -> Result<f64, Terminated> {
    let clock = realm(scope, cid).event_loop.now();
    if crate::fetch_rules::fetch_route(&import.url, 0, "") != crate::fetch_rules::ROUTE_NETWORK {
        return Ok(clock);
    }
    let plan = sheet_plan(scope, cid, None, import.referrer.as_deref());
    let key = format!("{} {}", plan & PLAN_REQUEST, import.url);
    // (…the preload it took or joined, in as it lands, its sheet's to read: `sheet_preload`)
    if import.key.is_some() {
        if let Some(fetches) = realm(scope, cid).realm_state_mut(cid).map(|s| &mut s.sheet_fetches) {
            if fetches.preloaded.contains_key(&key) {
                fetches.import_flights.remove(&key);
                return Ok(clock);
            }
        }
    }
    let fetches = realm(scope, cid).realm_state(cid).map(|s| &s.sheet_fetches);
    if fetches.is_some_and(|f| f.import_answers.contains_key(&key)) {
        return Ok(clock);
    }
    // (…none of a preload in since, its import let go of before it landed)
    let flight = fetches.and_then(|f| f.import_flights.get(&key)).copied().filter(|flight| flight.slot.is_some() || flight.due_at > clock);
    let ImportFlight { slot: id, began, due_at } = match flight {
        Some(flight) => flight,
        None => match import_preload_due(scope, cid, host, &import.url, plan, &key)? {
            Some(due_at) => ImportFlight { slot: None, began: clock, due_at },
            None if controlled => return Ok(import.since),
            None => match begin_flight(scope, cid, host, None, &import.url, plan, import.referrer.as_deref(), import.since)? {
                Flight::Slot(slot, due) => ImportFlight { slot: Some(slot), began: import.since, due_at: clock + due },
                Flight::Answered(_) | Flight::None => return Ok(clock),
            },
        },
    };
    if due_at > clock {
        if let Some(s) = realm(scope, cid).realm_state_mut(cid) {
            s.sheet_fetches.import_flights.insert(key.clone(), ImportFlight { slot: id, began, due_at });
        }
        import.key = Some(key);
        return Ok(due_at);
    }
    if let Some(s) = realm(scope, cid).realm_state_mut(cid) {
        s.sheet_fetches.import_flights.remove(&key);
    }
    // (…a preload's, kept for the sheets fetched with it: `take_preload`)
    let Some(id) = id else {
        import.key = Some(key);
        return Ok(clock);
    };
    let id = v8::Integer::new_from_unsigned(scope, id).into();
    if let Some(answer) = call(scope, host, crate::subresource_obtain::H_SCRIPT_TAKE, &[id])?.filter(|a| v8::Local::new(scope, a).is_array()) {
        if let Some(s) = realm(scope, cid).realm_state_mut(cid) {
            s.sheet_fetches.import_answers.insert(key.clone(), answer);
        }
        // (…its own import joining it too, where its tree defers the hand-over to its load task)
        import.key = Some(key);
    }
    Ok(clock)
}
// …when the preload of its request `key` is in, taken for it — and for the sheet it makes, `sheet_preload` — none for none.
fn import_preload_due(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, url: &str, plan: u32, key: &str) -> Result<Option<f64>, Terminated> {
    let doc = call(scope, host, H_DOCUMENT, &[])?.and_then(|d| v8::Local::new(scope, d).integer_value(scope)).and_then(NodeId::from_i64);
    let Some(doc) = doc else { return Ok(None) };
    let Some(taken) = take_preload(scope, cid, host, (doc, url, plan), "")? else { return Ok(None) };
    let due_at = taken.due_at;
    if let Some(s) = realm(scope, cid).realm_state_mut(cid) {
        s.sheet_fetches.preloaded.insert(key.to_owned(), taken);
    }
    Ok(Some(due_at))
}
// …an `@import`'s entry filed (performance.js `recordResourceTiming`): one fetch to the page however many rebuilds ask,
// as the memory cache makes it (resource_timing.rs `filed_once`) — none for a sheet no network, service worker or
// scheme's own processor answered (a preload's) — its facts the response's, a worker's answer's, or a body the asset
// cache kept no facts of.
fn file_import(scope: &mut v8::PinScope<'_, '_>, host: v8::Local<'_, v8::Function>, owner: Option<NodeId>, url: &str, started: f64, sheet: &Sheet) -> Result<(), Terminated> {
    use crate::fetch_rules::{fetch_route, ROUTE_BLOB, ROUTE_DATA};
    if !sheet.network && sheet.answer.is_none() && !matches!(fetch_route(url, 0, ""), ROUTE_DATA | ROUTE_BLOB) {
        return Ok(());
    }
    let entry = v8::Object::new(scope);
    let set = |scope: &mut v8::PinScope<'_, '_>, k: &str, v: v8::Local<'_, v8::Value>| {
        let k = text_value(scope, k);
        entry.set(scope, k, v);
    };
    let name = text_value(scope, url);
    set(scope, "name", name);
    let kind = v8::Integer::new_from_unsigned(scope, J_SHEET).into();
    set(scope, "kind", kind);
    if let Some(owner) = owner {
        let owner = v8::Number::new(scope, owner.to_f64()).into();
        set(scope, "owner", owner);
    }
    let start = v8::Number::new(scope, started).into();
    set(scope, "startTime", start);
    let worker = WorkerLeg::value(scope, sheet.leg);
    set(scope, "worker", worker);
    match (&sheet.answer, &sheet.meta) {
        (Some(answer), _) => {
            let answer = v8::Local::new(scope, answer);
            set(scope, "answer", answer);
        },
        (None, Some(meta)) if v8::Local::new(scope, meta).is_object() => {
            let meta = v8::Local::new(scope, meta);
            set(scope, "resp", meta);
        },
        _ => {
            if let Some(text) = &sheet.text {
                let body = text_value(scope, text);
                set(scope, "body", body);
                let status = v8::Integer::new(scope, 200).into();
                set(scope, "status", status);
            }
        },
    }
    call(scope, host, H_FILE, &[entry.into()]).map(drop)
}

// The sheets realm `cid` fetched let go of as its page goes (document_lifecycle.rs `docLoadBegin`) — its owners' go with
// them, a new page's owners new nodes — and the loads of its sheets with them (link_loads.rs `forget`).
pub(crate) fn forget(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    let Some(s) = realm(scope, cid).realm_state_mut(cid) else { return };
    s.sheet_fetches = RealmSheets::default();
    for gid in s.link_loads.forget() {
        crate::module_map::drop_graph(scope, cid, gid, true);
    }
}

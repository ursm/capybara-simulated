// Module scripts (HTML §8.1.4): a document's module map — its entries keyed by (URL, module type), each being fetched, a
// module script, or none (a fetch that failed, which the map forgets: the next asker fetches again) — its import map and
// resolved module set (import_map.rs), and the fetch of a module script graph as "prepare the script element" begins it:
// the graph's entry fetched (or an inline one's source taken), then, as each module comes in, its requests validated
// and resolved all at once (HostLoadImportedModule's first-request check: a specifier that resolves to none, a `type`
// no module type is — a TypeError, the graph's error to rethrow, none of that module's descendants fetched) and the
// descendants it names fetched in parallel, each a script fetch's slot of the host's (browser.rb `module_fetch_start`)
// that lands as far after it began as its server took — the graph's script landing as its last module comes in
// (script_fetch.rs, script_lists.rs: the event loop runs on meanwhile, Chrome and Firefox `t100 x-ran m-ran` for a module
// whose import's server takes 300 ms, csim-bench mod8 `t_graph`, `t_par`).
//
// A module's record is the host's: the host makes what came in (`H_MODULE_TAKE`, `H_MODULE_RECORD`) into a module
// record of the realm's — a JavaScript one compiled, a JSON, CSS or text one a synthetic module of its value — by a
// number the map keeps, with its requests (each specifier and its `type` import attribute, as the record has them), and
// links and evaluates the graph as the script runs (v8_runtime.rb `eval_module_graph`) by the links the map hands it
// (`moduleGraphResult`). An `import()` is the host's to settle as its graph comes in (`moduleImportBegin`), the
// script that made it named by the referring script its record carries (`classic_referring`).

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use rustc_hash::FxHashMap;

use crate::dom::{nid_arg, realm, realm_id, register};
use crate::font_files::Terminated;
use crate::import_map::{self, ImportMap, Resolved};
use crate::subresource_obtain::{call, next_slot, slept_ms, text};

// What the map asks of the host (subresource-host.js):
//   H_MODULE_START (url, plan, referrer, integrity, type, began, id)
//                                     a module's fetch begun at `began`, its request made now, filed as slot `id`: the
//                                     time its server took — null where none began (a URL that resolves to none)
//   H_MODULE_TAKE (id, type, plan, url, integrity, started, initiator, hash check)
//                                     its answer as it lands — its request's URL, module type and integrity metadata
//                                     the entry's, its Resource Timing entry timed from `started` on the page's clock and
//                                     filed as the consumer kind `initiator` — made a record: `[record, requests, base
//                                     URL, script id, plan]` — the
//                                     record's number, its requests `[specifier, type, …]` (`type` its `type` import
//                                     attribute, null for none), the response's URL, the id its code's stack frames name it
//                                     by (none: a synthetic one), its fetch options as its response's referrer policy left
//                                     them — or a parse error `[name, message, filename, lineno]`,
//                                     null for none (a network error, a MIME type no module of its type is, an integrity
//                                     mismatch) — or how many milliseconds later it lands (a controlling worker let it
//                                     through to a server that took time); the record naming the referring script of
//                                     the fetch options `plan` and its base URL (`referring_number`) for the
//                                     `import()`s it makes; its response's hash reported by the check `hash check`
//                                     (csp.rs `csp_hash_check`), null for none
//   H_MODULE_RECORD (source, base URL, type, plan, inline)
//                                     a module script's source the engine has made a record, answered as `H_MODULE_TAKE`
//                                     answers but for the plan: an `inline` one's, or a `data:` or `blob:` URL's text
pub(crate) const H_MODULE_START: u32 = 34;
pub(crate) const H_MODULE_TAKE: u32 = 35;
pub(crate) const H_MODULE_RECORD: u32 = 36;

// A module type (HTML "module type from module request").
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum ModuleType {
    JavaScript = 0,
    Json = 1,
    Css = 2,
    Text = 3,
}
impl ModuleType {
    // …a request's of its `type` attribute (none: a JavaScript one), as "module type allowed" allows it — none for a
    // `type` that names no module type ("javascript-or-wasm" itself is none), nor `css` where the realm has no
    // CSSStyleSheet (a worker's).
    pub(crate) fn of_request(type_attribute: Option<&str>, css: bool) -> Option<ModuleType> {
        match type_attribute {
            None => Some(ModuleType::JavaScript),
            Some("json") => Some(ModuleType::Json),
            Some("css") if css => Some(ModuleType::Css),
            Some("text") => Some(ModuleType::Text),
            Some(_) => None,
        }
    }
    // …a modulepreload's of the module preload destination its `as` names (HTML "fetch a modulepreload module script
    // graph": `json`, `style`, `text`; a script-like one JavaScript).
    fn of_destination(destination: &str) -> ModuleType {
        match destination {
            "json" => ModuleType::Json,
            "style" => ModuleType::Css,
            "text" => ModuleType::Text,
            _ => ModuleType::JavaScript,
        }
    }
    fn destination(self) -> &'static str {
        match self {
            ModuleType::JavaScript => "script",
            ModuleType::Json => "json",
            ModuleType::Css => "style",
            ModuleType::Text => "text",
        }
    }
    fn of_code(code: u32) -> ModuleType {
        match code {
            1 => ModuleType::Json,
            2 => ModuleType::Css,
            3 => ModuleType::Text,
            _ => ModuleType::JavaScript,
        }
    }
}
// Capybara::Simulated::Native.module_destination(type) -> the destination a module of the module type `code` is fetched
// with (HTML "fetch destination from module type").
pub(crate) fn destination(code: u32) -> &'static str {
    ModuleType::of_code(code).destination()
}

// Capybara::Simulated::Native.module_response(body, content_type, type, integrity) -> whether a response of `body` and
// Content-Type `content_type` may be the module script of the module type `type` (`ModuleType`) its request asked for, of
// `integrity` metadata (HTML "fetch a single module script" processResponseConsumeBody): its bytes match the metadata —
// Fetch's main fetch checks whatever answered, the network, a service worker, a `data:` or `blob:` URL's processor; a
// CORS response, never opaque — and its MIME type is its type's (script.rs `module_content`).
pub(crate) fn module_response_for_ruby(body: magnus::RString, content_type: String, ty: u32, integrity: String) -> bool {
    // SAFETY: the bytes are read here, no Ruby code running meanwhile to move or free them.
    module_response(unsafe { body.as_slice() }, &content_type, ty, &integrity)
}
fn module_response(body: &[u8], content_type: &str, ty: u32, integrity: &str) -> bool {
    !crate::integrity::integrity_refuses(body, integrity, false) && crate::script::module_content(content_type, destination(ty))
}

type Key = (String, ModuleType);

// The global's module map, import map and resolved module set (`RealmState::modules`), and the graphs it fetches.
#[derive(Default)]
pub(crate) struct ModuleMap {
    import_map: ImportMap,
    resolved: Vec<Resolved>,
    resolved_set: HashSet<Resolved>,
    entries: HashMap<Key, Entry>,
    graphs: Vec<Graph>,
    next_graph: u32,
    // The referring script each script was compiled with (`ReferringScript`), by the id V8's stack frames name its code by — a
    // classic one's (script.rs `runClassicScript`), a module's (its record's `Module#script_id`): what a string a timer of
    // it compiles is compiled with (`activeScript`), and the nonce of what it imports (`ModuleMap::nonce_of`).
    referring_scripts: FxHashMap<i32, ReferringScript>,
    // The realm's host steps (subresource-host.js), which a graph's fetches go on through as they are asked about.
    host: Option<v8::Global<v8::Function>>,
}

// A script's fetch options (HTML "script fetch options"), which the scripts it imports are fetched with (HTML "descendant
// script fetch options": a copy of them, but for its integrity metadata, the import map's): its request plan
// (subresource_plan.rs) — its credentials mode, its referrer policy, its parser metadata — and its cryptographic nonce.
#[derive(Clone)]
struct Options {
    plan: u32,
    nonce: Rc<str>,
}
impl Options {
    // …a script element's as it is now.
    fn of_element(arena: &crate::dom::RealmArena, el: crate::dom::NodeId, doc: Option<crate::dom::NodeId>) -> Options {
        let plan = crate::subresource_plan::plan_in(arena, crate::subresource_plan::J_MODULE_SCRIPT, Some(el), doc, None);
        Options { plan, nonce: nonce_of_element(arena, el) }
    }
    // …the default ones, of a script no element is of: a worker's, one an event handler imports.
    fn default_of(arena: &crate::dom::RealmArena, doc: Option<crate::dom::NodeId>) -> Options {
        Options { plan: crate::subresource_plan::plan_in(arena, crate::subresource_plan::J_MODULE_SCRIPT, None, doc, None), nonce: Rc::default() }
    }
}
fn nonce_of_element(arena: &crate::dom::RealmArena, el: crate::dom::NodeId) -> Rc<str> {
    arena.csp_nonce(el).unwrap_or_default().into()
}
// The referring script a script was compiled with: the number its record carries (`referring_number`) and, beside it, its
// nonce — which the number, part of what V8 keys the code it caches by, names none of: a page's nonce is another each time
// it is served, and would have every script of it compiled anew.
#[derive(Clone, Default)]
pub(crate) struct ReferringScript {
    pub(crate) number: i64,
    nonce: Rc<str>,
}
impl ReferringScript {
    // …as the bindings carry it from a script about to run to its compile (`scriptEnter`, `activeScript`,
    // `runClassicScript`): its number, of no nonce; else `[number, nonce]`.
    pub(crate) fn to_value<'s>(&self, scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Value> {
        let number = v8::Number::new(scope, self.number as f64).into();
        if self.nonce.is_empty() {
            return number;
        }
        let nonce = text(scope, &self.nonce);
        v8::Array::new_with_elements(scope, &[number, nonce]).into()
    }
    pub(crate) fn of_value(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> ReferringScript {
        let (number, nonce) = match v8::Local::<v8::Array>::try_from(value) {
            Ok(pair) => (pair.get_index(scope, 0), pair.get_index(scope, 1)),
            Err(_) => (Some(value), None),
        };
        ReferringScript {
            number: number.and_then(|n| n.integer_value(scope)).unwrap_or(0),
            nonce: nonce.map(|n| n.to_rust_string_lossy(scope).into()).unwrap_or_default(),
        }
    }
}

enum Entry {
    // Its fetch under way.
    Fetching(Fetch),
    // None to be had: what a graph waiting on it reads as a failure; the next one to ask fetches again — HTML "fetch a
    // single module script" removes the map's entry of a fetch that failed (processResponseConsumeBody steps 1 and 9,
    // whatwg/html 7600b24f3; Chrome and Firefox fetch it again, rr029p `t_refetch`).
    Failed,
    // A module script, which came in at `at`.
    Ready(Script, f64),
}

// Where a module's fetch takes its source from: the host's slot of it, or its URL itself (`local_source`).
#[derive(Clone)]
enum Source {
    Host(u32),
    Url(Option<Rc<Local>>),
}
struct Local {
    bytes: Vec<u8>,
    mime: String,
}
// A module's fetch under way, landing at `due` on the event loop's clock, made with the fetch options
// `options` (the referring module's, or its graph's), which its own imports are fetched with, and the integrity metadata
// its response must match; begun at `started` on the page's clock (`performance.now()`), its Resource Timing entry filed
// as the consumer kind `initiator` (a modulepreload's link's; 0 a module script's).
#[derive(Clone)]
struct Fetch {
    source: Source,
    due: f64,
    options: Options,
    integrity: String,
    started: f64,
    initiator: u32,
}

// A module script (HTML "module script").
struct Script {
    // The host's record of it, 0 for one with a parse error.
    record: u32,
    parse_error: Option<Rethrow>,
    // Its base URL: its response's URL (a redirect's end), an inline one's its document's base URL.
    base: String,
    // Its module requests, in source order as its record has them (V8 GetModuleRequests): the specifier and the module
    // type its `type` attribute names, None for one no module type is.
    requests: Vec<(String, Option<ModuleType>)>,
    // Its fetch options, which its graph's fetches are made with.
    options: Options,
    // What its requests resolved to, as a graph first came to it — each module once: the resolved module set keeps
    // resolution stable — or the error the first that resolved to none failed it with, every graph's after.
    resolved: Option<Result<Vec<Key>, Rethrow>>,
    // Whether the host has its links (`moduleGraphResult`).
    linked: bool,
}

// An error to rethrow, as the host reports it: its kind, its message, where V8 found it — and, one a module script keeps,
// which one it is: one value of the script's, which every graph it fails rethrows, the host making it once
// (bridge.entry.js `moduleError`) — its parse error (Chrome and Firefox: two `import()`s of one module that does not
// parse reject with the same SyntaxError, rr029p `e_dyn` `sameparse`), or the TypeError a request of it resolved to none
// with (WPT dynamic-imports-script-error: "the same error object … a bad module specifier in a dependency"); a
// fetch's failure, or an `import()`'s own specifier's, a new one each time.
#[derive(Clone)]
struct Rethrow {
    name: String,
    message: String,
    filename: Option<String>,
    lineno: Option<i32>,
    once: Option<u32>,
}
impl Rethrow {
    fn type_error(message: String) -> Rethrow {
        Rethrow { name: "TypeError".to_owned(), message, filename: None, lineno: None, once: None }
    }
    // …this one kept by its module script: given its number.
    fn kept(mut self) -> Rethrow {
        self.once = Some(KEPT_ERRORS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1);
        self
    }
}
// The number of the last error a module script kept (`Rethrow::once`): one series for the process.
static KEPT_ERRORS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

// A graph being fetched (HTML "fetch the descendants of and link"): its root — an entry of the map, or an inline module
// script of its own — the entries it waits on (each with the time it came to it), and those it has come to. (Its fetch
// options are each module's own, `Script::options`.)
struct Graph {
    id: u32,
    root: Root,
    waiting: Vec<(Key, f64)>,
    visited: HashSet<Key>,
    // A modulepreload's: its entry alone, none of its descendants fetched (HTML "fetch a modulepreload module script
    // graph" leaves them optional).
    single: bool,
    // What failed it first, in the order its modules came in (HTML "fetch the descendants of and link": the first parse,
    // resolution or type error its loading met its error to rethrow; a fetch that failed while none had, the graph null).
    failed: Option<Outcome>,
    // The entries that are null for this graph alone, whatever the map has at one, or comes to have: those its document's
    // Content Security Policy refused it (`ensure_fetch`), which another script may import there by its nonce; and those
    // whose fetch it waited on failed (`land`), which another's may have fetched again since — a script's `error` handler
    // that inserts it once more, before this graph has gone on (whatwg/html#10327).
    refused: HashSet<Key>,
    // Whether it waited on a fetch — one it began, or one under way it came to — rather than come to every module of
    // it in the map: an `import()`'s then completes on the fetch's task, else at once (`moduleGraphFetched`).
    fetched: bool,
    // Whether its every fetch is of a policy container that is not this realm's: a worker's own script graph, fetched for the
    // settings object that made the worker (HTML "run a worker": its outside settings), whose Content Security Policy the
    // host asks of each (browser.rb `worker_module_fetch`).
    outside: bool,
}
enum Root {
    Entry(Key),
    Inline(Script),
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "importMapRegister", import_map_register_op);
    register(scope, ns, "moduleResolve", module_resolve_op);
    register(scope, ns, "moduleGraphResult", module_graph_result_op);
    register(scope, ns, "moduleImportBegin", module_import_begin_op);
    register(scope, ns, "moduleGraphFetched", module_graph_fetched_op);
    register(scope, ns, "activeScript", active_script_op);
    register(scope, ns, "moduleGraphBegin", module_graph_begin_op);
    register(scope, ns, "moduleGraphDue", module_graph_due_op);
}

fn map_of<'s>(scope: &'s mut v8::PinScope<'_, '_>, cid: i32) -> Option<&'s mut ModuleMap> {
    realm(scope, cid).realm_state_mut(cid).map(|s| &mut s.modules)
}
fn string_arg(scope: &mut v8::PinScope<'_, '_>, v: v8::Local<'_, v8::Value>) -> Option<String> {
    v.is_string().then(|| v.to_rust_string_lossy(scope))
}

// ── the import map ──

// __dom.importMapRegister(nid, base) — HTML "register an import map": the map the script's text parses to against `base` merged
// into the document's ("merge existing and new import maps", its resolved module set heeded); where that is no import
// map, the SyntaxError or TypeError parsing it throws.
fn import_map_register_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let base = args.get(1).to_rust_string_lossy(scope);
    let map_text = nid_arg(scope, &args, 0).map_or_else(Vec::new, |id| crate::dom::dom(scope).arena.script_text(id));
    let map_text = String::from_utf16_lossy(&map_text);
    let new = match import_map::parse(&map_text, &base) {
        Ok(new) => new,
        Err(error) => {
            let message = v8::String::new(scope, "Failed to parse import map").unwrap();
            let exception = match error {
                import_map::ParseError::Syntax => v8::Exception::syntax_error(scope, message),
                import_map::ParseError::Type => v8::Exception::type_error(scope, message),
            };
            scope.throw_exception(exception);
            return;
        }
    };
    let cid = realm_id(scope);
    if let Some(map) = map_of(scope, cid) {
        import_map::merge(&mut map.import_map, new, &map.resolved);
    }
}

impl ModuleMap {
    // HTML "resolve a module specifier" against `base` through the import map: the URL, the resolution added to the
    // resolved module set — None for a TypeError.
    fn resolve(&mut self, specifier: &str, base: &str) -> Option<String> {
        let (url, record) = import_map::resolve(&self.import_map, specifier, base)?;
        if self.resolved_set.insert(record.clone()) {
            self.resolved.push(record);
        }
        Some(url)
    }
    // …and "resolve a module integrity metadata".
    fn integrity(&self, url: &str) -> &str {
        import_map::integrity(&self.import_map, url)
    }
}
// What a specifier that resolves to none throws.
fn unresolved(specifier: &str) -> Rethrow {
    Rethrow::type_error(format!("Failed to resolve module specifier \"{specifier}\". Relative references must start with either \"/\", \"./\", or \"../\"."))
}

// __dom.moduleResolve(specifier, base) -> the URL `specifier` resolves to against `base` (`ModuleMap::resolve`), null for
// a TypeError.
fn module_resolve_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (specifier, base) = (args.get(0).to_rust_string_lossy(scope), args.get(1).to_rust_string_lossy(scope));
    let cid = realm_id(scope);
    match resolve(scope, cid, &specifier, &base) {
        Some(url) => rv.set(text(scope, &url)),
        None => rv.set_null(),
    }
}
// …by realm `cid`'s import map.
pub(crate) fn resolve(scope: &mut v8::PinScope<'_, '_>, cid: i32, specifier: &str, base: &str) -> Option<String> {
    map_of(scope, cid).and_then(|map| map.resolve(specifier, base))
}

// ── fetching a graph ──

// The module script `el`'s graph begun as "prepare the script element" begins it: "fetch an external module script graph" from
// `url` — its entry's request the element's plan of it, its integrity metadata its `integrity` attribute's or, of none, the
// import map's — or "fetch an inline module
// script graph" of `source`, its base URL its document's; of neither, a `src` that is no URL, none. One a preload scanner saw
// (`scanned`) is dated as its parse began. The number of its script fetch (script_fetch.rs), 0 for none.
pub(crate) fn begin_script(scope: &mut v8::PinScope<'_, '_>, cid: i32, el: crate::dom::NodeId, url: Option<String>, source: Option<String>, host: v8::Local<'_, v8::Function>, scanned: bool) -> Result<u32, Terminated> {
    let Some(doc) = crate::node_handle::node_document_of(scope, el) else { return Ok(0) };
    keep_host(scope, cid, host);
    let arena = realm(scope, cid);
    let options = Options::of_element(arena, el, Some(doc));
    let began = crate::script_fetch::began_at(arena, cid, scanned);
    let gid = match (url, source) {
        (Some(url), _) => {
            let arena = realm(scope, cid);
            let integrity = arena.get(el).and_then(|n| n.plain_attr("integrity")).map(str::to_owned);
            begin_external(scope, cid, url, options, integrity, began)?
        }
        (None, Some(source)) => {
            let base = arena.document_base_url(doc);
            // (…compiled as far down its document as its text begins, where the parser made it, so that its errors name the
            // lines they are on)
            let above = arena.text_lines.remove(&el).unwrap_or(0).saturating_sub(1) as usize;
            let source = format!("{}{source}", "\n".repeat(above));
            begin_inline(scope, cid, source, base, options, began)?
        }
        (None, None) => None,
    };
    Ok(gid.map_or(0, |gid| crate::script_fetch::file_module(scope, cid, el, began, gid)))
}
// __dom.moduleGraphBegin(url, host) -> the number of a graph of the realm's begun from `url`, of no element: a worker's
// (HTML "fetch a module worker script graph"), its fetch options the defaults; 0 for none.
fn module_graph_begin_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_uint32(0);
    let url = args.get(0).to_rust_string_lossy(scope);
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(1)) else { return };
    let cid = realm_id(scope);
    keep_host(scope, cid, host);
    let arena = realm(scope, cid);
    let options = Options::default_of(arena, None);
    let began = arena.event_loop.now();
    if let Ok(Some(gid)) = begin_external(scope, cid, url, options, None, began) {
        if let Some(graph) = map_of(scope, cid).and_then(|map| map.graphs.iter_mut().find(|g| g.id == gid)) {
            graph.outside = true;
        }
        rv.set_uint32(gid);
    }
}
// __dom.moduleGraphDue(gid) -> how many milliseconds after now the graph `gid` next goes on (`advance`, as far as the event
// loop's clock has come), 0 for one whose every module is in, -1 for none: what a worker's graph waits on with a timer.
fn module_graph_due_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let gid = args.get(0).uint32_value(scope).unwrap_or(0);
    let cid = realm_id(scope);
    match advance_due(scope, cid, gid) {
        Ok(due) => rv.set_double(due.unwrap_or(-1.0)),
        Err(_) => rv.set_double(-1.0),
    }
}
fn keep_host(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>) {
    let kept = map_of(scope, cid).is_some_and(|map| map.host.is_some());
    if !kept {
        let host = v8::Global::new(scope, host);
        if let Some(map) = map_of(scope, cid) {
            map.host = Some(host);
        }
    }
}
fn host_of<'s>(scope: &mut v8::PinScope<'s, '_>, cid: i32) -> Option<v8::Local<'s, v8::Function>> {
    let host = map_of(scope, cid)?.host.clone()?;
    Some(v8::Local::new(scope, host))
}

// The referring scripts the records of the process's scripts name, by the number they carry as host-defined options
// (HTML's [[HostDefined]] of a script: its fetch options and base URL, what an `import()` it makes is fetched with and
// resolved against): each its fetch options (a request plan, subresource_plan.rs) and its base URL, one number per
// pair. The process's, not a document's: V8 keys the code it caches — a script's, an `eval`'s, a `Function`'s — on its
// source and its host-defined options, so a number has to mean one pair wherever that code is handed out again — a
// script of another URL, a later document, another realm (crbug.com/990810, WPT dynamic-import/code-cache-base-url).
#[derive(Default)]
struct Referring {
    scripts: Vec<(u32, String)>,
    numbers: HashMap<(u32, String), i64>,
}
static REFERRING: std::sync::LazyLock<std::sync::Mutex<Referring>> = std::sync::LazyLock::new(Default::default);
unsafe extern "C" {
    fn csim_key_generated_code(isolate: v8::UnsafeRawIsolatePtr, context: *const v8::Context);
}
// …and the code a script makes of a string — an `eval`'s, a `Function`'s — which V8 gives the host-defined options of
// the script that made it but caches by its source alone: keyed by its maker for every realm (v8_shim.cc
// `csim_key_generated_code`), so a script is not handed code another one made of the same text, its referring script
// with it.
pub(crate) fn key_generated_code(scope: &mut v8::PinScope<'_, '_>, context: v8::Local<'_, v8::Context>) {
    // SAFETY: the isolate and the context are live; the shim keeps neither.
    unsafe { csim_key_generated_code(scope.as_raw_isolate_ptr(), &*context) };
}
// The number of the referring script of the fetch options `plan` and the base URL `base` — never 0, which names none.
pub(crate) fn referring_number(plan: u32, base: &str) -> i64 {
    let mut referring = REFERRING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let key = (plan, base.to_owned());
    if let Some(&number) = referring.numbers.get(&key) {
        return number;
    }
    referring.scripts.push(key.clone());
    let number = referring.scripts.len() as i64;
    referring.numbers.insert(key, number);
    number
}
// …and what one names — none for 0.
fn referring_script(number: i64) -> Option<(u32, String)> {
    let referring = REFERRING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    usize::try_from(number - 1).ok().and_then(|at| referring.scripts.get(at).cloned())
}
// Capybara::Simulated::Native.referring_number(plan, base) — …for the host, a module script's record it makes
// (runtime_shared.rb `module_record_of`).
pub(crate) fn referring_number_for_ruby(plan: u32, base: String) -> i64 {
    referring_number(plan, &base)
}
// The referring script the classic script `el` of realm `cid` from `url` (None: an inline one), about to run, is compiled
// with for the `import()`s it makes (HTML HostLoadImportedModule's referrer, its [[HostDefined]]): its fetch options (its
// `crossorigin`'s credentials mode, its `referrerpolicy`, its nonce, its parser metadata) and its base URL — its response's
// (`script_bases`, else the URL it was fetched from), an inline one's its document's as it runs (script.rs `scriptEnter`).
pub(crate) fn classic_referring(scope: &mut v8::PinScope<'_, '_>, cid: i32, el: crate::dom::NodeId, url: Option<&str>) -> ReferringScript {
    let doc = crate::node_handle::node_document_of(scope, el);
    let arena = realm(scope, cid);
    let Options { plan, nonce } = Options::of_element(arena, el, doc);
    let base = match url {
        Some(url) => Some(arena.script_bases.remove(&el).unwrap_or_else(|| url.to_owned())),
        None => doc.map(|doc| arena.document_base_url(doc)),
    };
    let Some(base) = base else { return ReferringScript::default() };
    ReferringScript { number: referring_number(plan, &base), nonce }
}
// …and the classic script from `base` the worker `cid` imports (worker_import.rs): the default script fetch options.
pub(crate) fn worker_referring(scope: &mut v8::PinScope<'_, '_>, cid: i32, base: &str) -> i64 {
    referring_number(Options::default_of(realm(scope, cid), None).plan, base)
}
// __dom.activeScript() -> `[name, referring]`: HTML's active script — the page's script the topmost frame not the driver's
// is of, code an `eval` or a `Function` made looked through to the script that made it (script.rs `page_frame`) — by
// its name — an inline one's without the line its text begins on, which a text compiled as it is not counted from
// (script.rs `document_line`) — and the referring script it was compiled with (`referring_of`). What a timer's string handler is
// compiled as (HTML timer initialization steps: the initiating script's base URL and fetch options); null where no
// page's script is on the stack.
fn active_script_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let cid = realm_id(scope);
    let Some(frame) = crate::script::page_frame(scope) else { return };
    let referring = referring_of(scope, cid, frame.id);
    let name = if frame.name.starts_with("inline://") { frame.name.split('@').next().unwrap_or_default() } else { &frame.name };
    let items = [text(scope, name), referring.to_value(scope)];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// The referring script of the page's script whose code has the script id `id`, as the map of the realm it ran in
// recorded it (`referring_scripts`; the realm `cid`'s own first, then any — a parent's script calling a frame's
// `setTimeout`) — number 0 for one none recorded.
fn referring_of(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: i32) -> ReferringScript {
    realm(scope, cid).realm_states_mut().find_map(|state| state.modules.referring_scripts.get(&id).cloned()).unwrap_or_default()
}
// The nonce of the script an `import()` whose record carries the referring script `number` is of: the one every script of
// that number has — else, scripts of one base URL having several (a document's inline ones, one allowed by its nonce,
// another by its hash), the one of the page's script on the stack — none there, a callback of evaluated code, whichever has
// one. (…in any realm of the page, as `referring_of`: a frame's script calling its parent's `eval`)
fn nonce_of(scope: &mut v8::PinScope<'_, '_>, cid: i32, number: i64) -> Rc<str> {
    let mut nonces: Vec<Rc<str>> = Vec::new();
    let scripts = realm(scope, cid).realm_states_mut().flat_map(|state| state.modules.referring_scripts.values());
    for script in scripts.filter(|s| s.number == number) {
        if !nonces.contains(&script.nonce) {
            nonces.push(script.nonce.clone());
        }
    }
    if nonces.len() < 2 {
        return nonces.pop().unwrap_or_default();
    }
    let running = crate::script::page_frame(scope).map(|frame| referring_of(scope, cid, frame.id)).filter(|s| s.number == number);
    running.map(|s| s.nonce).or_else(|| nonces.into_iter().find(|n| !n.is_empty())).unwrap_or_default()
}
// …a classic script about to run (script.rs `runClassicScript`), its code's script id `id`, recorded as the referring
// script it carries.
pub(crate) fn note_referring_script(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: i32, referring: ReferringScript) {
    if let Some(map) = map_of(scope, cid) {
        map.referring_scripts.insert(id, referring);
    }
}

fn new_graph(scope: &mut v8::PinScope<'_, '_>, cid: i32, root: Root, waiting: Vec<(Key, f64)>) -> Option<u32> {
    let map = map_of(scope, cid)?;
    map.next_graph += 1;
    let id = map.next_graph;
    let visited = waiting.iter().map(|(k, _)| k.clone()).collect();
    map.graphs.push(Graph { id, root, waiting, visited, single: false, failed: None, refused: HashSet::new(), fetched: false, outside: false });
    Some(id)
}
// …an external one's: its entry's, as the map has it or as its fetch begins (`integrity` the element's, none of one with
// no `integrity` attribute: the import map's).
fn begin_external(scope: &mut v8::PinScope<'_, '_>, cid: i32, url: String, options: Options, integrity: Option<String>, began: f64) -> Result<Option<u32>, Terminated> {
    let key = (url, ModuleType::JavaScript);
    ensure_fetch(scope, cid, &key, &options, None, integrity, began, 0, true)?;
    Ok(new_graph(scope, cid, Root::Entry(key.clone()), vec![(key, began)]))
}
// …an inline one's: its source compiled now, its descendants' fetches begun.
fn begin_inline(scope: &mut v8::PinScope<'_, '_>, cid: i32, source: String, base: String, options: Options, began: f64) -> Result<Option<u32>, Terminated> {
    let Some(script) = compile(scope, cid, &source, &base, ModuleType::JavaScript, options, true)? else { return Ok(None) };
    let Some(gid) = new_graph(scope, cid, Root::Inline(script), Vec::new()) else { return Ok(None) };
    walk(scope, cid, gid, None, began)?;
    Ok(Some(gid))
}

// A module script of `source`, of the module type `ty` under its base URL `base`, its record made by the host
// (`H_MODULE_RECORD`).
fn compile(scope: &mut v8::PinScope<'_, '_>, cid: i32, source: &str, base: &str, ty: ModuleType, options: Options, inline: bool) -> Result<Option<Script>, Terminated> {
    let Some(host) = host_of(scope, cid) else { return Ok(None) };
    let args = [
        text(scope, source),
        text(scope, base),
        v8::Integer::new_from_unsigned(scope, ty as u32).into(),
        v8::Integer::new_from_unsigned(scope, options.plan).into(),
        v8::Boolean::new(scope, inline).into(),
    ];
    let answer = call(scope, host, H_MODULE_RECORD, &args)?;
    Ok(script_of(scope, cid, answer, ty, base, options))
}

// What a module's URL that no network fetches has — its bytes and its MIME type: a `data:` URL's its own, a `blob:` one's
// the blob realm `cid` resolves it to now (blob.js `resolveBlobBytes`: by a context of its storage key alone), a revoke
// after it changing nothing — an empty Option for one that has none (a revoked blob, another origin's), None for a URL of
// another scheme.
fn local_source(scope: &mut v8::PinScope<'_, '_>, url: &str) -> Result<Option<Option<Local>>, Terminated> {
    if url.starts_with("data:") {
        return Ok(Some(crate::data_url::process(url).map(|(mime, bytes)| Local { bytes, mime })));
    }
    if !url.starts_with("blob:") {
        return Ok(None);
    }
    let url = [text(scope, url)];
    let blob = crate::dom::call_host_step(scope, "resolveBlobBytes", &url).ok_or(Terminated)?;
    let Ok(blob) = v8::Local::<v8::Array>::try_from(blob) else { return Ok(Some(None)) };
    let (Some(bytes), Some(mime)) = (blob.get_index(scope, 0), blob.get_index(scope, 1)) else { return Ok(Some(None)) };
    let mime = mime.to_rust_string_lossy(scope);
    Ok(Some(crate::blob_data::bytes_arg(scope, bytes).map(|bytes| Local { bytes, mime })))
}

// The entry `key` being fetched, or had: its fetch begun at `began` where the map has none — or one that failed, which
// HTML removes from the map — with the fetch options `options`, referred by `referrer` (the
// referring script's base URL; none: its client), with `integrity` (none: the import map's).
// (…`initiator` the consumer kind its Resource Timing entry is filed as, a link's for a modulepreload's — 0: a module
// script's; `checked` whether its Content Security Policy check is not the map's to make: a script element's entry's, made
// already, or a worker's own graph's, `Graph::outside`) — false where that check blocks it, the map's entry left as it was,
// which is the asking graph's to keep (`block`)
fn ensure_fetch(scope: &mut v8::PinScope<'_, '_>, cid: i32, key: &Key, options: &Options, referrer: Option<&str>, integrity: Option<String>, began: f64, initiator: u32, checked: bool) -> Result<bool, Terminated> {
    let Some(map) = map_of(scope, cid) else { return Ok(true) };
    if matches!(map.entries.get(key), Some(Entry::Fetching(_) | Entry::Ready(..))) {
        return Ok(true);
    }
    let integrity = integrity.unwrap_or_else(|| map.integrity(&key.0).to_owned());
    // (…one its document's Content Security Policy blocks a network error, the fetch failed — but for a script element's
    // entry, `checked` before it came here: script_lists.rs `fetch`)
    let request = crate::csp::Request {
        url: &key.0,
        destination: key.1.destination(),
        nonce: &options.nonce,
        integrity: &integrity,
        parser_inserted: crate::subresource_plan::parser_inserted(options.plan),
        ..Default::default()
    };
    if !checked && crate::csp::module_request_blocked(scope, cid, &request) {
        return Ok(false);
    }
    let Some(host) = host_of(scope, cid) else { return Ok(true) };
    let id = next_slot();
    // (…when it began on the page's clock: as long before now as the event loop's clock is past `began`)
    let started = crate::subresource_obtain::now(scope, host)? - (realm(scope, cid).event_loop.now() - began);
    // (…a window's: a worker's its host resolves, on the worker's thread)
    if realm(scope, cid).realm_document(cid).is_some()
        && let Some(local) = local_source(scope, &key.0)?
    {
        let entry = Entry::Fetching(Fetch { source: Source::Url(local.map(Rc::new)), due: began, options: options.clone(), integrity, started, initiator });
        if let Some(map) = map_of(scope, cid) {
            map.entries.insert(key.clone(), entry);
        }
        return Ok(true);
    }
    let args = [
        text(scope, &key.0),
        v8::Integer::new_from_unsigned(scope, options.plan).into(),
        crate::subresource_obtain::text_or_null(scope, referrer),
        text(scope, &integrity),
        v8::Integer::new_from_unsigned(scope, key.1 as u32).into(),
        v8::Number::new(scope, began).into(),
        v8::Integer::new_from_unsigned(scope, id).into(),
    ];
    let slept = call(scope, host, H_MODULE_START, &args)?.map(|s| v8::Local::new(scope, s)).filter(|s| s.is_number());
    let entry = match slept {
        Some(slept) => Entry::Fetching(Fetch { source: Source::Host(id), due: began + slept_ms(scope, slept), options: options.clone(), integrity, started, initiator }),
        None => Entry::Failed,
    };
    if let Some(map) = map_of(scope, cid) {
        map.entries.insert(key.clone(), entry);
    }
    Ok(true)
}

// A module script of what the host answered making a record of one of `ty` (`H_MODULE_TAKE`) — its parse error where that
// is what it answered, a JavaScript one's requests as its record has them — None for none.
fn script_of(scope: &mut v8::PinScope<'_, '_>, cid: i32, answer: Option<v8::Global<v8::Value>>, ty: ModuleType, url: &str, mut options: Options) -> Option<Script> {
    let answer = answer.map(|a| v8::Local::new(scope, a))?;
    let answer = v8::Local::<v8::Array>::try_from(answer).ok()?;
    let first = answer.get_index(scope, 0)?;
    if !first.is_number() {
        let name = first.to_rust_string_lossy(scope);
        let message = answer.get_index(scope, 1).map(|m| m.to_rust_string_lossy(scope)).unwrap_or_default();
        let filename = answer.get_index(scope, 2).filter(|f| f.is_string()).map(|f| f.to_rust_string_lossy(scope));
        let lineno = answer.get_index(scope, 3).filter(|l| l.is_number()).and_then(|l| l.int32_value(scope));
        let error = Rethrow { name, message, filename, lineno, once: None }.kept();
        return Some(Script { record: 0, parse_error: Some(error), base: url.to_owned(), requests: Vec::new(), options, resolved: None, linked: false });
    }
    let record = first.uint32_value(scope).unwrap_or(0);
    let base = answer.get_index(scope, 2).filter(|b| b.is_string()).map_or_else(|| url.to_owned(), |b| b.to_rust_string_lossy(scope));
    if let Some(plan) = answer.get_index(scope, 4).filter(|p| p.is_uint32()).and_then(|p| p.uint32_value(scope)) {
        options.plan = plan;
    }
    // (…its code's script id, the referring script a frame of it is: `activeScript`)
    if let Some(id) = answer.get_index(scope, 3).filter(|i| i.is_int32()).and_then(|i| i.int32_value(scope))
        && let Some(map) = map_of(scope, cid)
    {
        map.referring_scripts.insert(id, ReferringScript { number: referring_number(options.plan, &base), nonce: options.nonce.clone() });
    }
    let requests = match answer.get_index(scope, 1).and_then(|r| v8::Local::<v8::Array>::try_from(r).ok()) {
        // (…each its type as "module type allowed" allows it: a CSS module's where the realm has CSSStyleSheet, a window's,
        // no worker's — the host refused any attribute but `type`, HTML HostGetSupportedImportAttributes: runtime_shared.rb `requests_of`)
        Some(pairs) if ty == ModuleType::JavaScript => {
            let css = realm(scope, cid).realm_document(cid).is_some();
            let mut requests = Vec::with_capacity(pairs.length() as usize / 2);
            for at in (0..pairs.length()).step_by(2) {
                let specifier = pairs.get_index(scope, at).map(|s| s.to_rust_string_lossy(scope)).unwrap_or_default();
                let ty = pairs.get_index(scope, at + 1).filter(|t| t.is_string()).map(|t| t.to_rust_string_lossy(scope));
                requests.push((specifier, ModuleType::of_request(ty.as_deref(), css)));
            }
            requests
        }
        _ => Vec::new(),
    };
    Some(Script { record, parse_error: None, base, requests, options, resolved: None, linked: false })
}

// The graph `gid` gone on with — as far as the event loop's clock has come (`sync`: every fetch it waits on taken now,
// whatever its server's time: a dynamic import's, which a script waits inside) — how long until it next goes on, 0 for
// a graph whose every module is in, or one a failure ended; None for none. The entries it waits on are come to in the order of the times they
// come in (each fetch's landing; one in already, as the graph reached it), so a module's imports are requested in that
// order — the host's slots, its server's view, the cookies its responses set — however many land by now.
// (…its waits held in a queue of this call's while it goes on, the graph's list empty meanwhile: no page script runs
// inside it to find them so. What it asks of the host as a module lands (`H_MODULE_TAKE`) is the response — its server's
// sleeps counted in its slot, never run on the event loop (browser.rb `script_fetch_make`; a passthrough's slot never
// joins a flight under way, whose wait would) — a controlling worker's answer, waited for in place with the window's
// event loop stopped (`await_worker_reply`'s follower: the jobs the worker waits on run there, what they tell the page
// told it at its next step, a message a client is posted delivered then), and the compile, which evaluates nothing.
// spec/module_map_spec.rb "runs none of the page's script inside a module's landing")
fn advance(scope: &mut v8::PinScope<'_, '_>, cid: i32, gid: u32, sync: bool) -> Result<Option<f64>, Terminated> {
    let now = realm(scope, cid).event_loop.now();
    let Some(map) = map_of(scope, cid) else { return Ok(None) };
    let Some(graph) = map.graphs.iter_mut().find(|g| g.id == gid) else { return Ok(None) };
    if graph.failed.is_some() {
        return Ok(Some(0.0));
    }
    let mut queue = Queue::default();
    let waiting = std::mem::take(&mut graph.waiting);
    queue.add(&map.entries, &graph.refused, waiting);
    let mut next = None;
    while let Some((at, key, reached)) = queue.pop() {
        if !sync && at > now + 1e-6 {
            next = Some(at);
            queue.put_back(at, key, reached);
            break;
        }
        let Some(map) = map_of(scope, cid) else { return Ok(None) };
        let Some(graph) = map.graphs.iter_mut().find(|g| g.id == gid) else { return Ok(None) };
        if let Some(Entry::Fetching(fetch)) = map.entries.get(&key).filter(|_| !graph.refused.contains(&key)) {
            let fetch = fetch.clone();
            graph.fetched = true;
            land(scope, cid, &key, fetch)?;
            // (…one landing later than it was due: waited for again)
            if let Some(&Entry::Fetching(Fetch { due, .. })) = map_of(scope, cid).and_then(|map| map.entries.get(&key)) {
                queue.put_back(due, key, reached);
                continue;
            }
        }
        walk(scope, cid, gid, Some(&key), reached)?;
        let Some(map) = map_of(scope, cid) else { return Ok(None) };
        let Some(graph) = map.graphs.iter_mut().find(|g| g.id == gid) else { return Ok(None) };
        let reached = std::mem::take(&mut graph.waiting);
        queue.add(&map.entries, &graph.refused, reached);
        // (…a failure met: its loading rejected at once — onComplete run, none of its other descendants requested)
        if graph.failed.is_some() {
            next = None;
            break;
        }
    }
    let Some(map) = map_of(scope, cid) else { return Ok(None) };
    if let Some(graph) = map.graphs.iter_mut().find(|g| g.id == gid) {
        graph.waiting = queue.into_waiting();
    }
    Ok(Some(next.map_or(0.0, |at| (at - now).max(1e-3))))
}
// The entries a graph waits on, by the time each comes in: its fetch's landing, or — one in already, or failed — the
// time the graph reached it.
#[derive(Default)]
struct Queue {
    heap: std::collections::BinaryHeap<std::cmp::Reverse<(At, u64)>>,
    items: Vec<Option<(Key, f64)>>,
}
#[derive(PartialEq, PartialOrd)]
struct At(f64);
impl Eq for At {}
impl Ord for At {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}
impl Queue {
    fn add(&mut self, entries: &HashMap<Key, Entry>, refused: &HashSet<Key>, waiting: Vec<(Key, f64)>) {
        for (key, reached) in waiting {
            let at = match entries.get(&key) {
                Some(&Entry::Fetching(Fetch { due, .. })) if !refused.contains(&key) => due,
                _ => reached,
            };
            self.put_back(at, key, reached);
        }
    }
    fn put_back(&mut self, at: f64, key: Key, reached: f64) {
        self.heap.push(std::cmp::Reverse((At(at), self.items.len() as u64)));
        self.items.push(Some((key, reached)));
    }
    fn pop(&mut self) -> Option<(f64, Key, f64)> {
        let std::cmp::Reverse((At(at), i)) = self.heap.pop()?;
        let (key, reached) = self.items[i as usize].take()?;
        Some((at, key, reached))
    }
    fn into_waiting(self) -> Vec<(Key, f64)> {
        let mut order: Vec<_> = self.heap.into_iter().map(|std::cmp::Reverse((_, i))| i).collect();
        order.sort_unstable();
        let mut items = self.items;
        order.into_iter().filter_map(|i| items[i as usize].take()).collect()
    }
}
// The entry `key`'s `fetch`, landed at its due time: taken, compiled — a module script of the fetch options its fetch was
// made with, or none.
fn land(scope: &mut v8::PinScope<'_, '_>, cid: i32, key: &Key, fetch: Fetch) -> Result<(), Terminated> {
    let (due, options) = (fetch.due, fetch.options.clone());
    let script = match &fetch.source {
        Source::Url(None) => None,
        Source::Url(Some(local)) if !scheme_module_response(scope, cid, local, key, &fetch.integrity) => None,
        Source::Url(Some(local)) => compile(scope, cid, &String::from_utf8_lossy(&local.bytes), &key.0, key.1, options, false)?,
        &Source::Host(slot) => {
            let answer = take(scope, cid, key, slot, &fetch)?;
            // (…a controlling worker letting it through to a server that takes time: its fetch going on that much later)
            let later = answer.as_ref().map(|a| v8::Local::new(scope, a)).filter(|a| a.is_number());
            if let Some(later) = later {
                let due = due + slept_ms(scope, later);
                if let Some(map) = map_of(scope, cid) {
                    map.entries.insert(key.clone(), Entry::Fetching(Fetch { due, ..fetch }));
                }
                return Ok(());
            }
            script_of(scope, cid, answer, key.1, &key.0, options)
        }
    };
    if let Some(map) = map_of(scope, cid) {
        if script.is_none() {
            for graph in map.graphs.iter_mut().filter(|g| g.waiting.iter().any(|(waited, _)| waited == key)) {
                graph.refused.insert(key.clone());
            }
        }
        map.entries.insert(key.clone(), script.map_or(Entry::Failed, |script| Entry::Ready(script, due)));
    }
    Ok(())
}
// Whether what a `data:` or a `blob:` URL answered is the module `key`'s (`module_response`), its hash reported where a
// Content Security Policy asks for it.
fn scheme_module_response(scope: &mut v8::PinScope<'_, '_>, cid: i32, local: &Local, key: &Key, integrity: &str) -> bool {
    if key.1 == ModuleType::JavaScript && !crate::integrity::integrity_refuses(&local.bytes, integrity, false) {
        crate::csp::response_hashed(scope, cid, &key.0, "script", || Some(local.bytes.to_vec()));
    }
    module_response(&local.bytes, &local.mime, key.1 as u32, integrity)
}
// …what the host answers of its slot `slot` (`H_MODULE_TAKE`).
fn take(scope: &mut v8::PinScope<'_, '_>, cid: i32, key: &Key, slot: u32, fetch: &Fetch) -> Result<Option<v8::Global<v8::Value>>, Terminated> {
    let Some(host) = host_of(scope, cid) else { return Ok(None) };
    let hash_check = Some(key.1).filter(|ty| *ty == ModuleType::JavaScript).and_then(|_| crate::dom::realm(scope, cid).csp_hash_check());
    let hash_check = hash_check.map_or_else(|| v8::null(scope).into(), |number| v8::Number::new(scope, number as f64).into());
    let args = [
        v8::Integer::new_from_unsigned(scope, slot).into(),
        v8::Integer::new_from_unsigned(scope, key.1 as u32).into(),
        v8::Integer::new_from_unsigned(scope, fetch.options.plan).into(),
        text(scope, &key.0),
        text(scope, &fetch.integrity),
        v8::Number::new(scope, fetch.started).into(),
        v8::Integer::new_from_unsigned(scope, fetch.initiator).into(),
        hash_check,
    ];
    call(scope, host, H_MODULE_TAKE, &args)
}
// The graph `gid` come to its module script `key` (None: its inline root), which it reached at `reached`: its requests
// resolved — the first time any graph comes to it — and the fetches of those it has not come to begun, as it came in or
// as the graph reached it, whichever is later. (…a failed one nothing: the graph's result is null)
fn walk(scope: &mut v8::PinScope<'_, '_>, cid: i32, gid: u32, key: Option<&Key>, reached: f64) -> Result<(), Terminated> {
    let Some(map) = map_of(scope, cid) else { return Ok(()) };
    let Some(gi) = map.graphs.iter().position(|g| g.id == gid) else { return Ok(()) };
    let single = map.graphs[gi].single;
    let Some((script, at)) = script_in(map, gi, key) else {
        map.graphs[gi].failed.get_or_insert(Outcome::Null);
        return Ok(());
    };
    if let Some(error) = script.parse_error.clone() {
        map.graphs[gi].failed.get_or_insert(Outcome::Rethrow(error));
        return Ok(());
    }
    if single {
        return Ok(());
    }
    // (…its imports fetched with its own fetch options: HostLoadImportedModule's descendant script fetch options)
    let (base, options, began) = (script.base.clone(), script.options.clone(), at.max(reached));
    let resolved = match script.resolved.clone() {
        Some(resolved) => resolved,
        None => {
            let requests = script.requests.clone();
            let resolved = resolve_all(map, &requests, &base).map_err(Rethrow::kept);
            if let Some((script, _)) = script_in(map, gi, key) {
                script.resolved = Some(resolved.clone());
            }
            resolved
        }
    };
    let children = match resolved {
        Ok(children) => children,
        Err(error) => {
            map.graphs[gi].failed.get_or_insert(Outcome::Rethrow(error));
            return Ok(());
        }
    };
    for child in children {
        let Some(graph) = map_of(scope, cid).and_then(|map| map.graphs.iter_mut().find(|g| g.id == gid)) else { return Ok(()) };
        if !graph.visited.insert(child.clone()) {
            continue;
        }
        graph.waiting.push((child.clone(), began));
        let outside = graph.outside;
        let had = map_of(scope, cid).and_then(|map| map.entries.get(&child)).is_some_and(|e| matches!(e, Entry::Ready(..)));
        let allowed = ensure_fetch(scope, cid, &child, &options, Some(&base), None, began, 0, outside)?;
        // (…one begun for it — a failure at once too, which completes as a fetch does — or under way: a fetch it waits on)
        if let Some(graph) = map_of(scope, cid).and_then(|map| map.graphs.iter_mut().find(|g| g.id == gid)) {
            graph.fetched |= !had;
            if !allowed {
                graph.refused.insert(child);
            }
        }
    }
    Ok(())
}
// The module script the graph at `gi` has at `key` (None: its inline root), and when it came in — none at one it was
// refused.
fn script_in<'m>(map: &'m mut ModuleMap, gi: usize, key: Option<&Key>) -> Option<(&'m mut Script, f64)> {
    match key {
        Some(key) if map.graphs[gi].refused.contains(key) => None,
        Some(key) => match map.entries.get_mut(key) {
            Some(Entry::Ready(script, at)) => Some((script, *at)),
            _ => None,
        },
        None => match &mut map.graphs[gi].root {
            Root::Inline(script) => Some((script, f64::NEG_INFINITY)),
            Root::Entry(_) => None,
        },
    }
}
// HostLoadImportedModule's check of a module's requests as its first is loaded: each resolved against its base URL and
// its module type allowed — the first that is not the error to rethrow.
fn resolve_all(map: &mut ModuleMap, requests: &[(String, Option<ModuleType>)], base: &str) -> Result<Vec<Key>, Rethrow> {
    let mut keys = Vec::with_capacity(requests.len());
    for (specifier, ty) in requests {
        let url = map.resolve(specifier, base).ok_or_else(|| unresolved(specifier))?;
        let ty = ty.ok_or_else(|| Rethrow::type_error(format!("\"{specifier}\" is imported with a type that is no module type")))?;
        keys.push((url, ty));
    }
    Ok(keys)
}
// How long until the graph `gid` of realm `cid` next goes on, its fetches gone on as far as the event loop's clock has
// come (`advance`: modules land, compile, their responses' cookies stored) — 0 for a graph whose every module is in, or
// one a failure ended; None for none.
pub(crate) fn advance_due(scope: &mut v8::PinScope<'_, '_>, cid: i32, gid: u32) -> Result<Option<f64>, Terminated> {
    advance(scope, cid, gid, false)
}
// …as far as it can be told without going on — nothing landed, no host asked: what a reckoning of when the event loop is
// next due asks (frame_navigation.rs `load_due_at`, a spin's wait) — the earliest landing it waits on, 0 where one is due
// or in already (its going on its landing task's: script_lists.rs).
pub(crate) fn due_in(scope: &mut v8::PinScope<'_, '_>, cid: i32, gid: u32) -> Option<f64> {
    let now = realm(scope, cid).event_loop.now();
    let map = map_of(scope, cid)?;
    let graph = map.graphs.iter().find(|g| g.id == gid)?;
    if graph.failed.is_some() {
        return Some(0.0);
    }
    let mut next: Option<f64> = None;
    for (key, _) in &graph.waiting {
        let at = match map.entries.get(key) {
            Some(&Entry::Fetching(Fetch { due, .. })) if !graph.refused.contains(key) => due,
            _ => now,
        };
        next = Some(next.map_or(at, |n: f64| n.min(at)));
    }
    Some(next.map_or(0.0, |at| (at - now).max(0.0)))
}
// The graph let go of: run — the fetches it still waits on, a failure having ended it, left to land in the map, whatever
// asks for their modules next — or, `cancelled`, its script's fetch cancelled with it (its document aborted, it moved
// to another): the fetches no other graph waits on cancelled too, their slots let go of.
pub(crate) fn drop_graph(scope: &mut v8::PinScope<'_, '_>, cid: i32, gid: u32, cancelled: bool) {
    let Some(map) = map_of(scope, cid) else { return };
    let Some(at) = map.graphs.iter().position(|g| g.id == gid) else { return };
    let graph = map.graphs.remove(at);
    if !cancelled {
        return;
    }
    let mut slots = Vec::new();
    for (key, _) in graph.waiting {
        let waited = map.graphs.iter().any(|g| g.waiting.iter().any(|(k, _)| *k == key));
        if waited || !matches!(map.entries.get(&key), Some(Entry::Fetching(_))) {
            continue;
        }
        if let Some(Entry::Fetching(Fetch { source: Source::Host(slot), .. })) = map.entries.remove(&key) {
            slots.push(slot);
        }
    }
    let Some(host) = host_of(scope, cid) else { return };
    for slot in slots {
        let slot = v8::Integer::new_from_unsigned(scope, slot).into();
        if call(scope, host, crate::subresource_obtain::H_SCRIPT_FORGET, &[slot]).is_err() {
            return;
        }
    }
}

// ── a modulepreload's entry ──

// The number of the graph of a modulepreload of `url` (HTML "fetch a modulepreload module script graph"): its document's
// module map's entry of the URL and the module type its `as` names (`destination`), fetched as the link is processed — in
// parallel, a slot of the host's, landing as late as its server took — with its request plan `plan`, the nonce of the link
// `el` and its `integrity` (none: the import map's), its Resource Timing entry the link's (`kind`); one the map has, or is fetching, taken as it
// is. Its link's event once it lands (`preload_loaded`): none of its descendants fetched, as HTML leaves them optional.
// None where it could not begin.
#[allow(clippy::too_many_arguments)]
pub(crate) fn preload_begin(
    scope: &mut v8::PinScope<'_, '_>,
    cid: i32,
    host: v8::Local<'_, v8::Function>,
    el: crate::dom::NodeId,
    url: String,
    (plan, integrity): (u32, Option<String>),
    destination: &str,
    kind: u32,
) -> Result<Option<u32>, Terminated> {
    keep_host(scope, cid, host);
    let key = (url, ModuleType::of_destination(destination));
    let began = realm(scope, cid).event_loop.now();
    let options = Options { plan, nonce: nonce_of_element(realm(scope, cid), el) };
    let allowed = ensure_fetch(scope, cid, &key, &options, None, integrity, began, kind, false)?;
    let Some(gid) = new_graph(scope, cid, Root::Entry(key.clone()), vec![(key.clone(), began)]) else { return Ok(None) };
    if let Some(graph) = map_of(scope, cid).and_then(|map| map.graphs.iter_mut().find(|g| g.id == gid)) {
        graph.single = true;
        if !allowed {
            graph.refused.insert(key);
        }
    }
    Ok(Some(gid))
}
// Whether the modulepreload `gid`'s module script was had (its link's `load`; else its `error`) — its graph let go of, its
// entry the map's.
pub(crate) fn preload_loaded(scope: &mut v8::PinScope<'_, '_>, cid: i32, gid: u32) -> bool {
    let _ = advance(scope, cid, gid, false);
    let loaded = map_of(scope, cid).and_then(|map| {
        let graph = map.graphs.iter().find(|g| g.id == gid)?;
        let Root::Entry(key) = &graph.root else { return None };
        Some(graph.waiting.is_empty() && !graph.refused.contains(key) && matches!(map.entries.get(key), Some(Entry::Ready(..))))
    });
    drop_graph(scope, cid, gid, false);
    loaded == Some(true)
}

// The numbers of the realm's modulepreloads whose fetches its document's abort cancelled (HTML "abort a document": a
// network error at once) — each graph let go of, its fetch with it where no other graph waits on it; `preload_loaded`
// none of them.
pub(crate) fn preloads_abort(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Vec<u32> {
    let gids: Vec<u32> = map_of(scope, cid).map(|map| map.graphs.iter().filter(|g| g.single).map(|g| g.id).collect()).unwrap_or_default();
    for &gid in &gids {
        drop_graph(scope, cid, gid, true);
    }
    gids
}

// ── its result ──

// What a graph came to (HTML "fetch the descendants of and link", onComplete): what failed it first (`Graph::failed`) —
// null for a module that could not be fetched, else its error to rethrow; else its root's record, and the links of each
// module the host is to link that it has not had yet — `[root, base, [specifier, record, …], base, […], …]`.
enum Outcome {
    Null,
    Rethrow(Rethrow),
    Linked(u32, Vec<(String, Vec<(String, u32)>)>),
}
fn outcome(map: &mut ModuleMap, gid: u32) -> Option<Outcome> {
    let gi = map.graphs.iter().position(|g| g.id == gid)?;
    if let Some(failed) = map.graphs[gi].failed.take() {
        return Some(failed);
    }
    let root = match &map.graphs[gi].root {
        Root::Entry(key) => Some(key.clone()),
        Root::Inline(_) => None,
    };
    let mut seen: HashSet<Key> = root.iter().cloned().collect();
    let mut pending = vec![root];
    let (mut root_record, mut links, mut marked) = (None, Vec::new(), Vec::new());
    // (…depth first from its root, each module once: a module's own error first, then its requests in turn)
    while let Some(key) = pending.pop() {
        let script = match &key {
            None => match &map.graphs[gi].root {
                Root::Inline(script) => script,
                Root::Entry(_) => return Some(Outcome::Null),
            },
            Some(key) => match map.entries.get(key) {
                Some(Entry::Ready(script, _)) => script,
                _ => return Some(Outcome::Null),
            },
        };
        if let Some(error) = &script.parse_error {
            return Some(Outcome::Rethrow(error.clone()));
        }
        root_record.get_or_insert(script.record);
        let children = script.resolved.clone().and_then(Result::ok).unwrap_or_default();
        // (…an inline root's links each time: every inline module of a document is named by its base URL)
        if key.is_none() || !script.linked {
            let requests = script.requests.iter().zip(&children).map(|((specifier, _), child)| {
                let record = match map.entries.get(child) {
                    Some(Entry::Ready(child, _)) => child.record,
                    _ => 0,
                };
                (specifier.clone(), record)
            });
            let requests: Vec<_> = requests.collect();
            if !requests.is_empty() {
                links.push((script.base.clone(), requests));
            }
            marked.extend(key.clone());
        }
        for child in children.into_iter().rev() {
            if seen.insert(child.clone()) {
                pending.push(Some(child));
            }
        }
    }
    for key in marked {
        if let Some(Entry::Ready(script, _)) = map.entries.get_mut(&key) {
            script.linked = true;
        }
    }
    Some(Outcome::Linked(root_record.unwrap_or(0), links))
}
fn outcome_value<'s>(scope: &mut v8::PinScope<'s, '_>, outcome: Outcome) -> v8::Local<'s, v8::Value> {
    match outcome {
        Outcome::Null => v8::null(scope).into(),
        Outcome::Rethrow(e) => {
            let items = [
                text(scope, &e.name),
                text(scope, &e.message),
                crate::subresource_obtain::text_or_null(scope, e.filename.as_deref()),
                e.lineno.map_or_else(|| v8::null(scope).into(), |l| v8::Integer::new(scope, l).into()),
                e.once.map_or_else(|| v8::null(scope).into(), |n| v8::Integer::new_from_unsigned(scope, n).into()),
            ];
            let error = v8::Array::new_with_elements(scope, &items);
            v8::Array::new_with_elements(scope, &[error.into()]).into()
        }
        Outcome::Linked(root, links) => {
            let mut items: Vec<v8::Local<v8::Value>> = vec![v8::Integer::new_from_unsigned(scope, root).into()];
            for (base, requests) in links {
                items.push(text(scope, &base));
                let mut pairs = Vec::with_capacity(requests.len() * 2);
                for (specifier, record) in requests {
                    pairs.push(text(scope, &specifier));
                    pairs.push(v8::Integer::new_from_unsigned(scope, record).into());
                }
                items.push(v8::Array::new_with_elements(scope, &pairs).into());
            }
            v8::Array::new_with_elements(scope, &items).into()
        }
    }
}

// __dom.moduleGraphResult(gid) -> what the graph `gid` came to, its every module in — taken: null where a module could not
// be fetched (or there is no such graph); `[[name, message, filename, lineno, kept]]`, its error to rethrow (`kept` the
// number of one its module script keeps, `Rethrow::once`); else `[root, base, [specifier, record, …], …]`, its root's record and the
// links the host is to link it by (`outcome`).
fn module_graph_result_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let gid = args.get(0).uint32_value(scope).unwrap_or(0);
    let cid = realm_id(scope);
    let _ = advance(scope, cid, gid, true);
    let outcome = map_of(scope, cid).and_then(|map| outcome(map, gid)).unwrap_or(Outcome::Null);
    drop_graph(scope, cid, gid, false);
    let value = outcome_value(scope, outcome);
    rv.set(value);
}

// __dom.moduleImportBegin(specifier, type, referring, host) -> the number of the graph an `import()` of `specifier`
// begins (HTML HostLoadImportedModule) — its module type the one its `type` import attribute names (null: none), made by
// code whose record carries the referring script `referring` (`referring_number`; 0: none, an event handler's, the
// client's) — a script's, or code an `eval` or a `Function` of it made, which has it of that script (ECMA-262's
// ScriptOrModule of such code: V8's, as long as no other script's code of the same text is handed it — `key_generated_code`)
// — fetched with that script's fetch options and resolved against its base URL (with none,
// the realm's document's base URL, a worker's its own URL) — in
// parallel, each module landing as late as its server took, whatever the host awaits it with (`moduleGraphDue`,
// `moduleGraphFetched`, `moduleGraphResult`); or `[[name, message, …]]`, its error to reject it with at once: a specifier
// that resolves to none, a `type` no module type is (both a TypeError).
fn module_import_begin_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let specifier = args.get(0).to_rust_string_lossy(scope);
    let type_attribute = string_arg(scope, args.get(1));
    let referring = args.get(2).integer_value(scope).unwrap_or(0);
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(3)) else { return };
    let cid = realm_id(scope);
    keep_host(scope, cid, host);
    let arena = realm(scope, cid);
    let doc = arena.realm_document(cid);
    // (…the realm's own: a window's document's base URL, a worker's URL)
    let client_base = match doc {
        Some(doc) => arena.document_base_url(doc),
        None => arena.location.href().to_owned(),
    };
    let defaults = Options::default_of(arena, doc);
    // (…referred by its base URL, HostLoadImportedModule's referrer)
    let (options, base, referrer) = match referring_script(referring) {
        Some((plan, base)) => (Options { plan, nonce: nonce_of(scope, cid, referring) }, base.clone(), Some(base)),
        None => (defaults, client_base, None),
    };
    let Some(map) = map_of(scope, cid) else { return };
    let css = doc.is_some();
    let Some(ty) = ModuleType::of_request(type_attribute.as_deref(), css) else {
        let error = Rethrow::type_error(format!("\"{specifier}\" is imported with a type that is no module type"));
        let value = outcome_value(scope, Outcome::Rethrow(error));
        return rv.set(value);
    };
    let Some(url) = map.resolve(&specifier, &base) else {
        let value = outcome_value(scope, Outcome::Rethrow(unresolved(&specifier)));
        return rv.set(value);
    };
    let key = (url, ty);
    let had = map.entries.get(&key).is_some_and(|e| matches!(e, Entry::Ready(..)));
    let now = realm(scope, cid).event_loop.now();
    let Ok(allowed) = ensure_fetch(scope, cid, &key, &options, referrer.as_deref(), None, now, 0, false) else { return };
    if let Some(gid) = new_graph(scope, cid, Root::Entry(key.clone()), vec![(key.clone(), now)]) {
        if let Some(graph) = map_of(scope, cid).and_then(|map| map.graphs.iter_mut().find(|g| g.id == gid)) {
            graph.fetched = !had;
            if !allowed {
                graph.refused.insert(key);
            }
        }
        rv.set_uint32(gid);
    }
}
// __dom.moduleGraphFetched(gid) -> whether the graph `gid` waited on a fetch (`Graph::fetched`) — as far as it has gone on.
fn module_graph_fetched_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let gid = args.get(0).uint32_value(scope).unwrap_or(0);
    let cid = realm_id(scope);
    let fetched = map_of(scope, cid).and_then(|map| map.graphs.iter().find(|g| g.id == gid)).is_some_and(|g| g.fetched);
    rv.set_bool(fetched);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_type_is_a_module_type_html_allows() {
        assert_eq!(ModuleType::of_request(None, true), Some(ModuleType::JavaScript));
        assert_eq!(ModuleType::of_request(Some("json"), true), Some(ModuleType::Json));
        assert_eq!(ModuleType::of_request(Some("css"), true), Some(ModuleType::Css));
        assert_eq!(ModuleType::of_request(Some("css"), false), None);
        assert_eq!(ModuleType::of_request(Some("text"), true), Some(ModuleType::Text));
        assert_eq!(ModuleType::of_request(Some("javascript-or-wasm"), true), None);
        assert_eq!(ModuleType::of_request(Some("JSON"), true), None);
        assert_eq!(ModuleType::of_code(1), ModuleType::Json);
    }
}

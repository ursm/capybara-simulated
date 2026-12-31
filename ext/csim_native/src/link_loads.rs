// The loads of a document's `<link>`s and `<style>`s — HTML "fetch and process the linked resource" and "update a style
// block": what each load fetches and when, its load task's verdict, the `@import` tree a style sheet waits on, the
// style sheet it blocks scripts with — each a task of its own, which the bindings queue and run (`linkLoadNext`), and
// whose steps they take as the engine answers them: fire `load` or `error`, rebuild the cascade, flush the module loader's
// Resource Timing entries, let the scripts a style sheet blocked go on, queue the next task (bridge.entry.js
// `linkLoadSteps`). What it obtains is link_resource.rs's, how subresource_obtain.rs's, a sheet's fetch sheet_fetch.rs's.

use rustc_hash::FxHashMap;

use crate::dom::{nid_arg, realm, realm_id, NodeId};
use crate::font_files::Terminated;
use crate::link_resource::{Plan, OBTAINS_MODULEPRELOAD, OBTAINS_PREFETCH, OBTAINS_STYLESHEET, PLAN_FAIL, PLAN_FETCH};
use crate::subresource_obtain::SchemeBody;
use crate::subresource_plan::PLAN_REQUEST;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "linkLoadBegin", link_load_begin_op);
    crate::dom::register(scope, ns, "styleLoadBegin", style_load_begin_op);
    crate::dom::register(scope, ns, "linkLoadNext", link_load_next_op);
    crate::dom::register(scope, ns, "sheetLoadsAbort", sheet_loads_abort_op);
    crate::dom::register(scope, ns, "modulePreloadsAbort", module_preloads_abort_op);
}

// The steps the bindings take, in order (constants.js `LINK_LOAD_*`): fire `load` (`[FIRE, el, true]`) or `error` at the
// element; rebuild the cascade; end the style sheet `seq` the element blocks scripts with (`[END_BLOCK, el, seq]`:
// bridge.entry.js `endScriptBlockingSheet`); queue the task `id` `delay` ms on (`[QUEUE, id, delay]`), or under a load
// gate of the element's (`[QUEUE_GATED, el, id, delay, holds]`: the document's load waits for it, `holds` however late).
const FIRE: u32 = 0;
const REBUILD: u32 = 1;
const END_BLOCK: u32 = 2;
const QUEUE: u32 = 3;
const QUEUE_GATED: u32 = 4;
pub(crate) enum Action {
    Fire(NodeId, bool),
    Rebuild,
    EndBlock(NodeId, u32),
    Queue(u32, f64),
    QueueGated(NodeId, u32, f64, bool),
}

// A realm's loads: each queued task by its number — a task run twice (its document's abort ran it at once, its own time
// came later) finds nothing the second time — and the task of each style sheet owner whose fetch, or whose `@import`s,
// are under way, the one it queued last: another, a later update's, superseded, runs to nothing (Chrome and Firefox fire
// the one `load`, rv-sh-probe `q03_href_change`, `q10_crossorigin`).
#[derive(Default)]
pub(crate) struct LinkLoads {
    next: u32,
    tasks: FxHashMap<u32, Task>,
    owners: FxHashMap<NodeId, u32>,
    prefetches: Vec<Prefetch>,
}
// A prefetch under way — of its document, URL and request — the link whose fetch it is, and the links of the same that came
// after it began, whose `load` or `error` its response is too: one request and one Resource Timing entry (Chrome 159 and
// Firefox 162, 2026-12-30), where HTML has every link make its own. (…of another `integrity` too, each the event of the first's:
// Firefox; Chrome checks none of a prefetch)
struct Prefetch {
    key: PrefetchKey,
    link: NodeId,
    joined: Vec<NodeId>,
}
#[derive(PartialEq)]
struct PrefetchKey {
    doc: Option<NodeId>,
    url: String,
    request: u32,
}
impl LinkLoads {
    // The link `el` leaves the prefetch it waits for — the one of its own to go on for the first of those that joined it, which is
    // answered.
    fn leave_prefetch(&mut self, el: NodeId) -> Option<NodeId> {
        for prefetch in &mut self.prefetches {
            prefetch.joined.retain(|&joined| joined != el);
        }
        let at = self.prefetches.iter().position(|p| p.link == el)?;
        if self.prefetches[at].joined.is_empty() {
            self.prefetches.remove(at);
            return None;
        }
        let next = self.prefetches[at].joined.remove(0);
        self.prefetches[at].link = next;
        for task in self.tasks.values_mut().filter(|t| t.el == el && matches!(t.step, Step::Link(_))) {
            task.el = next;
        }
        Some(next)
    }
    // Whether the style sheet owner `el`'s fetch, or its `@import`s', are under way.
    pub(crate) fn holds(&self, el: NodeId) -> bool {
        self.owners.contains_key(&el)
    }
    // Its page gone: what its tasks were for gone with it, a task still queued running to nothing — its numbers going on
    // from where they were, which none of the next page's takes — and the graphs of the modulepreloads still landing,
    // which their tasks would have let go of, for the caller to drop (module_map.rs `drop_graph`).
    pub(crate) fn forget(&mut self) -> Vec<u32> {
        self.owners.clear();
        self.prefetches.clear();
        self.tasks.drain().filter_map(|(_, t)| if let Step::ModulePreload(gid) = t.step { gid } else { None }).collect()
    }
}
struct Task {
    el: NodeId,
    // (…the number of the style sheet it blocks scripts with, 0 for none: its task's end ends it)
    blocking: u32,
    // (…an owner's: one `LinkLoads::owners` may supersede)
    owned: bool,
    step: Step,
    // (…a `Link` header's link, in no document: what keeps its element till then — link_header.rs)
    held: Option<Held>,
}
type Held = v8::cppgc::Persistent<crate::node_handle::NodeHandle>;
enum Step {
    // A link's load task.
    Link(Box<LinkLoad>),
    // An owner's `@import` tree's next level landing.
    Imports,
    // A `<style>`'s load, its sheet importing nothing — or its `error`, where it has none.
    Style(bool),
    // A modulepreload's graph landing — none where it could not begin, its `error` all the same.
    ModulePreload(Option<u32>),
}
// What a link's load task fetches, as its load was planned.
struct LinkLoad {
    plan: Plan,
    // (…its consumer kind, J_LINK and what it obtains, and its request's plan as its fetch was planned)
    kind: u32,
    planned: u32,
    href: Option<String>,
    // (…its integrity metadata as it was planned — a change of it after is no trigger to fetch again — a style sheet's
    // the one its cascade reads with, sheet_fetch.rs `owner_integrity`)
    integrity: String,
    // (…a preload's plan, the latest as its load was planned: a later plan superseded it, its task fires nothing — the
    // latest's fires the link's one event, as Chrome does)
    preload_plan: Option<u32>,
    // (…the fetch of a style sheet begun as it was planned, its URL and request plan then)
    fetch: Option<(String, u32)>,
    // (…what the `blob:` URL of a link named as it was planned — its request's blob URL entry, whatever is revoked since —
    // none in it for a URL that named nothing)
    blob: Option<Option<SchemeBody>>,
}

fn loads_of(arena: &mut crate::dom::RealmArena, cid: i32) -> Option<&mut LinkLoads> {
    arena.realm_state_mut(cid).map(|s| &mut s.link_loads)
}
// A new task of realm `cid`'s, its number — and, an owner's, the one its element owns.
fn queue_task(scope: &mut v8::PinScope<'_, '_>, cid: i32, task: Task) -> u32 {
    let Some(loads) = loads_of(realm(scope, cid), cid) else { return 0 };
    loads.next += 1;
    let id = loads.next;
    if task.owned {
        loads.owners.insert(task.el, id);
    }
    loads.tasks.insert(id, task);
    id
}

// __dom.linkLoadBegin(el, host) -> the steps (`LINK_LOAD_*`) of the `<link>` `el`'s load as its link is processed — none
// for a disconnected one: its attributes set before it is inserted, connecting it is what obtains its resource.
fn link_load_begin_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(el), Ok(host)) = (nid_arg(scope, &args, 0), v8::Local::<v8::Function>::try_from(args.get(1))) else { return };
    let cid = realm_id(scope);
    let mut steps = Vec::new();
    crate::render_blocking::process_expect(scope, cid, el, false);
    if !crate::dom::dom(scope).arena.is_connected(el) || link_begin(scope, cid, host, el, false, None, &mut steps).is_ok() {
        rv.set(steps_value(scope, &steps));
    }
}
// …a `<link rel=preload>`'s the parser inserts, its fetch planned alone — none for any other element.
pub(crate) fn preload_inserted(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, el: NodeId) -> Result<(), Terminated> {
    let preload = |n: &crate::dom::NodeData| n.is_html_named("link") && crate::token_list::link_types(n.plain_attr("rel").unwrap_or("")) & crate::token_list::LINK_PRELOAD != 0;
    if !realm(scope, cid).get(el).is_some_and(preload) || !crate::dom::dom(scope).arena.is_connected(el) {
        return Ok(());
    }
    link_begin(scope, cid, host, el, true, None, &mut Vec::new())
}
// …and the steps of a link a `Link` header has (link_header.rs), of the element `el` made for it, `held`, which no document
// has: its resource obtained as a `<link>`'s is, no event told of it.
pub(crate) fn header_link_begin(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, (el, held): (NodeId, Held), steps: &mut Vec<Action>) -> Result<(), Terminated> {
    link_begin(scope, cid, host, el, false, Some(held), steps)
}
fn link_begin(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, el: NodeId, early: bool, mut held: Option<Held>, steps: &mut Vec<Action>) -> Result<(), Terminated> {
    realm(scope, cid).load_begins(cid, el);
    // (…what it prefetched before given up, or left to the links that wait for it too)
    match loads_of(realm(scope, cid), cid).and_then(|loads| loads.leave_prefetch(el)) {
        Some(next) => crate::subresource_obtain::prefetch_passed(realm(scope, cid), el, next),
        None => crate::subresource_obtain::landing_dropped(scope, cid, el),
    }
    // What the link obtains, and whether it fetches at all (link_resource.rs `link_plan`): nothing for a disabled one, a
    // modulepreload's or a preload's whose `media` does not match (until a change of it does), a preload's whose `as`
    // names no preload destination, one with no `href`; a modulepreload whose `as` names no module fails without a
    // fetch. (…a style sheet's load under way runs to nothing where it fetches no more — Firefox `dcl dis load`, rv-sh-probe
    // `q06_disabled_mid`, `q05_rel_toggle`; Chrome fires its `load` all the same)
    // (…nor one whose `href` names no URL: HTML "create a link request" makes none, and nothing is processed of it, no
    // event fired — Firefox 162; Chrome 159 fires `error`)
    let plan = crate::link_resource::link_plan_here(scope, cid, el);
    let doc = crate::node_handle::node_document_of(scope, el);
    let href = href_of(scope, cid, el, &plan);
    if (plan.verdict != PLAN_FAIL && plan.verdict != PLAN_FETCH) || !names_a_url(scope, doc, href.as_deref()) {
        if let Some(loads) = loads_of(realm(scope, cid), cid) {
            loads.owners.remove(&el);
        }
        return Ok(());
    }
    let fetches = plan.verdict == PLAN_FETCH;
    let stylesheet = plan.obtains & OBTAINS_STYLESHEET != 0;
    let modulepreload = plan.obtains & OBTAINS_MODULEPRELOAD != 0;
    let preload = plan.preload_destination.is_some();
    // (…requested as the link's document is now, whenever its fetch runs — subresource_plan.rs `plan`: its mode and
    // credentials by its `crossorigin`; its `referrerpolicy`, else the policy its document had as it was inserted, none
    // set then the default, whatever a later `<meta>` sets)
    let kind = crate::subresource_judge::J_LINK | (plan.obtains << 8);
    let planned = crate::subresource_plan::plan_in(realm(scope, cid), kind, Some(el), doc, None);
    let arena = realm(scope, cid);
    let attr_integrity = arena.get(el).and_then(|n| n.plain_attr("integrity")).map(str::to_owned);
    let integrity = if stylesheet { crate::sheet_fetch::owner_integrity(arena, el) } else { attr_integrity.clone().unwrap_or_default() };
    // A preload's fetch is one its consumers may need before its task runs: planned now, its entry in its document's map
    // pending — a consumer that finds it runs it then — the task its event's alone, as the preload's fetch begins as its
    // link is processed (HTML `preload`; subresource_obtain.rs `link_preload_plan`). The parser's is planned as the parser
    // inserts it (`early`), before its connection steps come — a consumer it inserts next takes it.
    if fetches && preload {
        let request = as_it_begins(scope, cid, planned, el, kind);
        let url = url_of(scope, doc, href.as_deref());
        if let Some(doc) = doc {
            crate::subresource_obtain::link_preload_plan(scope, cid, host, (el, doc), url, kind, (request, integrity.clone()), early)?;
        }
    }
    if early {
        return Ok(());
    }
    if fetches && plan.obtains == OBTAINS_PREFETCH && held.is_none() {
        let key = PrefetchKey { doc, url: url_of(scope, doc, href.as_deref()), request: as_it_begins(scope, cid, planned, el, kind) & PLAN_REQUEST };
        if joins_prefetch(scope, cid, el, key) {
            return Ok(());
        }
    }
    let preload_plan = if preload { crate::subresource_obtain::link_preload_id(realm(scope, cid), el) } else { None };
    // (…a style sheet's fetch begun now, in parallel — HTML "fetch and process the linked resource" — its load task as late
    // as its server took, which the document's load waits for (sheet_fetch.rs `fetch_begin`): what a timer inserts as the
    // parser waits on a script loads after that script where its server takes longer, Chrome and Firefox `t0 b.js-ran inl
    // dcl css`, rv-end-probe `a08_sheet_during`)
    let fetch = if stylesheet && fetches {
        let url = url_of(scope, doc, href.as_deref());
        Some((url, as_it_begins(scope, cid, planned, el, kind)))
    } else {
        None
    };
    let blob = if fetches && (stylesheet || !modulepreload) {
        let url = url_of(scope, doc, href.as_deref());
        let named = crate::fetch_rules::fetch_route(&url, 0, "") == crate::fetch_rules::ROUTE_BLOB;
        if named { Some(crate::subresource_obtain::scheme_response(scope, host, &url)?) } else { None }
    } else {
        None
    };
    let due = match &fetch {
        Some((url, request)) => {
            for other in crate::sheet_fetch::fetches_elsewhere_cancel(scope, cid, el)? {
                if let Some(loads) = loads_of(realm(scope, cid), other) {
                    loads.owners.remove(&el);
                }
            }
            let scanned = crate::script_fetch::parser_input_scanned(scope, cid);
            crate::sheet_fetch::fetch_begin(scope, cid, host, el, url, *request, scanned)?
        }
        None => 0.0,
    };
    // (…a `blob:` URL's style sheet made now, of what it names now)
    if stylesheet && blob.is_some() {
        crate::sheet_feed::owner_sheet(scope, cid, host, el)?;
    }
    // (…as late as its server took: `due`)
    let delay = due;
    // (…a modulepreload's fetch begun now, as the link is processed — HTML "fetch and process the linked resource" — its
    // document's module map's entry, in parallel, as late as its server takes, whose module a module script prepared after
    // it takes (module_map.rs `preload_begin`); its event the task's, once the entry lands — its integrity metadata its
    // `integrity` attribute's, an empty one none, of none the import map's) — a link that is a stylesheet too goes on to
    // its style sheet's load as well, each link type processed (Chrome: the modulepreload's `error`, the sheet's `load`)
    // (…one whose `as` names no module failing at once, no fetch — a stylesheet's plan fetches whatever its `as`)
    if modulepreload && fetches {
        let gid = match plan.module_destination {
            Some(destination) => {
                let url = url_of(scope, doc, href.as_deref());
                let request = as_it_begins(scope, cid, planned, el, kind);
                let integrity = attr_integrity.map(|_| integrity.clone());
                crate::module_map::preload_begin(scope, cid, host, el, url, (request, integrity), destination, kind)?
            }
            None => None,
        };
        let id = queue_task(scope, cid, Task { el, blocking: 0, owned: false, step: Step::ModulePreload(gid), held: held.take() });
        steps.push(Action::Queue(id, 0.0));
        if !stylesheet {
            return Ok(());
        }
    }
    // (…a style sheet that blocks scripts blocks them until its task has run)
    let blocking = crate::script_lists::sheet_queued(realm(scope, cid), cid, el, true, delay);
    // (…none the document's load waits for of a preload, a modulepreload or a prefetch: HTML "A user agent must not delay
    // the load event for this link type" — Chrome and Firefox `load … pre:l`, csim-bench rv-r13-probe `r3_pre2`,
    // `r3_mpreload`; a style sheet's holding it however late it is — one whose server takes its time too: HTML "delay the
    // load event" until it is processed, WPT html/dom/render-blocking/remove-attr-stylesheet-link-keeps-blocking.html)
    let holds = fetch.is_some();
    let load = LinkLoad { plan, kind, planned, href, integrity, preload_plan, fetch, blob };
    let owned = load.fetch.is_some();
    if owned {
        crate::render_blocking::sheet_under_way(scope, cid, el);
    }
    let id = queue_task(scope, cid, Task { el, blocking, owned, step: Step::Link(Box::new(load)), held });
    // (…a task, not a microtask, whatever its delay: a parse-time microtask checkpoint would fire its `load` mid-parse —
    // before the rest of the document, the element its sheet styles, was parsed (render-blocking
    // script-inserted-stylesheet-link))
    steps.push(if stylesheet { Action::QueueGated(el, id, delay, holds) } else { Action::Queue(id, delay) });
    Ok(())
}

// Whether the prefetch of `key` that the link `el` asks for is under way for another link in the document, which has its
// answer then; else it is this one's.
fn joins_prefetch(scope: &mut v8::PinScope<'_, '_>, cid: i32, el: NodeId, key: PrefetchKey) -> bool {
    let of = loads_of(realm(scope, cid), cid).and_then(|loads| loads.prefetches.iter().position(|p| p.key == key).map(|at| (at, loads.prefetches[at].link)));
    let connected = of.is_some_and(|(_, link)| crate::dom::dom(scope).arena.is_connected(link));
    let arena = realm(scope, cid);
    let Some(loads) = loads_of(arena, cid) else { return false };
    match of.filter(|_| connected) {
        Some((at, _)) => loads.prefetches[at].joined.push(el),
        None => {
            loads.prefetches.push(Prefetch { key, link: el, joined: Vec::new() });
            // (…each fetch of its an entry of its own, but one its load task is yet to make)
            if !loads.tasks.values().any(|t| t.el == el) {
                arena.link_timings.remove(&el);
            }
        }
    }
    connected
}
// The prefetch of the link `el` over: the links whose event it is, `el` among them — one moved into another document has it there
// too, beside that of the prefetch it made as it came: HTML's, Chrome 159 telling it of the later alone and Firefox 162 of none.
pub(crate) fn prefetch_over(scope: &mut v8::PinScope<'_, '_>, cid: i32, el: NodeId) -> Vec<NodeId> {
    let prefetch = loads_of(realm(scope, cid), cid).and_then(|loads| {
        let at = loads.prefetches.iter().position(|p| p.link == el)?;
        Some(loads.prefetches.remove(at))
    });
    let joined = prefetch.map_or_else(Vec::new, |p| p.joined);
    std::iter::once(el).chain(joined).filter(|&el| realm(scope, cid).is_connected(el)).collect()
}

// __dom.styleLoadBegin(el, host) -> the steps (`LINK_LOAD_*`) of the `<style>` `el`'s load for the sheet it has — HTML "update a
// style block": its critical subresources obtained, a load task queued, for every CSS `<style>` and every update of one
// (a non-CSS one has no sheet, so no load event) — none where its sheet's `load` is queued already (element_flags.rs
// `STYLE_LOAD_FIRED`): its sheet made, the parse that makes it asking for its `@import`s, each fetched in parallel from
// now (sheet_feed.rs `imports_due`), its load task as late as the last of them comes in, a failed one its `error`
// (Chrome and Firefox `serr`, rv-sh-probe `q11_import_fail`); a block that imports nothing has no critical subresource,
// its load the next task's — and one its document's content security policy refuses has no sheet, its `error` the next
// task's (sheet_fetch.rs `sheet_refused`): HTML returns there and says nothing of an event; Chrome 159 fires `error`, as
// WPT content-security-policy/style-src/style-src-error-event-fires.html asks, and Firefox 162 none.
fn style_load_begin_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(el), Ok(host)) = (nid_arg(scope, &args, 0), v8::Local::<v8::Function>::try_from(args.get(1))) else { return };
    let cid = realm_id(scope);
    let mut steps = Vec::new();
    if style_begin(scope, cid, host, el, &mut steps).is_ok() {
        rv.set(steps_value(scope, &steps));
    }
}
fn style_begin(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, el: NodeId, steps: &mut Vec<Action>) -> Result<(), Terminated> {
    use crate::element_flags::STYLE_LOAD_FIRED;
    let arena = &mut crate::dom::dom(scope).arena;
    let Some(n) = arena.get_mut_quietly(el).filter(|n| n.element_flags & STYLE_LOAD_FIRED == 0 && crate::sheet_owners::style_is_css(n)) else { return Ok(()) };
    n.element_flags |= STYLE_LOAD_FIRED;
    arena.load_begins(cid, el);
    // (…refused as it is updated, whatever reads its sheet first)
    crate::sheet_fetch::sheet_refused(scope, cid, el, None);
    let due = crate::sheet_feed::imports_due(scope, cid, host, el)?;
    // (…blocking scripts, where it does, until its `@import`s are in — its load task — and no longer at all where it has
    // none)
    let blocking = crate::script_lists::sheet_queued(realm(scope, cid), cid, el, due.is_some(), due.unwrap_or(0.0));
    if let Some(due) = due {
        queue_imports(scope, cid, el, due, blocking, steps);
        crate::render_blocking::sheet_under_way(scope, cid, el);
    } else {
        // (…an earlier update's import task superseded, its tree let go of)
        let arena = realm(scope, cid);
        if let Some(loads) = loads_of(arena, cid) {
            loads.owners.remove(&el);
        }
        crate::sheet_fetch::imports_forget(arena, cid, el);
        let ok = !crate::sheet_fetch::request_of(arena, el).made_none;
        if blocking != 0 {
            steps.push(Action::EndBlock(el, blocking));
        }
        let id = queue_task(scope, cid, Task { el, blocking: 0, owned: false, step: Step::Style(ok), held: None });
        steps.push(Action::QueueGated(el, id, 0.0, false));
    }
    Ok(())
}

// The owner `el`'s `@import` tree in — its sheet's critical subresources — as a task `due` ms on, each level of it landed
// and handed to the style engine as one runs, the next level's a task as late as its servers took (sheet_fetch.rs
// `imports_land`), the style sheet it blocks scripts with (`blocking`) told how late, its `load` or `error` once all of it
// is in; the document's load waiting for it however late.
fn queue_imports(scope: &mut v8::PinScope<'_, '_>, cid: i32, el: NodeId, due: f64, blocking: u32, steps: &mut Vec<Action>) {
    if blocking != 0 {
        crate::script_lists::sheet_queued(realm(scope, cid), cid, el, true, due);
    }
    let id = queue_task(scope, cid, Task { el, blocking, owned: true, step: Step::Imports, held: None });
    steps.push(Action::QueueGated(el, id, due, true));
}

// __dom.linkLoadNext(id, host) -> the steps (`LINK_LOAD_*`) of the load task `id` as it runs: none for one that ran, or that a
// later one of its element's superseded — whose style sheet blocking scripts its successor's to end, or its own, where
// none succeeded it (an update that fetches nothing).
fn link_load_next_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(1)) else { return };
    let cid = realm_id(scope);
    let mut steps = Vec::new();
    if next(scope, cid, host, id, &mut steps).is_ok() {
        rv.set(steps_value(scope, &steps));
    }
}
fn next(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, id: u32, steps: &mut Vec<Action>) -> Result<(), Terminated> {
    let Some(loads) = loads_of(realm(scope, cid), cid) else { return Ok(()) };
    let Some(task) = loads.tasks.remove(&id) else { return Ok(()) };
    if !task.owned || loads.owners.get(&task.el) == Some(&id) {
        let (el, owned) = (task.el, task.owned);
        if owned {
            loads.owners.remove(&el);
        }
        run(scope, cid, host, id, task, steps)?;
        // (…its sheet in, ahead of its `load`, which may have it load another)
        let arena = realm(scope, cid);
        if owned && !loads_of(arena, cid).is_some_and(|loads| loads.holds(el)) {
            arena.unblock_rendering(cid, el);
        }
        return Ok(());
    }
    if loads.owners.contains_key(&task.el) {
        return Ok(());
    }
    if task.blocking != 0 {
        steps.push(Action::EndBlock(task.el, task.blocking));
    }
    // (…its fetch in for no one: a later load of the same URL makes its own)
    crate::sheet_fetch::forget_flight(scope, cid, host, task.el)
}
fn run(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, id: u32, task: Task, steps: &mut Vec<Action>) -> Result<(), Terminated> {
    let Task { el, blocking, step, held, .. } = task;
    let connected = |scope: &mut v8::PinScope<'_, '_>| crate::dom::dom(scope).arena.is_connected(el);
    match step {
        Step::Link(load) => {
            // (…its fetch cancelled by its document's abort: a network error, its `error` — Chrome and Firefox `stopped
            // csserr`, rv-r13-probe `s4_stopwait`)
            let landed = match &load.fetch {
                Some((url, request)) => crate::sheet_fetch::fetch_land(scope, cid, host, el, url, *request)?,
                None => true,
            };
            let imports = if landed {
                link_task(scope, cid, host, el, (&load, held.is_some()), steps)?
            } else {
                steps.push(Action::Fire(el, false));
                None
            };
            // (…its sheet's `@import`s, its critical subresources, fetched in parallel as its sheet was made: its `load` —
            // and the scripts it blocks, the document's load — once the last of them is in)
            match imports {
                Some(due) => queue_imports(scope, cid, el, due, blocking, steps),
                None if blocking != 0 => steps.push(Action::EndBlock(el, blocking)),
                None => {}
            }
        }
        Step::Imports => match crate::sheet_fetch::imports_land(scope, cid, host, el)? {
            crate::sheet_fetch::TreeLanded::Next(due) => queue_imports(scope, cid, el, due, blocking, steps),
            crate::sheet_fetch::TreeLanded::Done(ok) => {
                // (…none of an owner another document has now, whose own load it is: Chrome and Firefox)
                if connected(scope) && realm(scope, cid).get(el).is_some_and(|n| n.realm == cid) {
                    steps.push(Action::Rebuild);
                    steps.push(Action::Fire(el, ok));
                }
                if blocking != 0 {
                    steps.push(Action::EndBlock(el, blocking));
                }
            }
        },
        Step::Style(ok) => {
            if connected(scope) {
                steps.push(Action::Fire(el, ok));
            }
        }
        Step::ModulePreload(gid) => {
            let due = match gid {
                Some(gid) => crate::module_map::advance_due(scope, cid, gid).ok().flatten().unwrap_or(-1.0),
                None => 0.0,
            };
            if due > 0.0 {
                if let Some(loads) = loads_of(realm(scope, cid), cid) {
                    loads.tasks.insert(id, Task { el, blocking, owned: false, step: Step::ModulePreload(gid), held });
                }
                steps.push(Action::Queue(id, due));
                return Ok(());
            }
            let ok = gid.is_some_and(|gid| crate::module_map::preload_loaded(scope, cid, gid));
            if connected(scope) {
                steps.push(Action::Fire(el, ok));
            }
        }
    }
    Ok(())
}
// A link's load task, its fetch in: what is left of its `@import`s' servers' time, in ms — its `load` once its whole import
// tree is in — or none, its event fired, or none to fire (a disconnected link's, though a style sheet's fetch, begun, files
// its entry: Chrome 159 and Firefox 162; a superseded preload's, a prefetch's that
// a service worker answers, a `Link` header's (`header`), or a hint's whose server took its time: subresource_obtain.rs `link_from_network`, `run_preload`).
fn link_task(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, el: NodeId, (load, header): (&LinkLoad, bool), steps: &mut Vec<Action>) -> Result<Option<f64>, Terminated> {
    let connected = crate::dom::dom(scope).arena.is_connected(el);
    if !connected && !header && load.fetch.is_none() {
        // (…a prefetch other links wait for made for the first of those)
        return match loads_of(realm(scope, cid), cid).and_then(|loads| loads.leave_prefetch(el)) {
            Some(next) => link_task(scope, cid, host, next, (load, header), steps),
            None => Ok(None),
        };
    }
    if load.preload_plan.is_some() && crate::subresource_obtain::link_preload_id(realm(scope, cid), el) != load.preload_plan {
        return Ok(None);
    }
    let mut links = vec![el];
    let ok = load.plan.verdict != PLAN_FAIL && {
        let got = match load.preload_plan {
            Some(_) => crate::subresource_obtain::link_preload_run(scope, cid, host, el)?,
            None => {
                // (…the fetch it began, a style sheet's — its URL and request as they were then — or, another's, as it is
                // now: its URL resolved against its own document's base)
                let doc = crate::node_handle::node_document_of(scope, el);
                let (url, request) = match &load.fetch {
                    Some((url, request)) => (url.clone(), *request),
                    None => (url_of(scope, doc, load.href.as_deref()), as_it_begins(scope, cid, load.planned, el, load.kind)),
                };
                match doc {
                    Some(doc) => {
                        let module_destination = load.plan.module_destination.unwrap_or("");
                        crate::subresource_obtain::link_obtain(scope, cid, host, (el, doc), url, load.kind, (request, load.integrity.clone()), module_destination, load.blob.as_ref())?
                    }
                    None => Some(false),
                }
            }
        };
        let Some(got) = got.filter(|_| connected) else { return Ok(None) };
        links = prefetch_over(scope, cid, el);
        got
    };
    // (…its sheet made now, which asks for its `@import`s — the cascade, made stale as its fetch landed, has it at the next
    // read of style, a `load` listener's)
    let imports = if ok && load.fetch.is_some() { crate::sheet_feed::imports_due(scope, cid, host, el)? } else { None };
    if imports.is_none() {
        steps.extend(links.into_iter().map(|el| Action::Fire(el, ok)));
    }
    Ok(imports)
}

// A request planned as its link's fetch was planned (`planned`), made as the fetch begins: its client and its policy as
// they were then, its mode and credentials by the element's `crossorigin` now.
fn as_it_begins(scope: &mut v8::PinScope<'_, '_>, cid: i32, planned: u32, el: NodeId, kind: u32) -> u32 {
    let doc = crate::node_handle::node_document_of(scope, el);
    let now = crate::subresource_plan::plan_in(realm(scope, cid), kind, Some(el), doc, None);
    (planned & !PLAN_REQUEST) | (now & PLAN_REQUEST)
}
// What the link `el` of `plan` names: its `href` — an image's preload's the source it selects of its `imagesrcset` and that
// (HTML `preload`: "selecting an image source from a source set").
fn href_of(scope: &mut v8::PinScope<'_, '_>, cid: i32, el: NodeId, plan: &Plan) -> Option<String> {
    let n = realm(scope, cid).get(el)?;
    if plan.preload_destination == Some("image") && n.plain_attr("imagesrcset").is_some() {
        return crate::image_requests::select_source(scope, cid, el).map(|(url, _)| url);
    }
    n.plain_attr("href").map(str::to_owned)
}
// Whether `href`, of a link of node document `doc`, names a URL — none does where the `imagesrcset` of one with no `href`
// left no candidate.
fn names_a_url(scope: &mut v8::PinScope<'_, '_>, doc: Option<NodeId>, href: Option<&str>) -> bool {
    href.is_some_and(|href| doc.is_none_or(|doc| crate::dom::dom(scope).arena.parse_document_url(doc, href).is_some()))
}
// The URL a link's `href` names, parsed relative to its node document `doc` — the value as it is where it parses to none.
fn url_of(scope: &mut v8::PinScope<'_, '_>, doc: Option<NodeId>, href: Option<&str>) -> String {
    let href = href.unwrap_or("");
    doc.and_then(|doc| crate::dom::dom(scope).arena.parse_document_url(doc, href)).map_or_else(|| href.to_owned(), |url| url.href().to_owned())
}

// __dom.sheetLoadsAbort(host) -> the load tasks of the sheet owners whose fetches the calling realm's document's abort
// cancels (sheet_fetch.rs `fetches_abort`), in tree order: each a network error at once, not as late as its server would
// have answered — whichever of this and its own time comes first running it.
fn sheet_loads_abort_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(0)) else { return };
    let cid = realm_id(scope);
    let Ok(owners) = crate::sheet_fetch::fetches_abort(scope, cid, host) else { return };
    let ids: Vec<u32> = loads_of(realm(scope, cid), cid).map(|loads| owners.iter().filter_map(|el| loads.owners.get(el).copied()).collect()).unwrap_or_default();
    rv.set(ids_value(scope, &ids));
}
// __dom.modulePreloadsAbort() -> the landing tasks of the realm's modulepreloads whose fetches its document's abort
// cancelled (module_map.rs `preloads_abort`): each its `error` at once (Chrome and Firefox, rvmod `p_mpstop`).
fn module_preloads_abort_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let gids = crate::module_map::preloads_abort(scope, cid);
    let ids: Vec<u32> = loads_of(realm(scope, cid), cid)
        .map(|loads| {
            gids.iter()
                .filter_map(|&gid| loads.tasks.iter().find(|(_, t)| matches!(t.step, Step::ModulePreload(Some(g)) if g == gid)).map(|(&id, _)| id))
                .collect()
        })
        .unwrap_or_default();
    rv.set(ids_value(scope, &ids));
}

fn ids_value<'s>(scope: &mut v8::PinScope<'s, '_>, ids: &[u32]) -> v8::Local<'s, v8::Value> {
    let items: Vec<v8::Local<v8::Value>> = ids.iter().map(|&id| v8::Integer::new_from_unsigned(scope, id).into()).collect();
    v8::Array::new_with_elements(scope, &items).into()
}
pub(crate) fn steps_value<'s>(scope: &mut v8::PinScope<'s, '_>, steps: &[Action]) -> v8::Local<'s, v8::Value> {
    let mut items: Vec<v8::Local<v8::Value>> = Vec::with_capacity(steps.len() * 3);
    let number = |scope: &mut v8::PinScope<'s, '_>, n: u32| -> v8::Local<'s, v8::Value> { v8::Integer::new_from_unsigned(scope, n).into() };
    for step in steps {
        match *step {
            Action::Fire(el, ok) => {
                items.push(number(scope, FIRE));
                items.push(crate::dom::node_value(scope, Some(el)));
                items.push(v8::Boolean::new(scope, ok).into());
            }
            Action::Rebuild => items.push(number(scope, REBUILD)),
            Action::EndBlock(el, seq) => {
                items.push(number(scope, END_BLOCK));
                items.push(crate::dom::node_value(scope, Some(el)));
                items.push(number(scope, seq));
            }
            Action::Queue(id, delay) => {
                items.push(number(scope, QUEUE));
                items.push(number(scope, id));
                items.push(v8::Number::new(scope, delay).into());
            }
            Action::QueueGated(el, id, delay, holds) => {
                items.push(number(scope, QUEUE_GATED));
                items.push(crate::dom::node_value(scope, Some(el)));
                items.push(number(scope, id));
                items.push(v8::Number::new(scope, delay).into());
                items.push(v8::Boolean::new(scope, holds).into());
            }
        }
    }
    v8::Array::new_with_elements(scope, &items).into()
}

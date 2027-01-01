// What HTML's Navigation API (§7.2.6) reads and does of the session history: the entries a document's `navigation` lists,
// its activation, the state a navigation it began gives the entry it makes, its traversals by key — and where the
// navigation algorithms fire its `navigate` event (`fire`). The objects, the events and what a handler decides are the
// bindings' (navigation.js), which run nothing of it in a realm whose `navigation` no script has read: each algorithm asks
// the realm it navigates (`made_in`), and the bindings' own a word every realm reads (`navigationsMade`).

use super::*;
use crate::dom::{call_host_step, dom, node_value, realm, realm_id, register, RealmArena};

// …of a traversable: whether a document of it ever had its `navigation` read; whether a navigation has dropped the forward
// entries since the `navigation`s that listed them were told (`navigationsPruned`); the navigation API state each navigable's
// next cross-document entry is given (`navigate({state})`'s); and how the document each navigable is at came to it
// (`navigation.activation`).
#[derive(Default)]
pub(super) struct Record {
    pub(super) made: bool,
    pub(super) pruned: bool,
    states: FxHashMap<u32, Arc<[u8]>>,
    activations: FxHashMap<u32, Activation>,
    // …and what the document each navigable left captured of itself for the view transition of the one it came to.
    inbound: FxHashMap<u32, crate::view_transitions::Inbound>,
}
// A NavigationActivation: its navigation type, the entry left and the one come to, as they were — and whether the redirects
// its document was made by crossed origins, which the document left is told nothing of (`pageswap`).
struct Activation {
    kind: &'static str,
    from: Option<Entry>,
    to: Option<Entry>,
    crossed: bool,
}
impl Record {
    pub(super) fn activated(&mut self, nav: u32, kind: &'static str, from: Option<Entry>, to: Option<Entry>) {
        self.states.remove(&nav);
        self.inbound.remove(&nav);
        self.activations.insert(nav, Activation { kind, from, to, crossed: false });
    }
    pub(super) fn crossed(&mut self, nav: u32) {
        if let Some(activation) = self.activations.get_mut(&nav) {
            activation.crossed = true;
        }
    }
    pub(super) fn take_state(&mut self, nav: u32) -> Option<Arc<[u8]>> {
        self.states.remove(&nav)
    }
}
// Where a queued traversal goes by no delta (`Queued::to`): the entry of a key, for the realm that asked, or a step.
#[derive(Clone, Copy)]
pub(super) enum Target {
    Key { nav: u32, key: u64, asker: i32 },
    Step(i64),
}

impl Traversable {
    // How far the queued traversal `q` goes from the step the history is at now: its delta, or to its target — none where
    // that entry is gone, or the current one already.
    // (…to the nearest step that entry is its navigable's current one at: Chrome 159 and Firefox 162, where HTML goes to
    // the entry's own step, the first of them, and takes other navigables back with it)
    pub(super) fn delta_of(&self, q: &Queued) -> Option<i64> {
        let step = match q.to {
            None => return Some(q.delta),
            Some(Target::Step(step)) => step,
            Some(Target::Key { nav, key, .. }) => {
                let (list, _) = self.state.find(nav, self.build)?;
                let entry = list.iter().find(|e| e.key == key)?;
                let current = self.state.current_entry(nav, self.build)?;
                if current.id == entry.id {
                    return None;
                }
                let next = list.iter().map(|e| e.step).filter(|&s| s > entry.step).min();
                match next.filter(|_| entry.step < current.step) {
                    Some(next) => self.state.used_steps().into_iter().rfind(|&s| s < next)?,
                    None => entry.step,
                }
            }
        };
        self.delta_to(step).filter(|&delta| delta != 0)
    }
    // …to step `step`, from the current one.
    fn delta_to(&self, step: i64) -> Option<i64> {
        let steps = self.state.used_steps();
        let here = steps.iter().rposition(|&s| s <= self.state.current)?;
        let there = steps.iter().position(|&s| s >= step)?;
        Some(there as i64 - here as i64)
    }
    // A traversal to `to` queued (`queue`): its token and its task's delay. One an intercepted traversal goes on by goes ahead
    // of the rest, its event fired already.
    fn queue_to(&mut self, to: Target) -> (u64, u32) {
        let going_on = matches!(to, Target::Step(_));
        let delta = self.delta_of(&asked_for(to)).unwrap_or(0) - if going_on { 0 } else { self.queued_delta() };
        let queued = self.queue(delta, false);
        if let Some(mut q) = self.queued.pop() {
            (q.to, q.asked) = (Some(to), going_on);
            self.queued.insert(if going_on { 0 } else { self.queued.len() }, q);
        }
        (queued.0, if going_on { 0 } else { queued.1 })
    }
    // HTML "get session history entries for the navigation API" of navigable `nav`, for a document of origin `origin`: its
    // entries contiguous with the current one of that origin, and the current one's index among them.
    // (…`left`, of the document the navigation that made the current one leaves: as they were before it)
    fn api_entries(&self, nav: u32, origin: &str, left: bool) -> Option<(Vec<&Entry>, usize)> {
        let (list, _) = self.state.find(nav, self.build)?;
        let mut current = self.state.current_entry(nav, self.build)?;
        let mut sorted: Vec<&Entry> = list.iter().collect();
        if let Some(Activation { kind, from: Some(from), .. }) = self.api.activations.get(&nav).filter(|_| left) {
            current = from;
            sorted.retain(|e| *kind != "push" || e.step <= from.step);
            sorted.iter_mut().filter(|e| e.step == from.step).for_each(|e| *e = from);
        }
        sorted.sort_by_key(|e| e.step);
        let at = sorted.iter().position(|e| e.id == current.id)?;
        let ours = |e: &&&Entry| e.doc == current.doc || same_origin(e, origin);
        let before = sorted[..at].iter().rev().take_while(ours).count();
        let after = sorted[at + 1..].iter().take_while(ours).count();
        Some((sorted[at - before..=at + after].to_vec(), before))
    }
}
// A traversal to `to`, as it would be queued.
fn asked_for(to: Target) -> Queued {
    Queued { token: 0, delta: 0, documents: false, source: 0, replaces: false, behind: false, to: Some(to), asked: matches!(to, Target::Step(_)), by_user: false }
}
// Whether an entry's document was of `origin`: as its document state keeps it, else its URL's.
fn same_origin(entry: &Entry, origin: &str) -> bool {
    match entry.data.text("document_origin") {
        Some(o) => o == origin,
        None => ada_url::Url::parse(&entry.url, None).is_ok_and(|u| u.origin() == origin),
    }
}
// The UUID of an entry's key (`salt` 0) or ID (1), of number `n` in the traversable numbered `traversable`: a version 4 one's
// form, of a run's the same each time.
fn uuid(traversable: u64, n: u64, salt: u64) -> String {
    let mix = |mut z: u64| {
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    };
    let a = mix(traversable.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (n << 1 | salt).wrapping_add(0x632b_e59b_d9b4_e019));
    let b = mix(a ^ 0x9e37_79b9_7f4a_7c15);
    format!("{:08x}-{:04x}-4{:03x}-{:x}{:03x}-{:012x}", a >> 32, a >> 16 & 0xffff, a & 0xfff, 8 | b >> 62, b >> 48 & 0xfff, b & 0xffff_ffff_ffff)
}

pub(super) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "navigationMade", navigation_made_op);
    register(scope, ns, "navigationDisabled", navigation_disabled_op);
    register(scope, ns, "navigationEntries", navigation_entries_op);
    register(scope, ns, "navigationActivation", navigation_activation_op);
    register(scope, ns, "navigationState", navigation_state_op);
    register(scope, ns, "navigationsPruned", navigations_pruned_op);
    register(scope, ns, "pageSwaps", page_swaps_op);
    register(scope, ns, "navigationBy", navigation_source_op);
    register(scope, ns, "historyTraverseTo", history_traverse_to_op);
    register(scope, ns, "traversalDue", traversal_due_op);
    register(scope, ns, "traversalDrop", traversal_drop_op);
    register(scope, ns, "traversalTarget", traversal_target_op);
    register(scope, ns, "traversalFrames", traversal_frames_op);
    register(scope, ns, "navigationFire", navigation_fire_op);
    register(scope, ns, "documentInitial", document_initial_op);
    register(scope, ns, "documentTopLevel", document_top_level_op);
    register(scope, ns, "historyAction", history_action_op);
    register(scope, ns, "focusMoved", focus_moved_op);
    register(scope, ns, "resetFocus", reset_focus_op);
    let made = dom(scope).arena.navigation_api.made.store();
    crate::dom::view_word(scope, ns, "navigationsMade", made);
}

// …of the agent: how many realms' `navigation` were read, a word every realm's bindings read with no call; and what of the
// page its next navigation is by, as its bindings say as they follow a link or submit a form (`navigationBy`).
#[derive(Default)]
pub(crate) struct Agent {
    pub(crate) made: crate::dom::SharedWord,
    source: Option<(Option<crate::dom::NodeId>, bool)>,
    // The realm whose document its navigable is leaving, the handlers of its teardown, a walk of this number, running (`leaves`).
    leaving: Option<(u32, i32)>,
}

// Realm `cid`'s document about to be unloaded as its navigable goes on to the one its history has come to (unload_walks.rs
// `teardownNext`): its entries hide their URL from the documents after it where its referrer policy says so — the document's
// own, as it leaves (Chrome 159, and Firefox 162 of the one it was made with), where HTML reads its request's, which neither does.
pub(crate) fn leaves(arena: &mut RealmArena, walk: u32, cid: i32) {
    arena.navigation_api.leaving = Some((walk, cid));
    let policy = arena.realm_document(cid).map_or("", |doc| arena.document_referrer_policy(doc));
    let hides = matches!(policy, "no-referrer" | "origin");
    let Some((t, nav)) = traversable_and_navigable(arena, cid) else { return };
    let mut t = lock(&t);
    let build = t.build;
    let Some(from) = t.api.activations.get_mut(&nav).and_then(|a| a.from.as_mut()) else { return };
    let hide = |entry: &mut Entry| {
        if entry.data.hides_url != hides {
            Arc::make_mut(&mut entry.data).hides_url = hides;
        }
    };
    hide(from);
    let doc = from.doc;
    t.state.list_mut(nav, build).into_iter().flatten().filter(|e| e.doc == doc).for_each(hide);
}
// …and its handlers done, teardown `walk` going on.
pub(crate) fn left(arena: &mut RealmArena, walk: u32) {
    arena.navigation_api.leaving.take_if(|(of, _)| *of == walk);
}
fn leaving(arena: &RealmArena, cid: i32) -> bool {
    arena.navigation_api.leaving.is_some_and(|(_, realm)| realm == cid)
}
// CSS View Transitions 2 "check if a navigation can trigger a cross-document view transition", of the one realm `cid`'s document
// is being left by: to a document of its origin, by no redirect of another, and neither a reload nor the user's `visit` — a
// top-level one, whose entry no document's origin is the initiator of.
pub(crate) fn can_transition(arena: &RealmArena, cid: i32) -> bool {
    let Some((t, nav, _, origin)) = navigable_here(arena, cid).filter(|_| leaving(arena, cid)) else { return false };
    let t = lock(&t);
    t.api.activations.get(&nav).is_some_and(|a| match &a.to {
        Some(to) if !a.crossed && same_origin(to, &origin) => a.kind == "traverse" || a.kind != "reload" && (nav != TOP || to.data.text("origin").is_some()),
        _ => false,
    })
}
// …and what it captured, handed on to the next document of realm `cid`'s navigable, which takes it.
pub(crate) fn hand_transition(arena: &RealmArena, cid: i32, captured: crate::view_transitions::Inbound) {
    if let Some((t, nav)) = traversable_and_navigable(arena, cid) {
        lock(&t).api.inbound.insert(nav, captured);
    }
}
pub(crate) fn take_transition(arena: &RealmArena, cid: i32) -> Option<crate::view_transitions::Inbound> {
    let (t, nav) = traversable_and_navigable(arena, cid)?;
    let captured = lock(&t).api.inbound.remove(&nav);
    captured
}
// The document of realm `cid`'s frame replaced by the one a `javascript:` URL's string makes, its entry another in the place of
// the one it was (`SessionHistory::commit_javascript_document`, a top-level one's): its key the same, its ID a new one.
pub(crate) fn document_replaced(arena: &RealmArena, cid: i32) {
    let Some((t, id)) = active_entry(arena, cid, false) else { return };
    let mut t = lock(&t);
    let api_id = t.mint();
    if let Some(entry) = t.state.entry_mut(id) {
        entry.api_id = api_id;
    }
}

pub(crate) fn made_in(arena: &RealmArena, cid: i32) -> bool {
    arena.navigation_api.made.get() != 0 && arena.realm_state(cid).is_some_and(|s| s.navigation_made)
}

// A navigation as the `navigate` event of the document it leaves tells of it (HTML "fire a push/replace/reload navigate
// event"): of what type, to what URL, whether within the document, by the document of which realm, and a download's name.
pub(crate) struct Firing<'a> {
    pub(crate) kind: &'a str,
    pub(crate) url: &'a str,
    pub(crate) same_document: bool,
    pub(crate) initiator: i32,
    pub(crate) download: Option<&'a str>,
}
// …fired at realm `target`'s Window's `navigation`: whether the navigation goes on — not where a listener canceled or
// intercepted it, nor where the document is no longer fully active after them. None where a script was terminated.
pub(crate) fn fire(scope: &mut v8::PinScope<'_, '_>, target: i32, firing: Firing) -> Option<bool> {
    let arena = &mut dom(scope).arena;
    if arena.navigation_api.made.get() == 0 {
        return Some(true);
    }
    let source = arena.navigation_api.source.take();
    if !made_in(arena, target) {
        return Some(true);
    }
    // (…told by no event of one to another document that another origin's makes, nor of a URL nothing is fetched of, only
    // that it ends what was under way: `type` none)
    let told = firing.same_document || fetches(firing.url) && (firing.initiator == target || arena.realms_same_origin_domain(firing.initiator, target));
    let kind = if told { firing.kind } else { "" };
    // (…its element none of another origin's)
    let element = source.and_then(|s| s.0).filter(|&el| arena.get(el).is_some_and(|n| n.realm == target || arena.realms_same_origin_domain(n.realm, target)));
    let args = [
        v8::Integer::new(scope, target).into(),
        v8::String::new(scope, kind)?.into(),
        v8::String::new(scope, firing.url)?.into(),
        v8::Boolean::new(scope, firing.same_document).into(),
        v8::Boolean::new(scope, source.is_some_and(|s| s.1)).into(),
        node_value(scope, element),
        match firing.download {
            Some(name) => v8::String::new(scope, name)?.into(),
            None => v8::null(scope).into(),
        },
    ];
    // (…one that ends here no end of a navigation planned before it, which its navigable goes on to: Chrome 159 and Firefox 162,
    // where HTML's "ongoing navigation" is this one by then)
    Some(call_host_step(scope, "fireNavigate", &args)?.is_true())
}
// Whether `url` is of a fetch scheme (Fetch).
fn fetches(url: &str) -> bool {
    let scheme = url.split(':').next().unwrap_or("");
    matches!(scheme, "about" | "blob" | "data" | "file" | "http" | "https")
}
// __dom.navigationFire(realm, type, url) -> `fire` of a navigation of realm `realm`'s document to another by the calling realm's.
fn navigation_fire_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let target = args.get(0).int32_value(scope).unwrap_or(0);
    let (kind, url) = (args.get(1).to_rust_string_lossy(scope), args.get(2).to_rust_string_lossy(scope));
    let initiator = realm_id(scope);
    rv.set_bool(fire(scope, target, Firing { kind: &kind, url: &url, same_document: false, initiator, download: None }) == Some(true));
}

// __dom.navigationMade(): the calling realm's `navigation` made: from now on the navigations of its document tell it.
fn navigation_made_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    arena.navigation_api.made.bump();
    if let Some(state) = arena.realm_state_mut(cid) {
        state.navigation_made = true;
    }
    if let Some((t, _)) = traversable_of(arena, cid) {
        lock(&t).api.made = true;
    }
}
// __dom.navigationDisabled() -> HTML "has entries and events disabled": its document not fully active, its initial
// about:blank, or of an opaque origin.
fn navigation_disabled_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    rv.set_bool(!arena.navigables.fully_active(cid) || initial(arena, cid) || arena.location.origin() == "null");
}
// (…the engine's mark, or — of a frame with no URL to go to, whose Window no navigation keeps — the first document it had)
pub(crate) fn initial(arena: &RealmArena, cid: i32) -> bool {
    arena.at_initial_about_blank(cid) || arena.realm_document(cid).and_then(|doc| arena.get(doc)).is_some_and(|n| n.state & crate::dom::STATE_INITIAL_ABOUT_BLANK != 0)
}
// __dom.documentInitial() -> whether the calling realm's document is its navigable's initial about:blank; `documentTopLevel()`
// whether that navigable is a top-level traversable.
fn document_initial_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_bool(initial(realm(scope, cid), cid));
}
fn document_top_level_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_bool(realm(scope, cid).top_level_realm(cid) == cid);
}

// __dom.historyAction(consume) -> whether the calling realm's Window has history-action activation — consumed, `consume`.
fn history_action_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let consume = args.get(0).is_true();
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    rv.set_bool(arena.history_action);
    if consume {
        arena.consume_history_action(cid);
    }
}
// __dom.focusMoved() -> whether the focused area of the calling realm's document changed since this was asked last.
fn focus_moved_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_bool(std::mem::take(&mut realm(scope, cid).focus_moved));
}
// __dom.resetFocus(): focus_update.rs `reset_focus` of the calling realm's document.
fn reset_focus_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    crate::focus_update::reset_focus(scope, cid);
}

// An entry for the bindings, five values: its ID, its key, whether its document is that of entry `current`, its URL — null for
// one of another document that hides it (`Data::hides_url`) — and its state.
const ROW: usize = 5;
fn push_row<'s>(scope: &mut v8::PinScope<'s, '_>, items: &mut Vec<v8::Local<'s, v8::Value>>, traversable: u64, entry: &Entry, current: Option<u64>) -> Option<()> {
    let same = current == Some(entry.doc);
    let hidden = !same && entry.data.hides_url;
    items.push(v8::String::new(scope, &uuid(traversable, entry.api_id, 1))?.into());
    items.push(v8::String::new(scope, &uuid(traversable, entry.key, 0))?.into());
    items.push(v8::Boolean::new(scope, same).into());
    items.push(if hidden { v8::null(scope).into() } else { v8::String::new(scope, &entry.url)?.into() });
    items.push(state_value(scope, entry.data.api_state.as_ref()));
    Some(())
}
// The traversable, the navigable and the origin of realm `cid`'s document, its frame's entry made where it has none.
fn navigable_here(arena: &RealmArena, cid: i32) -> Option<(Arc<Mutex<Traversable>>, u32, u64, String)> {
    active_entry(arena, cid, true)?;
    let (t, nav) = traversable_and_navigable(arena, cid)?;
    Some((t, nav, traversable_id_of(arena, cid), arena.location.origin().to_owned()))
}
// __dom.navigationEntries() -> [index, id, key, sameDocument, url, state, …]: the calling realm's document's (`push_row`), `index`
// the current one's among them — null for none.
fn navigation_entries_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let cid = realm_id(scope);
    let Some((t, nav, id, origin)) = navigable_here(realm(scope, cid), cid) else { return };
    let left = leaving(&dom(scope).arena, cid);
    let (entries, at): (Vec<Entry>, usize) = {
        let t = lock(&t);
        let Some((entries, at)) = t.api_entries(nav, &origin, left) else { return };
        (entries.into_iter().cloned().collect(), at)
    };
    let mut items = Vec::with_capacity(1 + entries.len() * ROW);
    items.push(v8::Integer::new(scope, at as i32).into());
    for entry in &entries {
        if push_row(scope, &mut items, id, entry, Some(entries[at].doc)).is_none() {
            return;
        }
    }
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.navigationActivation() -> [type, whether it left an entry it may tell of, that one's row, the row of the one it came to]
// of the calling realm's document (HTML "update document for history step application", its activation) — null for a
// document no navigation made — or, one its navigable is leaving, of the navigation it leaves by (HTML "fire the pageswap
// event"): null where that goes to another origin, or came to it by way of one, or where nothing is known of it.
fn navigation_activation_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let cid = realm_id(scope);
    let Some((t, nav, id, origin)) = navigable_here(realm(scope, cid), cid) else { return };
    let leaving = leaving(&dom(scope).arena, cid);
    let (kind, from, to, here) = {
        let t = lock(&t);
        let Some(Activation { kind, from, to: Some(to), crossed }) = t.api.activations.get(&nav) else { return };
        if leaving && (*crossed || !same_origin(to, &origin)) {
            return;
        }
        // (…none of another origin, nor the initial about:blank its first document replaced)
        let initial = |e: &Entry| *kind == "replace" && crate::url_ops::url_matches_about_blank(&e.url);
        // (…`here` the calling realm's own document's: the one left, or come to)
        let here = if leaving { from.as_ref().map(|e| e.doc) } else { Some(to.doc) };
        (*kind, from.clone().filter(|e| same_origin(e, &origin) && !initial(e)), to.clone(), here)
    };
    let Some(name) = v8::String::new(scope, kind) else { return };
    let mut items = vec![name.into(), v8::Boolean::new(scope, from.is_some()).into()];
    for entry in [from.as_ref().unwrap_or(&to), &to] {
        if push_row(scope, &mut items, id, entry, here).is_none() {
            return;
        }
    }
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.pageSwaps() -> whether the calling realm's document is being unloaded as its navigable goes on to another (`leaves`).
fn page_swaps_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_bool(leaving(&dom(scope).arena, cid));
}
// __dom.navigationsPruned() -> the other realms whose `navigation` may list entries a navigation has dropped since they were
// told (`Record::pruned`).
fn navigations_pruned_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let pruned = traversable_of(arena, cid).is_some_and(|(t, _)| std::mem::take(&mut lock(&t).api.pruned));
    let top = arena.top_level_realm(cid);
    let realms: Vec<i32> = if pruned {
        arena.realm_ids().into_iter().filter(|&r| r != cid && made_in(arena, r) && arena.navigables.fully_active(r) && arena.top_level_realm(r) == top).collect()
    } else {
        Vec::new()
    };
    rv.set(crate::navigables::realm_array(scope, &realms).into());
}
// __dom.navigationState(state, id): the navigation API state of the calling realm's navigable's entry of ID `id` made `state`
// (serialized, null for undefined) — or, `id` null, that of the entry its navigation under way makes.
fn navigation_state_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let state = state_arg(args.get(0));
    let of = args.get(1).is_string().then(|| args.get(1).to_rust_string_lossy(scope));
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let Some((t, nav)) = traversable_and_navigable(arena, cid) else { return };
    let traversable = traversable_id_of(arena, cid);
    let mut t = lock(&t);
    let Some(id) = of else {
        match state {
            Some(state) => t.api.states.insert(nav, state),
            None => t.api.states.remove(&nav),
        };
        return;
    };
    let build = t.build;
    if let Some(entry) = t.state.list_mut(nav, build).and_then(|list| list.iter_mut().find(|e| uuid(traversable, e.api_id, 1) == id)) {
        Arc::make_mut(&mut entry.data).api_state = state;
    }
}
// __dom.navigationBy(nid, byUser): the navigation the bindings begin next is by element `nid` (null for none), by a user's
// activation of it where `byUser` — or, called with neither, by none.
fn navigation_source_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let element = crate::dom::nid_arg(scope, &args, 0);
    let source = (!args.get(1).is_undefined()).then(|| (element, args.get(1).is_true()));
    dom(scope).arena.navigation_api.source = source;
}
// __dom.historyTraverseTo(index, step) -> [token, delay, top], as `historyTraverse`: a traversal queued to the entry at
// `index` of those the calling realm's `navigation` lists (HTML "perform a navigation API traversal") — or, `step` given, on to
// that step, for a traversal a listener intercepted ("resume applying the traverse history step"). Null for one its sandboxing
// does not let the document make (`traversal_disallowed`).
fn history_traverse_to_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let index = args.get(0).uint32_value(scope).unwrap_or(0) as usize;
    let step = args.get(1).is_number().then(|| args.get(1).integer_value(scope).unwrap_or(0));
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let top = traversable_of(arena, cid).map_or(-1, |(_, window)| window.unwrap_or(0));
    let queued = match navigable_here(arena, cid) {
        None => None,
        Some((t, nav, _, origin)) => {
            let mut guard = lock(&t);
            let to = match step {
                Some(step) => Some(Target::Step(step)),
                None => guard.api_entries(nav, &origin, false).and_then(|(entries, _)| Some(Target::Key { nav, key: entries.get(index)?.key, asker: cid })),
            };
            if to.is_some_and(|to| step.is_none() && traversal_disallowed(arena, cid, &guard, guard.delta_of(&asked_for(to)).unwrap_or(0))) {
                return rv.set_null();
            }
            to.map(|to| guard.queue_to(to))
        }
    };
    let (token, delay) = queued.unwrap_or((0, 0));
    let items = [v8::Number::new(scope, token as f64).into(), v8::Integer::new_from_unsigned(scope, delay).into(), v8::Integer::new(scope, top).into()];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// What the first traversal queued is to have done of it, of those `applyTraversal(token, all)` takes: its `navigate` event
// fired at the top-level document it moves within (`FIRE`), it applied (`APPLY`), or whoever asked for it told that its entry
// is gone, or the current one already (`GONE`).
const FIRE: i32 = 0;
const APPLY: i32 = 1;
const GONE: i32 = 2;
// __dom.traversalDue(token, all) -> [what, token, realm, step, by the user, …]: the first of them, the realm its event's or its
// asker's, then the row of the entry it goes to (`push_row`), or the key of the one gone — null for none left, or where they wait (`applyTraversal`).
fn traversal_due_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let token = args.get(0).number_value(scope).map_or(0, |n| n as u64);
    let all = args.get(1).is_true();
    let cid = realm_id(scope);
    let Some((traversable, window)) = traversable_of(realm(scope, cid), cid) else { return };
    let top = window.unwrap_or(0);
    let plan = &realm(scope, top).navigation_plan;
    let waiting = plan.traversal_waiting() || plan.javascript_document_planned();
    let made = made_in(&dom(scope).arena, top);
    let origin = realm(scope, top).location.origin().to_owned();
    let (what, q, at, step, entry) = {
        let mut t = lock(&traversable);
        if waiting || t.holding || t.page_traversal.is_some() {
            return;
        }
        let due = if all { !t.queued.is_empty() } else if token == 0 { t.queued_documents() } else { t.queued.iter().any(|q| q.token == token) };
        let Some(q) = t.queued.first().copied().filter(|_| due) else { return };
        let planned = t.delta_of(&q).and_then(|delta| t.traversal(delta));
        match (planned, q.to) {
            (None, Some(Target::Key { asker, .. })) => {
                t.queued.remove(0);
                (GONE, q, asker, 0, None)
            }
            (Some((step, changes)), _) if made && !q.asked => {
                t.queued[0].asked = true;
                let within = changes.iter().find(|c| c.0 == TOP && c.2).and_then(|c| t.state.entry(c.1)).filter(|e| same_origin(e, &origin)).cloned();
                (if within.is_some() { FIRE } else { APPLY }, q, top, step, within)
            }
            _ => (APPLY, q, top, 0, None),
        }
    };
    let id = traversable_id_of(&dom(scope).arena, cid);
    let mut items = vec![
        v8::Integer::new(scope, what).into(),
        v8::Number::new(scope, q.token as f64).into(),
        v8::Integer::new(scope, at).into(),
        v8::Number::new(scope, step as f64).into(),
        v8::Boolean::new(scope, q.by_user).into(),
    ];
    if let (GONE, Some(Target::Key { key, .. })) = (what, q.to) {
        let Some(key) = v8::String::new(scope, &uuid(id, key, 0)) else { return };
        items.push(key.into());
    }
    if let Some(entry) = &entry {
        if push_row(scope, &mut items, id, entry, Some(entry.doc)).is_none() {
            return;
        }
    }
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.traversalDrop(token): the traversal of `token` let go of, a listener having canceled or intercepted it.
fn traversal_drop_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let token = args.get(0).number_value(scope).map_or(0, |n| n as u64);
    let cid = realm_id(scope);
    if let Some((t, _)) = traversable_of(realm(scope, cid), cid) {
        lock(&t).queued.retain(|q| q.token != token);
    }
}
// __dom.traversalFrames(step) -> [realm, entry, …]: the frames a traversal to step `step` moves, and the entries it moves them to.
fn traversal_frames_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let step = args.get(0).number_value(scope).map_or(0, |n| n as i64);
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let changes = traversable_of(arena, cid).and_then(|(t, _)| {
        let t = lock(&t);
        t.delta_to(step).and_then(|delta| t.traversal(delta))
    });
    let mut items = Vec::new();
    for (nav, entry, _) in changes.into_iter().flat_map(|c| c.1).filter(|c| c.0 != TOP) {
        let realm = arena.navigable_realms(nav).into_iter().rfind(|&r| arena.navigables.fully_active(r));
        items.extend(realm.map(|r| (r, entry)));
    }
    let items: Vec<v8::Local<v8::Value>> = items.into_iter().flat_map(|(r, entry)| [v8::Integer::new(scope, r).into(), v8::Number::new(scope, entry as f64).into()]).collect();
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.traversalTarget(entry) -> the row of the session history entry `entry` a traversal the host applies takes the calling realm's
// navigable to — the current one already, by the engine, for a move within its document — null where that is of another origin.
fn traversal_target_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let entry = args.get(0).number_value(scope).map_or(0, |n| n as u64);
    let cid = realm_id(scope);
    let Some((t, nav, id, origin)) = navigable_here(realm(scope, cid), cid) else { return };
    let (entry, doc) = {
        let t = lock(&t);
        let Some(current) = t.state.current_entry(nav, t.build) else { return };
        let Some(entry) = t.state.entry(entry).filter(|e| same_origin(e, &origin)) else { return };
        (entry.clone(), current.doc)
    };
    let mut items = Vec::with_capacity(ROW);
    if push_row(scope, &mut items, id, &entry, Some(doc)).is_some() {
        rv.set(v8::Array::new_with_elements(scope, &items).into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(origin: &str) -> Data {
        let mut data = Data::default();
        data.set_text("document_origin", origin.into());
        data
    }
    fn history(steps: &[(u32, &str, &str)]) -> SessionHistory {
        let h = SessionHistory::new();
        for &(nav, url, origin) in steps {
            h.push(nav, TOP, url.into(), false, data(origin));
        }
        h
    }

    // The entries of a document are those of its origin the current one is among, unbroken by another's.
    #[test]
    fn a_document_s_entries_are_the_contiguous_ones_of_its_origin() {
        let (a, b) = ("http://a.test", "http://b.test");
        let h = history(&[(TOP, "http://a.test/0", a), (TOP, "http://b.test/", b), (TOP, "http://a.test/1", a), (TOP, "http://a.test/2", a)]);
        h.go_to(2);
        let t = h.lock();
        let (entries, at) = t.api_entries(TOP, a, false).unwrap();
        assert_eq!((entries.iter().map(|e| e.url.as_str()).collect::<Vec<_>>(), at), (vec!["http://a.test/1", "http://a.test/2"], 0));
    }

    // A key's traversal goes to the nearest step its entry is current at, whatever steps other navigables took meanwhile.
    #[test]
    fn a_traversal_to_a_key_goes_to_the_nearest_step_of_its_entry() {
        let a = "http://a.test";
        let h = history(&[(TOP, "/", a)]);
        h.seed(1, TOP, "/f1".into());
        h.push(TOP, TOP, "/#1".into(), true, data(a));
        h.push(1, TOP, "/f2".into(), false, data(a));
        let t = h.lock();
        let key = |nav: u32, i: usize| t.state.find(nav, t.build).unwrap().0[i].key;
        let delta = |nav, key| t.delta_of(&asked_for(Target::Key { nav, key, asker: 0 }));
        // (…the frame's first entry current at both steps before: one back, not two)
        assert_eq!(delta(1, key(1, 0)), Some(-1));
        assert_eq!(delta(TOP, key(TOP, 0)), Some(-2));
        assert_eq!((delta(1, key(1, 1)), delta(1, u64::MAX)), (None, None));
    }

    // A UUID of version 4's form, the same for the same entry and another for its key, its ID and any other entry.
    #[test]
    fn a_key_and_an_id_are_uuids() {
        let made: std::collections::HashSet<String> = (0..50).flat_map(|n| [uuid(1, n, 0), uuid(1, n, 1), uuid(2, n, 0)]).collect();
        assert_eq!(made.len(), 150);
        assert!(made.iter().all(|u| u.len() == 36 && u.as_bytes()[14] == b'4' && b"89ab".contains(&u.as_bytes()[19])));
        assert_eq!(uuid(1, 7, 0), uuid(1, 7, 0));
    }
}

// The custom element reactions (HTML §4.13.6): each custom element's reaction queue — the callbacks it is owed, each
// with its arguments, in the order they were enqueued — and the agent's custom element reactions stack, whose element
// queues name the elements whose queues a [CEReactions] call has to run as it returns, and its backup element queue,
// which the microtask the bindings queue for it runs. The isolate's, as the agent is.
//
// The stack's depth is the bindings': a [CEReactions] call adds one as it begins and takes it away as it returns
// (`ceStack[0]`, a view each realm's bindings write with no call), so a call that enqueues nothing costs no crossing.
// An element enqueued while a call runs goes on the queue of the depth it runs at; and the deepest depth with an
// element is `ceStack[1]`, which the returning call reads to tell whether it has reactions to run (`ceTakeQueue`).
// Whether the backup element queue holds an element is `ceStack[2]`, which every microtask checkpoint reads: the
// microtask queued for it is one realm's, which a page left or a frame removed takes with it.
//
// What a reaction calls is its element's custom element definition's: the callbacks the definition captured as it was
// defined (HTML "define" step 14, a later write to the prototype changing nothing it calls) and the attributes it
// observes, which a custom element is given as its upgrade begins or its constructor makes it (`ceUpgrade`,
// `ceMakeCustom`). So a tree change enqueues what it owes the custom elements it moved with no walk of the bindings'
// (`ceSubtreeHook`).
//
// The definitions are the engine's too, and what is decided of them: what refuses one (`ceDefineCheck`), the record of
// it and what finds it — by name, local name and is value, constructor — its upgrade candidates (`ceDefine`, and the
// scoped document sets an insertion adds to: `scoped_document_steps`), what upgrade() and initialize() try
// (`ceTryUpgrades`), an element's custom element state through its upgrade (`ceUpgrade`, `ceUpgradeEnd`) and the
// construction stacks its constructor's `super()` finds it on (`ceConstructionTop`). The bindings read a page's values
// (a constructor's callbacks, observed attributes, disabled features) and call its code.
//
// A node's custom element registry (HTML: an element's, a shadow root's, a document's) is its handle's, coded: none set
// (`UNSET`: it tracks its node document's), the template contents' null (`TRACKING`: its tree's document has none, but
// the node takes its new tree's as it goes into one that is no template's contents), the null registry (`NULL`, which
// stays) or a registry (`FIRST_REGISTRY` on, an index into `registries`). An insertion carries the tracking null in and
// out of template contents with no walk of the bindings' (`registry_insertion_steps`).

use std::collections::{HashMap, HashSet, VecDeque};

use crate::dom::{dom, nid_arg, realm, realm_id, register, utf16_arg, NodeId};

// A definition's callbacks, by what they are called for — the bindings' order (custom-elements.js `CALLBACKS`); the
// adopted, form reset and form state restore ones the bindings' alone to enqueue.
const CONNECTED: usize = 0;
const DISCONNECTED: usize = 1;
const CONNECTED_MOVE: usize = 2;
#[allow(dead_code)]
pub(crate) const ADOPTED: usize = 3;
const ATTRIBUTE_CHANGED: usize = 4;
const FORM_ASSOCIATED: usize = 5;
#[allow(dead_code)]
const FORM_RESET: usize = 6;
const FORM_DISABLED: usize = 7;
#[allow(dead_code)]
const FORM_STATE_RESTORE: usize = 8;
const CALLBACKS: usize = 9;

// A custom element definition, as the engine needs it: the bindings' object for it (its name, local name and constructor,
// what a lookup answers with), the callbacks it captured, and the attributes it observes by local name, in code units as
// a DOMString compares. The object and the callbacks are held weakly — the bindings' object holds the callbacks, and its
// registry holds it — so nothing of the engine's keeps a realm alive; and a definition goes with the realm that made it
// (`forget_definitions_of`), its callbacks never run once its realm's page is left (Web IDL "check if we can run script").
struct Definition {
    // (…the realm that made it, which takes it with it: its callbacks run in no realm a page left)
    realm: i32,
    object: v8::Weak<v8::Value>,
    // (…and its constructor, which an HTML element constructor finds the definition it constructs by)
    ctor: v8::Weak<v8::Value>,
    // (…an autonomous custom element's: its local name its name, where a customized built-in's extends another)
    autonomous: bool,
    callbacks: Vec<Option<v8::Weak<v8::Value>>>,
    observed: HashSet<Vec<u16>>,
    // (…whether it is form-associated, and whether it disables a shadow root or internals: `DEFINE_*`)
    flags: u32,
    // Its construction stack (HTML): the elements its upgrades are constructing, the last its constructor's `super()`
    // returns — `None` the "already constructed" marker that call leaves in its place.
    construction: Vec<Option<v8::Global<v8::Value>>>,
}

// An entry of the active custom element constructor map: the definition whose constructor it is for — the registry it
// maps that constructor to the definition's — and, for "create an element"'s, the registry the element is created with
// (the bindings' value: undefined for none set); none for an upgrade's, whose element its construction stack holds.
struct Active {
    def: u32,
    registry: Option<v8::Global<v8::Value>>,
}

// What a definition is, beside its callbacks (custom-elements.js `define`): form-associated, its shadow root disabled.
const DEFINE_FORM_ASSOCIATED: u32 = 1;
const DEFINE_DISABLE_SHADOW: u32 = 2;
const DEFINE_DISABLE_INTERNALS: u32 = 4;

// The codes of a node's registry association.
pub(crate) const UNSET: u32 = 0;
pub(crate) const TRACKING: u32 = 1;
pub(crate) const NULL: u32 = 2;
pub(crate) const FIRST_REGISTRY: u32 = 3;

// A CustomElementRegistry: its object — held weakly: it lives while a script holds it or a node is associated with it
// (node_handle.rs) — the realm that made it, whether it is scoped (every one a page constructs, not a window's), and its
// definitions, by name and, for a customized built-in, by the local name it extends and its name (HTML "look up a custom
// element definition"); its "element definition is running" flag; and, scoped, its scoped document set, in the order the
// documents were associated with it. (Its when-defined promise map is the bindings': promises a page holds.)
struct Registry {
    object: v8::Weak<v8::Value>,
    realm: i32,
    scoped: bool,
    named: HashMap<String, u32>,
    builtins: HashMap<String, HashMap<String, u32>>,
    // (…keyed by `name_key`)
    running: bool,
    documents: Vec<NodeId>,
}

// One callback a custom element is owed: the callback, and its arguments.
// (…and the realm of the definition it is its element's by, where it is one: a callback of a realm gone runs no more —
// Web IDL "check if we can run script", its document not fully active)
struct Reaction {
    callback: v8::Global<v8::Value>,
    args: Vec<v8::Global<v8::Value>>,
    realm: Option<i32>,
}

#[derive(Default)]
pub(crate) struct Reactions {
    view: Option<v8::SharedRef<v8::BackingStore>>,
    // The element queue of each depth of the stack (index 0 unused: depth 0 is no call running, whose elements go on
    // the backup element queue), each element held, as it may be no tree's.
    levels: Vec<Vec<(NodeId, v8::Global<v8::Value>)>>,
    backup: Vec<(NodeId, v8::Global<v8::Value>)>,
    // Whether the backup element queue's microtask is queued (HTML "processing the backup element queue" flag).
    backup_queued: bool,
    queues: HashMap<NodeId, VecDeque<Reaction>>,
    // Every definition made (an index is its id), and the definition of each custom element.
    definitions: Vec<Option<Definition>>,
    custom: HashMap<NodeId, u32>,
    registries: Vec<Option<Registry>>,
    // Each form-associated custom element's form owner and disabled state as its callbacks were last told them (none
    // before the first: no owner, enabled) — what a reset compares the element's new ones with.
    form_states: HashMap<NodeId, (Option<NodeId>, bool)>,
    // …and each id such an element's `form` attribute has named in a document, with the element the document's id
    // lookup gave it last: what an id's change there compares, so that one moving none of them resets nothing.
    form_ids: HashMap<(NodeId, String), Option<NodeId>>,
    // Each realm's window registry (its `customElements`, the latest context's of a realm id): the registry of a node with
    // neither a registry set nor a node document.
    window_registries: HashMap<i32, u32>,
    // The agent's active custom element constructor map (HTML), as a stack of what set its entries, the latest last: an
    // upgrade's (`ceUpgrade` to `ceUpgradeEnd`) or "create an element"'s (`ceCreating` to `ceCreated`) — the agent's, as
    // an upgrade in one realm constructs by another's HTML element constructor: what that constructor looks its NewTarget
    // up in, the latest entry of its constructor winning (`ceStack[3]` how many, which an element construction reads
    // before it asks).
    active: Vec<Active>,
    // The elements an upgrade is constructing, innermost last (`ceUpgrade` to `ceUpgradeEnd`).
    upgrading: Vec<NodeId>,
    // The definitions by their constructor's identity hash (a constructor may be several registries' definitions'): what
    // "the item with constructor" finds — define()'s, getName()'s, and the HTML element constructor's.
    by_constructor: HashMap<i32, Vec<u32>>,
    // Whether a scoped registry was made: an insertion owes the scoped document sets nothing before
    // (`scoped_document_steps`).
    any_scoped: bool,
}

impl Reactions {
    // Whether realm `realm`'s window registry defines an autonomous custom element named `name` — one the parser
    // constructs as it makes it.
    pub(crate) fn defines(&self, realm: i32, name: &str) -> bool {
        let Some(&code) = self.window_registries.get(&realm) else { return false };
        code.checked_sub(FIRST_REGISTRY)
            .and_then(|i| self.registries.get(i as usize))
            .and_then(Option::as_ref)
            .is_some_and(|r| r.named.contains_key(name))
    }
    // …or a customized built-in extending `local_name` named `is`.
    pub(crate) fn defines_builtin(&self, realm: i32, local_name: &str, is: &str) -> bool {
        let Some(&code) = self.window_registries.get(&realm) else { return false };
        self.look_up(code, local_name, Some(is)).is_some_and(|d| self.definitions.get(d as usize).and_then(Option::as_ref).is_some_and(|d| !d.autonomous))
    }
}

const DEPTH: usize = 0;
const DEEPEST: usize = 1;
const BACKUP: usize = 2;
const CONSTRUCTING: usize = 3;
// …and how many definitions there are, and how many of them are form-associated: the gates of the walks only a
// definition makes owed (a clone's upgrades, a form's custom elements) — the agent's, any realm's definition counting.
const DEFINITIONS: usize = 4;
const FORM_ASSOCIATED_DEFINITIONS: usize = 5;
const VIEW_LEN: usize = 6;

impl Reactions {
    fn get(&self, at: usize) -> i32 {
        self.view.as_ref().map_or(0, |v| {
            let bytes: [u8; 4] = std::array::from_fn(|i| v[at * 4 + i].get());
            i32::from_ne_bytes(bytes)
        })
    }
    fn set(&self, at: usize, value: i32) {
        if let Some(v) = &self.view {
            for (i, b) in value.to_ne_bytes().into_iter().enumerate() {
                v[at * 4 + i].set(b);
            }
        }
    }
    // A page of the main realm's begins: no call runs (a terminated one left its depth), so the elements its element
    // queues held are the backup element queue's — whose microtask, too, may have gone with the call.
    pub(crate) fn unwind(&mut self) {
        for level in self.levels.drain(..) {
            self.backup.extend(level);
        }
        self.set(DEPTH, 0);
        self.set(DEEPEST, 0);
        self.microtask_lost();
        // (…and nothing constructs: a terminated upgrade left its element on its definition's construction stack)
        self.upgrading.clear();
        for entry in std::mem::take(&mut self.active) {
            if let Some(d) = self.definitions.get_mut(entry.def as usize).and_then(Option::as_mut) {
                d.construction.clear();
            }
        }
        self.set(CONSTRUCTING, 0);
    }
    // The backup element queue's microtask taken as lost: a checkpoint runs the queue where it holds an element
    // (`ceStack[2]`).
    fn microtask_lost(&mut self) {
        self.backup_queued = false;
        self.set(BACKUP, i32::from(!self.backup.is_empty()));
    }
    // The reactions owed to the elements `gone` names — a dropped realm's — let go of, with their definitions; and the
    // backup element queue's microtask taken as lost, which a realm leaving may take with it (a checkpoint runs the queue
    // then: `ceStack[2]`).
    pub(crate) fn forget(&mut self, gone: impl Fn(NodeId) -> bool) {
        self.custom.retain(|&id, _| !gone(id));
        self.form_states.retain(|&id, _| !gone(id));
        self.form_ids.retain(|(doc, _), _| !gone(*doc));
        for found in self.form_ids.values_mut().filter(|f| f.is_some_and(&gone)) {
            *found = None;
        }
        self.queues.retain(|&id, _| !gone(id));
        for registry in self.registries.iter_mut().flatten() {
            registry.documents.retain(|&d| !gone(d));
        }
        self.backup.retain(|&(id, _)| !gone(id));
        for level in &mut self.levels {
            level.retain(|&(id, _)| !gone(id));
        }
        self.microtask_lost();
    }
    // The elements of the backup element queue `of` names, taken — all of them its microtask no longer queued.
    // An element an upgrade is constructing stays: its reactions are its upgrade's, run as that ends — never under its
    // constructor, which a realm going in it (a frame it removed) would have them run in.
    pub(crate) fn take_backup(&mut self, of: impl Fn(NodeId) -> bool) -> Vec<(NodeId, v8::Global<v8::Value>)> {
        let upgrading = &self.upgrading;
        let (taken, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.backup).into_iter().partition(|&(id, _)| of(id) && !upgrading.contains(&id));
        self.backup = kept;
        if self.backup.is_empty() {
            self.backup_queued = false;
        }
        self.set(BACKUP, i32::from(!self.backup.is_empty()));
        taken
    }
    // The definitions realm `cid` made, let go of as it goes or a page of it begins — out of their registries too — and the
    // registries no script holds nor node is associated with any more: a weak table's entries, swept.
    pub(crate) fn forget_definitions_of(&mut self, cid: i32) {
        let mut gone = HashSet::new();
        for (id, def) in self.definitions.iter_mut().enumerate() {
            if def.as_ref().is_some_and(|d| d.realm == cid || d.object.is_empty()) {
                gone.insert(id as u32);
                *def = None;
            }
        }
        // (…an element custom by one names it no more: its slot is another's next — and a callback of the realm is owed
        // nothing more)
        for queue in self.queues.values_mut() {
            queue.retain(|r| r.realm != Some(cid));
        }
        if !gone.is_empty() {
            self.custom.retain(|_, d| !gone.contains(d));
            self.active.retain(|a| !gone.contains(&a.def));
            self.set(CONSTRUCTING, self.active.len() as i32);
            self.by_constructor.retain(|_, ids| {
                ids.retain(|d| !gone.contains(d));
                !ids.is_empty()
            });
            self.count_definitions();
        }
        for registry in &mut self.registries {
            if registry.as_ref().is_some_and(|r| r.object.is_empty()) {
                *registry = None;
            }
            if let Some(r) = registry.as_mut().filter(|_| !gone.is_empty()) {
                r.named.retain(|_, id| !gone.contains(id));
                r.builtins.retain(|_, m| {
                    m.retain(|_, id| !gone.contains(id));
                    !m.is_empty()
                });
            }
        }
        self.window_registries.retain(|_, &mut code| code.checked_sub(FIRST_REGISTRY).and_then(|i| self.registries.get(i as usize)).is_some_and(Option::is_some));
    }
    // The definitions counted into the view (`DEFINITIONS`, `FORM_ASSOCIATED_DEFINITIONS`).
    fn count_definitions(&self) {
        let live = self.definitions.iter().flatten();
        self.set(DEFINITIONS, live.clone().count() as i32);
        self.set(FORM_ASSOCIATED_DEFINITIONS, live.filter(|d| d.flags & DEFINE_FORM_ASSOCIATED != 0).count() as i32);
    }
    // The weak handles the definitions and registries hold, let go of with no reset: the isolate is gone (`Dom`'s drop).
    pub(crate) fn leak_weak_handles(&mut self) {
        std::mem::forget(std::mem::take(&mut self.definitions));
        std::mem::forget(std::mem::take(&mut self.registries));
    }
    // …and those of a node freed (a queue nothing drained: its element went with its realm's script mid-call).
    pub(crate) fn forget_node(&mut self, id: NodeId) {
        self.custom.remove(&id);
        self.form_states.remove(&id);
        if !self.form_ids.is_empty() {
            self.form_ids.retain(|(doc, _), _| *doc != id);
            for found in self.form_ids.values_mut().filter(|f| **f == Some(id)) {
                *found = None;
            }
        }
        self.upgrading.retain(|&n| n != id);
        if self.queues.remove(&id).is_some() {
            self.backup.retain(|&(n, _)| n != id);
            for level in &mut self.levels {
                level.retain(|&(n, _)| n != id);
            }
        }
        // (…a document freed out of the scoped document sets it was in)
        if self.any_scoped {
            for registry in self.registries.iter_mut().flatten() {
                registry.documents.retain(|&d| d != id);
            }
        }
    }
    // HTML "enqueue a custom element callback reaction" of `callback` with `args` for the element `id` (`element`, its
    // object), and "enqueue an element on the appropriate element queue" — the current call's, or the backup one: whether
    // the backup element queue's microtask is to be queued.
    fn enqueue(&mut self, id: NodeId, element: v8::Global<v8::Value>, callback: v8::Global<v8::Value>, args: Vec<v8::Global<v8::Value>>) -> bool {
        let realm = self.definition_of(id).map(|d| d.realm);
        self.queues.entry(id).or_default().push_back(Reaction { callback, args, realm });
        let depth = self.get(DEPTH).max(0) as usize;
        if depth == 0 {
            self.backup.push((id, element));
            self.set(BACKUP, 1);
            return !std::mem::replace(&mut self.backup_queued, true);
        }
        if self.levels.len() <= depth {
            self.levels.resize_with(depth + 1, Vec::new);
        }
        self.levels[depth].push((id, element));
        if self.get(DEEPEST) < depth as i32 {
            self.set(DEEPEST, depth as i32);
        }
        false
    }
    // Whether `code` is a SCOPED registry — one a page constructed, not a window's.
    pub(crate) fn is_scoped_registry(&self, code: u32) -> bool {
        self.registry(code).is_some_and(|r| r.scoped)
    }
    // Whether `code` is a registry that is not scoped — a window's, which an insertion into template contents takes away.
    pub(crate) fn is_window_registry(&self, code: u32) -> bool {
        self.registry(code).is_some_and(|r| !r.scoped)
    }
    // The registry `code` names, where it is one its realm has not taken with it.
    fn registry(&self, code: u32) -> Option<&Registry> {
        code.checked_sub(FIRST_REGISTRY).and_then(|i| self.registries.get(i as usize)).and_then(Option::as_ref)
    }
    // The object of definition `id` — as a pointer, which `weak_local` makes the scope's object of: its `to_local` needs
    // the scope a borrow of the engine's state holds, and cloning the handle to get out of the borrow made one per lookup.
    fn definition_object(&self, id: u32) -> Option<*const v8::Weak<v8::Value>> {
        self.definitions.get(id as usize).and_then(Option::as_ref).map(|d| &d.object as *const _)
    }
    // HTML "look up a custom element definition" in registry `code`: an autonomous one named `local_name` whose local name
    // is its name, else a customized built-in extending `local_name` named `is`.
    // (`local_name` and `is` as `name_key` keys them)
    fn look_up(&self, code: u32, local_name: &str, is: Option<&str>) -> Option<u32> {
        let registry = self.registry(code)?;
        let autonomous = |id: &&u32| self.definitions.get(**id as usize).and_then(Option::as_ref).is_some_and(|d| d.autonomous);
        if let Some(&id) = registry.named.get(local_name).filter(autonomous) {
            return Some(id);
        }
        registry.builtins.get(local_name).and_then(|m| m.get(is?)).copied()
    }
    // The definition an upgrade constructs by `ctor` — the latest that pushed onto its construction stack (HTML's HTML
    // element constructor: the definition with constructor NewTarget).
    // (…the map's entry for it: the latest that set one)
    fn constructing_by(&self, ctor: v8::Local<'_, v8::Value>) -> Option<&Active> {
        self.active.iter().rev().find(|a| self.definitions.get(a.def as usize).and_then(Option::as_ref).is_some_and(|def| def.ctor == ctor))
    }
    // The map's entry an upgrade (`creating` false) or a "create an element" set for definition `def`, removed — its
    // previous registry back — and, an upgrade's, the last entry of the definition's construction stack (HTML "upgrade an
    // element" step 9's "then").
    fn pop_active(&mut self, def: u32, creating: bool) {
        if let Some(at) = self.active.iter().rposition(|a| a.def == def && a.registry.is_some() == creating) {
            self.active.remove(at);
            if !creating {
                if let Some(d) = self.definitions.get_mut(def as usize).and_then(Option::as_mut) {
                    d.construction.pop();
                }
            }
        }
        self.set(CONSTRUCTING, self.active.len() as i32);
    }
    // The registry `code` names, to change.
    fn registry_mut(&mut self, code: u32) -> Option<&mut Registry> {
        code.checked_sub(FIRST_REGISTRY).and_then(|i| self.registries.get_mut(i as usize)).and_then(Option::as_mut)
    }
    // Document `doc` appended to scoped registry `code`'s scoped document set, where it is not in it.
    fn associate_document(&mut self, code: u32, doc: NodeId) {
        if let Some(r) = self.registry_mut(code).filter(|r| r.scoped && !r.documents.contains(&doc)) {
            r.documents.push(doc);
        }
    }
    // The definitions whose constructor is `ctor`, the latest made last.
    fn defined_by<'a>(&'a self, ctor: v8::Local<'a, v8::Value>, hash: i32) -> impl Iterator<Item = u32> + 'a {
        self.by_constructor.get(&hash).into_iter().flatten().copied().filter(move |&d| self.definitions.get(d as usize).and_then(Option::as_ref).is_some_and(|def| def.ctor == ctor))
    }
    // …registry `code`'s, where it has one.
    fn registry_defined_by(&self, code: u32, ctor: v8::Local<'_, v8::Value>, hash: i32) -> Option<u32> {
        let registry = self.registry(code)?;
        self.defined_by(ctor, hash).find(|d| registry.named.values().any(|n| n == d))
    }
    // The definition of custom element `id`.
    fn definition_of(&self, id: NodeId) -> Option<&Definition> {
        self.custom.get(&id).and_then(|&d| self.definitions.get(d as usize)).and_then(Option::as_ref)
    }
    // Its definition's `which` callback, where it has one.
    fn callback_of(&self, id: NodeId, which: usize) -> Option<*const v8::Weak<v8::Value>> {
        self.definition_of(id).and_then(|d| d.callbacks.get(which)).and_then(Option::as_ref).map(|w| w as *const _)
    }
}

impl crate::dom::RealmArena {
    // The registry association of node `id` (`UNSET` for one with no handle).
    fn registry_of(&self, id: NodeId) -> u32 {
        self.get(id).and_then(|n| n.link.handle()).map_or(UNSET, |h| h.registry())
    }
    // The insertion steps of the registry associations (DOM "insert" step 7.1's adopt, HTML's template contents owner
    // document): a node going into a tree that is no template's contents out of one that is leaves the tracking null —
    // its subtree's tracking nodes take their new tree's document's — and one going into template contents takes it,
    // every node of its subtree with none set or a window's registry (a scoped one, or the null one, stays).
    // The handles whose registry it took away, which the caller lets go of their registry objects (`release_registries`).
    pub(crate) fn registry_insertion_steps(&self, nodes: &[NodeId]) -> Vec<*const crate::node_handle::NodeHandle> {
        let mut released = Vec::new();
        for &node in nodes {
            let Some(parent) = self.parent_of(node) else { continue };
            let (into, code) = (self.registry_of(parent), self.registry_of(node));
            if code == TRACKING && into != TRACKING {
                self.set_registries(node, |c| (c == TRACKING).then_some(UNSET), &mut released);
            } else if into == TRACKING && code != TRACKING {
                self.set_registries(node, |c| (c == UNSET || self.ce_reactions.is_window_registry(c)).then_some(TRACKING), &mut released);
            }
        }
        released
    }
    // DOM "insert" step 7.7's scoped document sets: the node document of each connected element and shadow root of the
    // inserted nodes' shadow-including inclusive descendants whose registry is scoped (the document they are connected to,
    // their shadow-including root) appended to its set — none to look for before a page makes a scoped registry.
    pub(crate) fn scoped_document_steps(&mut self, nodes: &[NodeId]) {
        if !self.ce_reactions.any_scoped {
            return;
        }
        let mut found = Vec::new();
        for &node in nodes {
            let doc = self.shadow_including_root(node);
            if !self.is_document(doc) {
                continue;
            }
            let mut stack = vec![node];
            while let Some(id) = stack.pop() {
                let Some(n) = self.get(id) else { continue };
                let code = self.registry_of(id);
                if code >= FIRST_REGISTRY {
                    found.push((code, doc));
                }
                stack.extend(n.children.iter().rev());
                stack.extend(n.shadow_root);
            }
        }
        for (code, doc) in found {
            self.ce_reactions.associate_document(code, doc);
        }
    }
    // The registry association of `root` and each node of its tree under it (not a shadow tree's, nor a template's
    // contents), where `change` gives it another.
    // (…`released` gets the handles whose registry that took away)
    fn set_registries(&self, root: NodeId, change: impl Fn(u32) -> Option<u32>, released: &mut Vec<*const crate::node_handle::NodeHandle>) {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let Some(n) = self.get(id) else { continue };
            if let Some(h) = n.link.handle() {
                if let Some(code) = change(h.registry()) {
                    if h.registry() >= FIRST_REGISTRY {
                        released.push(h as *const _);
                    }
                    h.set_registry_state(code);
                }
            }
            stack.extend(n.children.iter().copied());
        }
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    register(scope, ns, "ceTakeQueue", ce_take_queue, context_id);
    register(scope, ns, "ceTakeBackup", ce_take_backup, context_id);
    register(scope, ns, "ceTakeReaction", ce_take_reaction, context_id);
    register(scope, ns, "ceDefine", ce_define, context_id);
    register(scope, ns, "ceHook", ce_hook, context_id);
    register(scope, ns, "ceEnqueueUpgrade", ce_enqueue_upgrade, context_id);
    register(scope, ns, "ceSubtreeHook", ce_subtree_hook, context_id);
    register(scope, ns, "ceAttributeChanged", ce_attribute_changed, context_id);
    register(scope, ns, "ceMakeRegistry", ce_make_registry, context_id);
    register(scope, ns, "ceNamed", ce_named, context_id);
    register(scope, ns, "ceLookUp", ce_look_up, context_id);
    register(scope, ns, "ceRegistryForeign", ce_registry_foreign, context_id);
    register(scope, ns, "ceRegistryFor", ce_registry_for, context_id);
    register(scope, ns, "ceDefinitionFor", ce_definition_for, context_id);
    register(scope, ns, "ceRegistryOf", ce_registry_of, context_id);
    register(scope, ns, "ceSetRegistry", ce_set_registry, context_id);
    register(scope, ns, "ceKeepNull", ce_keep_null, context_id);
    register(scope, ns, "ceRestamp", ce_restamp, context_id);
    register(scope, ns, "ceFormStateReset", ce_form_state_reset, context_id);
    register(scope, ns, "ceFormOwnersReset", ce_form_owners_reset, context_id);
    register(scope, ns, "ceDisabledReset", ce_disabled_reset, context_id);
    register(scope, ns, "ceSetKeepNull", ce_set_keep_null, context_id);
    register(scope, ns, "ceUpgrade", ce_upgrade, context_id);
    register(scope, ns, "ceUpgradeEnd", ce_upgrade_end, context_id);
    register(scope, ns, "ceConstructionTop", ce_construction_top, context_id);
    register(scope, ns, "ceConstructingDefinition", ce_constructing_definition, context_id);
    register(scope, ns, "ceCreating", ce_creating, context_id);
    register(scope, ns, "ceCreated", ce_created, context_id);
    register(scope, ns, "ceMarkConstructed", ce_mark_constructed, context_id);
    register(scope, ns, "ceMakeCustom", ce_make_custom, context_id);
    register(scope, ns, "ceFormAssociated", ce_form_associated, context_id);
    register(scope, ns, "ceDefineCheck", ce_define_check, context_id);
    register(scope, ns, "ceDefineEnd", ce_define_end, context_id);
    register(scope, ns, "ceConstructorDefinition", ce_constructor_definition, context_id);
    register(scope, ns, "ceTryUpgrades", ce_try_upgrades, context_id);
    register(scope, ns, "ceInitialize", ce_initialize, context_id);
    // (…and the stack's depth and deepest queue, and how many upgrades construct, a view on the isolate's one buffer)
    let store = {
        let reactions = &mut dom(scope).arena.ce_reactions;
        reactions.view.get_or_insert_with(|| v8::ArrayBuffer::new_backing_store_from_vec(vec![0u8; VIEW_LEN * 4]).make_shared()).clone()
    };
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    if let (Some(view), Some(key)) = (v8::Int32Array::new(scope, buffer, 0, VIEW_LEN), v8::String::new(scope, "ceStack")) {
        ns.set(scope, key.into(), view.into());
    }
}

// The elements a queue named, as an array of their objects, in the order enqueued.
fn elements<'s>(scope: &mut v8::PinScope<'s, '_>, queue: Vec<(NodeId, v8::Global<v8::Value>)>) -> v8::Local<'s, v8::Value> {
    let objects: Vec<v8::Local<'s, v8::Value>> = queue.into_iter().map(|(_, o)| v8::Local::new(scope, o)).collect();
    v8::Array::new_with_elements(scope, &objects).into()
}

// __dom.ceTakeQueue(depth) -> the element queue of the call at `depth` that returns (HTML "pop the element queue"),
// taken — the elements whose reactions it runs — and the deepest queue with an element moved to the one below it.
fn ce_take_queue(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let depth = args.get(0).int32_value(scope).unwrap_or(0).max(0) as usize;
    let reactions = &mut dom(scope).arena.ce_reactions;
    let queue = reactions.levels.get_mut(depth).map(std::mem::take).unwrap_or_default();
    let deepest = reactions.levels[..depth.min(reactions.levels.len())].iter().rposition(|q| !q.is_empty()).unwrap_or(0);
    reactions.set(DEEPEST, deepest as i32);
    rv.set(elements(scope, queue));
}

// __dom.ceTakeBackup() -> the backup element queue, taken, its microtask no longer queued. __dom.ceTakeBackup(cid) ->
// only the elements realm `cid` made, which goes before the microtask can run (a frame navigated, synchronously here).
fn ce_take_backup(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let realm = if args.length() > 0 { args.get(0).int32_value(scope) } else { None };
    let arena = &mut dom(scope).arena;
    let queue = match realm {
        None => arena.ce_reactions.take_backup(|_| true),
        Some(cid) => arena.take_backup_of(cid),
    };
    rv.set(elements(scope, queue));
}

// __dom.ceTakeReaction(nid) -> `[callback, args]`: the first of the element's reactions, taken from its queue —
// undefined once it is empty (HTML "invoke custom element reactions": an element's reactions run until none is left,
// those its callbacks enqueue included). One at a time, as the rest stay the queue's: a callback's own [CEReactions]
// call runs them, before what it enqueued itself.
fn ce_take_reaction(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let queues = &mut dom(scope).arena.ce_reactions.queues;
    let Some(queue) = queues.get_mut(&id) else { return };
    let Some(reaction) = queue.pop_front() else { return };
    if queue.is_empty() {
        queues.remove(&id);
    }
    let callback = v8::Local::new(scope, reaction.callback);
    let list: Vec<v8::Local<'_, v8::Value>> = reaction.args.into_iter().map(|a| v8::Local::new(scope, a)).collect();
    let list = v8::Array::new_with_elements(scope, &list);
    rv.set(v8::Array::new_with_elements(scope, &[callback, list.into()]).into());
}

// The scope's object of a weak handle in the engine's tables (`definition_object`, `callback_of`), where it is alive.
fn weak_local<'s>(scope: &mut v8::PinScope<'s, '_>, weak: Option<*const v8::Weak<v8::Value>>) -> Option<v8::Local<'s, v8::Value>> {
    // SAFETY: the tables are the isolate's, which `to_local` reads nothing of, and the entry outlives this call (nothing in
    // between frees one: an entry is let go of only as a realm goes or a page begins).
    weak.and_then(|w| unsafe { (*w).to_local(scope) })
}
// …held.
fn weak_global(scope: &mut v8::PinScope<'_, '_>, weak: Option<*const v8::Weak<v8::Value>>) -> Option<v8::Global<v8::Value>> {
    weak_local(scope, weak).map(|l| v8::Global::new(scope, l))
}

// A custom element name as a definition is keyed by: its code units, a lone surrogate among them kept apart from the
// U+FFFD a string makes of it (no valid custom element name has either, but one compares as the other).
pub(crate) fn name_key(units: &[u16]) -> String {
    let mut key = String::with_capacity(units.len());
    for unit in char::decode_utf16(units.iter().copied()) {
        match unit {
            Ok(c) => key.push(c),
            Err(e) => key.push_str(&format!("\0{:04x}", e.unpaired_surrogate())),
        }
    }
    key
}
// …of an argument: a one-byte string — any name a page writes in ASCII — straight, as it holds no surrogate.
fn name_key_arg(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> String {
    match v8::Local::<v8::String>::try_from(value) {
        Ok(string) if string.is_onebyte() => string.to_rust_string_lossy(scope),
        _ => name_key(&utf16_arg(scope, value)),
    }
}

// The values of an array argument, held.
fn held_list(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Vec<v8::Global<v8::Value>> {
    match v8::Local::<v8::Array>::try_from(value) {
        Ok(a) => (0..a.length()).filter_map(|i| a.get_index(scope, i)).map(|v| v8::Global::new(scope, v)).collect(),
        Err(_) => Vec::new(),
    }
}

// __dom.ceDefine(registry, name, localName, definition, callbacks, observed, constructor, flags, upgrade) -> `[id, queue]`:
// HTML define() from its step 15 — a custom element definition made in the calling realm, in registry `registry` (its
// code) — `definition` the bindings' object for it, `callbacks` its callbacks in `CALLBACKS` order (undefined for one it
// has not), `observed` the local names of the attributes it observes, `flags` its `DEFINE_*` — and its upgrade candidates
// given upgrade reactions (`upgrade_particular_elements`, `upgrade` the bindings' steps of one): its id, and whether the
// backup element queue's microtask is to be queued. (Its when-defined promise the bindings resolve, as it returns.)
fn ce_define(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let code = args.get(0).uint32_value(scope).unwrap_or(UNSET);
    let realm = realm_id(scope, &args);
    let name = name_key_arg(scope, args.get(1));
    let local_name = name_key_arg(scope, args.get(2));
    let object = v8::Weak::new(scope, args.get(3));
    let given: Vec<v8::Local<'_, v8::Value>> = match v8::Local::<v8::Array>::try_from(args.get(4)) {
        Ok(a) => (0..a.length()).filter_map(|i| a.get_index(scope, i)).collect(),
        Err(_) => Vec::new(),
    };
    let mut callbacks: Vec<Option<v8::Weak<v8::Value>>> =
        given.into_iter().map(|f| f.is_function().then(|| v8::Weak::new(scope, f))).collect();
    callbacks.resize_with(CALLBACKS, || None);
    let observed = match v8::Local::<v8::Array>::try_from(args.get(5)) {
        Ok(a) => {
            let names: Vec<v8::Local<'_, v8::Value>> = (0..a.length()).filter_map(|i| a.get_index(scope, i)).collect();
            names.into_iter().map(|v| utf16_arg(scope, v)).collect()
        }
        Err(_) => HashSet::new(),
    };
    let ctor = v8::Weak::new(scope, args.get(6));
    let hash = constructor_hash(args.get(6));
    let flags = args.get(7).uint32_value(scope).unwrap_or(0);
    let reactions = &mut dom(scope).arena.ce_reactions;
    let autonomous = local_name == name;
    let definition = Some(Definition { realm, object, ctor, autonomous, callbacks, observed, flags, construction: Vec::new() });
    // (…in a slot one a realm took left, which nothing names any more: `forget_definitions_of`)
    let id = match reactions.definitions.iter().position(Option::is_none) {
        Some(free) => {
            reactions.definitions[free] = definition;
            free as u32
        }
        None => {
            reactions.definitions.push(definition);
            reactions.definitions.len() as u32 - 1
        }
    };
    if let Some(hash) = hash {
        reactions.by_constructor.entry(hash).or_default().push(id);
    }
    reactions.count_definitions();
    let is = (!autonomous).then(|| name.clone());
    if let Some(registry) = code.checked_sub(FIRST_REGISTRY).and_then(|i| reactions.registries.get_mut(i as usize)).and_then(Option::as_mut) {
        if !autonomous {
            registry.builtins.entry(local_name.clone()).or_default().insert(name.clone(), id);
        }
        registry.named.insert(name, id);
    }
    let queue = upgrade_particular_elements(scope, code, id, &local_name, is.as_deref(), args.get(8));
    let answer = [v8::Integer::new_from_unsigned(scope, id).into(), v8::Boolean::new(scope, queue).into()];
    rv.set(v8::Array::new_with_elements(scope, &answer).into());
}

// A constructor's identity hash, which `by_constructor` keys its definitions by — none for a value no object.
fn constructor_hash(ctor: v8::Local<'_, v8::Value>) -> Option<i32> {
    v8::Local::<v8::Object>::try_from(ctor).ok().map(|o| o.get_identity_hash().get())
}

// HTML define() step 18: for a scoped registry, "upgrade particular elements within a document" for each document of its
// scoped document set, in the order they were associated with it; for a window's, within its realm's document. Whether
// the backup element queue's microtask is to be queued.
fn upgrade_particular_elements(scope: &mut v8::PinScope<'_, '_>, code: u32, def: u32, local_name: &str, is: Option<&str>, step: v8::Local<'_, v8::Value>) -> bool {
    let documents = {
        let arena = &dom(scope).arena;
        match arena.ce_reactions.registry(code) {
            Some(r) if r.scoped => r.documents.clone(),
            Some(r) => arena.realm_document(r.realm).into_iter().collect(),
            None => Vec::new(),
        }
    };
    let mut queue = false;
    for doc in documents {
        // (…all elements that are shadow-including descendants of the document whose registry is this one, in the HTML
        // namespace, of the definition's local name — and is value, for a customized built-in — in shadow-including tree
        // order)
        let candidates: Vec<NodeId> = {
            let arena = &dom(scope).arena;
            let Some(default) = arena.get(doc).filter(|n| n.kind == crate::dom::NodeKind::Document).and_then(|n| n.link.handle()).map(|h| window_code(h.window_registry())) else { continue };
            arena.shadow_including_elements(doc, |n| {
                n.is_html()
                    && exact_local_name(n) == local_name
                    && is.is_none_or(|is| n.is_value.as_deref().is_some_and(|v| name_key(v) == is))
                    && resolved_registry(n, default) == code
            })
        };
        for id in candidates {
            queue |= enqueue_upgrade(scope, id, def, step);
        }
    }
    queue
}

// An element's local name as definitions key it (`name_key`): the arena's, but exactly where it carries a lone surrogate.
fn exact_local_name(n: &crate::dom::NodeData) -> std::borrow::Cow<'_, str> {
    match &n.name_u16 {
        Some(exact) => std::borrow::Cow::Owned(name_key(&exact.local)),
        None => std::borrow::Cow::Borrowed(&n.local_name),
    }
}
// The registry of a node of a tree whose node document's window registry is `default` (`registry_for`, for a node of a
// known document): its own where one is set, none for the null registry or the tracking null.
fn resolved_registry(n: &crate::dom::NodeData, default: u32) -> u32 {
    match n.link.handle().map_or(UNSET, |h| h.registry()) {
        UNSET => default,
        TRACKING | NULL => NULL,
        code => code,
    }
}
// HTML "enqueue a custom element upgrade reaction" of element `id` by definition `def`: `step`, the bindings' steps of
// an upgrade, called on the element with the definition's object. Whether the backup element queue's microtask is to be
// queued.
fn enqueue_upgrade(scope: &mut v8::PinScope<'_, '_>, id: NodeId, def: u32, step: v8::Local<'_, v8::Value>) -> bool {
    let weak = dom(scope).arena.ce_reactions.definition_object(def);
    let Some(definition) = weak_global(scope, weak) else { return false };
    let element = crate::dom::node_value(scope, Some(id));
    if crate::dom::factory_threw(scope) || element.is_null_or_undefined() {
        return false;
    }
    let element = v8::Global::new(scope, element);
    let step = v8::Global::new(scope, step);
    dom(scope).arena.ce_reactions.enqueue(id, element, step, vec![definition])
}

// What define()'s checks refuse (`ceDefineCheck`), in its order: an invalid name; a name, or a constructor, the
// registry has a definition of already; `extends` in a scoped registry, naming a valid custom element name, or naming
// an element whose interface is HTMLUnknownElement; and a definition already running in the registry.
const DEFINE_INVALID_NAME: u32 = 1;
const DEFINE_NAME_USED: u32 = 2;
const DEFINE_CONSTRUCTOR_USED: u32 = 3;
const DEFINE_SCOPED_EXTENDS: u32 = 4;
const DEFINE_EXTENDS_CUSTOM: u32 = 5;
const DEFINE_EXTENDS_UNKNOWN: u32 = 6;
const DEFINE_RUNNING: u32 = 7;

// __dom.ceDefineCheck(registry, name, constructor, extends, extendsKnown) -> 0, the registry's "element definition is
// running" flag set — or what refuses the definition (`DEFINE_*` above): HTML define() steps 2-10, for registry
// `registry` (its code), `extends` null for none, `extendsKnown` whether its element interface is other than
// HTMLUnknownElement (the bindings' table, generated from the IDL). IsConstructor (step 1) is the bindings'.
fn ce_define_check(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let code = args.get(0).uint32_value(scope).unwrap_or(UNSET);
    let name = name_key_arg(scope, args.get(1));
    let ctor = args.get(2);
    let extends = (!args.get(3).is_null_or_undefined()).then(|| args.get(3).to_rust_string_lossy(scope));
    let known = args.get(4).is_true();
    let hash = constructor_hash(ctor);
    // (…valid by its characters, a lone surrogate the U+FFFD it stands for — the key keeps it apart only to look it up)
    let valid = crate::element_state::is_valid_custom_element_name(&args.get(1).to_rust_string_lossy(scope));
    let reactions = &mut dom(scope).arena.ce_reactions;
    let refusal = if !valid {
        DEFINE_INVALID_NAME
    } else if reactions.registry(code).is_some_and(|r| r.named.contains_key(&name)) {
        DEFINE_NAME_USED
    } else if hash.is_some_and(|h| reactions.registry_defined_by(code, ctor, h).is_some()) {
        DEFINE_CONSTRUCTOR_USED
    } else if extends.is_some() && reactions.is_scoped_registry(code) {
        DEFINE_SCOPED_EXTENDS
    } else if extends.as_deref().is_some_and(crate::element_state::is_valid_custom_element_name) {
        DEFINE_EXTENDS_CUSTOM
    } else if extends.is_some() && !known {
        DEFINE_EXTENDS_UNKNOWN
    } else if reactions.registry(code).is_some_and(|r| r.running) {
        DEFINE_RUNNING
    } else {
        0
    };
    if refusal == 0 {
        if let Some(r) = reactions.registry_mut(code) {
            r.running = true;
        }
    }
    rv.set_uint32(refusal);
}
// __dom.ceDefineEnd(registry) — its "element definition is running" flag unset (define() step 14's "then").
fn ce_define_end(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let code = args.get(0).uint32_value(scope).unwrap_or(UNSET);
    if let Some(r) = dom(scope).arena.ce_reactions.registry_mut(code) {
        r.running = false;
    }
}

// __dom.ceConstructorDefinition(constructor, registry) -> the bindings' object for registry `registry`'s definition whose
// constructor is `constructor` (getName(); the HTML element constructor's, in the window registry) — of any registry's,
// the latest made, where `registry` is undefined — or undefined.
fn ce_constructor_definition(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let ctor = args.get(0);
    let Some(hash) = constructor_hash(ctor) else { return };
    let code = (!args.get(1).is_undefined()).then(|| args.get(1).uint32_value(scope).unwrap_or(UNSET));
    let reactions = &dom(scope).arena.ce_reactions;
    let found = match code {
        None => reactions.defined_by(ctor, hash).last(),
        Some(code) => reactions.registry_defined_by(code, ctor, hash),
    };
    let weak = found.and_then(|d| reactions.definition_object(d));
    if let Some(object) = weak_local(scope, weak) {
        rv.set(object);
    }
}

// What `ceTryUpgrades` tries: the custom element candidates of a tree a clone, an import or a fragment parse made, each
// by its own registry (HTML "create an element" with the synchronous custom elements flag unset); the shadow-including
// inclusive descendants of a root whose registry is the one given (HTML `upgrade()`); or HTML `initialize()`'s.
const TRY_MADE: u32 = 0;
const TRY_REGISTRY: u32 = 1;
const TRY_INITIALIZE: u32 = 2;

// __dom.ceTryUpgrades(root, which, registry, upgrade) -> whether the backup element queue's microtask is to be queued:
// HTML "try to upgrade an element" — an upgrade reaction enqueued where its registry has a definition for it (`upgrade`
// the bindings' steps of one) — for each element `which` names under `root`, in their order (`try_upgrades`).
fn ce_try_upgrades(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(root) = crate::node_handle::nid_of(scope, args.get(0)) else { return rv.set_bool(false) };
    let which = args.get(1).uint32_value(scope).unwrap_or(TRY_MADE);
    let code = args.get(2).uint32_value(scope).unwrap_or(UNSET);
    let cid = realm_id(scope, &args);
    let queue = try_upgrades(scope, cid, root, args.get(0), which, code, args.get(3));
    rv.set_bool(queue);
}
// __dom.ceInitialize(root, registry, upgrade) -> HTML `CustomElementRegistry.initialize(root)` by registry `registry`
// (its code), `upgrade` the bindings' steps of an upgrade: null where a registry that is not scoped is refused the root
// (a NotSupportedError) — a document, or a node of another document than the one whose registry it is — else whether
// the backup element queue's microtask is to be queued. A document or a shadow root of the null registry is given this
// one (a document marked as initialized by it, whose creations it then is of), then each element of the root's inclusive
// descendants (tree order, no shadow tree's) whose registry is null — its document joining a scoped one's scoped
// document set — and each element whose registry it then is tried for an upgrade, those it was before the call too.
fn ce_initialize(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(handle) = crate::node_handle::handle_of(scope, args.get(0)) else { return };
    // SAFETY: the handle lives while its object, an argument, does.
    let handle = unsafe { handle.as_ref() };
    let code = args.get(1).uint32_value(scope).unwrap_or(UNSET);
    let cid = realm_id(scope, &args);
    let Some(root) = handle.nid() else {
        // (…an Attr, in no tree: step 1's check of its node document's registry, its handle's, and no element in it to
        // initialize — Chrome and Firefox return undefined)
        let scoped = dom(scope).arena.ce_reactions.is_scoped_registry(code);
        let doc = handle.document(scope);
        if scoped || doc.is_some_and(|d| registry_for(scope, cid, d.into()) == Some(code)) {
            rv.set_bool(false);
        }
        return;
    };
    let Some((document, shadow_root)) = dom(scope).arena.get(root).map(|n| (n.kind == crate::dom::NodeKind::Document, n.host.is_some())) else { return };
    if !dom(scope).arena.ce_reactions.is_scoped_registry(code) {
        if document {
            return;
        }
        // (…the root's own node document: one of a live tree keeps none, its realm's — not the caller's)
        let Some(doc) = crate::editing::document_of(scope, root) else { return };
        if registry_for(scope, cid, doc.into()) != Some(code) {
            return;
        }
    }
    // (…the null registry: none set and none to track — a document without a browsing context has no window registry)
    if (document || shadow_root) && registry_for(scope, cid, args.get(0)).is_none_or(|c| c < FIRST_REGISTRY) {
        let object = registry_value(scope, code);
        handle.set_registry(scope, code, v8::Local::<v8::Object>::try_from(object).ok());
        if document {
            dom(scope).arena.document_states.mark_ce_initialized(root);
        }
    }
    let queue = try_upgrades(scope, cid, root, args.get(0), TRY_INITIALIZE, code, args.get(2));
    rv.set_bool(queue);
}
// "Try to upgrade" each element `which` names under `root` (`root_value` its object): for `TRY_INITIALIZE`, after each
// element of `root`'s inclusive descendants (tree order) whose registry is null is given registry `code`, those whose
// registry it then is. Whether the backup element queue's microtask is to be queued.
fn try_upgrades(scope: &mut v8::PinScope<'_, '_>, cid: i32, root: NodeId, root_value: v8::Local<'_, v8::Value>, which: u32, code: u32, step: v8::Local<'_, v8::Value>) -> bool {
    // (…what a node of the root's tree with no registry set has: its node document's window registry)
    let default = document_window_registry(scope, cid, root_value);
    if which == TRY_INITIALIZE {
        initialize_registries(scope, root, code, default);
    }
    let elements: Vec<(NodeId, u32)> = {
        let arena = &dom(scope).arena;
        let reactions = &arena.ce_reactions;
        let look_up = |n: &crate::dom::NodeData| {
            let is = n.is_value.as_deref().map(name_key);
            reactions.look_up(resolved_registry(n, default), &exact_local_name(n), is.as_deref())
        };
        let picked: Vec<NodeId> = match which {
            TRY_REGISTRY => arena.shadow_including_elements(root, |n| resolved_registry(n, default) == code),
            TRY_INITIALIZE => arena.inclusive_elements(root, |n| resolved_registry(n, default) == code),
            _ => arena.shadow_including_elements(root, |n| n.is_html() && (n.local_name.contains('-') || n.is_value.is_some())),
        };
        picked.into_iter().filter_map(|id| arena.get(id).filter(|n| n.is_html()).and_then(look_up).map(|d| (id, d))).collect()
    };
    let mut queue = false;
    for (id, def) in elements {
        queue |= enqueue_upgrade(scope, id, def, step);
    }
    queue
}
// The window registry of the node document of the node `value` is (a document's own) — `NULL` for one without a
// browsing context.
fn document_window_registry(scope: &mut v8::PinScope<'_, '_>, cid: i32, value: v8::Local<'_, v8::Value>) -> u32 {
    let Some(handle) = crate::node_handle::handle_of(scope, value) else { return NULL };
    // SAFETY: the handle lives while its object, an argument, does.
    let handle = unsafe { handle.as_ref() };
    let code = if let Some(doc) = handle.document(scope) {
        // SAFETY: as above — the document is held by the node's handle.
        crate::node_handle::handle_of(scope, doc.into()).map_or(UNSET, |d| unsafe { d.as_ref() }.window_registry())
    } else if handle.nid().and_then(|id| dom(scope).arena.get(id)).is_some_and(|n| n.kind == crate::dom::NodeKind::Document) {
        handle.window_registry()
    } else {
        dom(scope).arena.ce_reactions.window_registries.get(&cid).copied().unwrap_or(UNSET)
    };
    window_code(code)
}
// A document's window registry as a node's resolves: `NULL` for none (`UNSET`, a document without a browsing context).
fn window_code(code: u32) -> u32 {
    if code == UNSET { NULL } else { code }
}
// HTML initialize() step 4: each element of `root`'s inclusive descendants whose registry is null given `code`'s — its
// node document joining the scoped document set of a scoped one.
fn initialize_registries(scope: &mut v8::PinScope<'_, '_>, root: NodeId, code: u32, default: u32) {
    let ids = dom(scope).arena.inclusive_elements(root, |n| resolved_registry(n, default) == NULL);
    if ids.is_empty() {
        return;
    }
    // (…the association a handle's: each element's object made, where the parser made it none yet)
    for &id in &ids {
        crate::dom::node_value(scope, Some(id));
    }
    let handles: Vec<*const crate::node_handle::NodeHandle> = {
        let arena = &dom(scope).arena;
        ids.into_iter().filter_map(|id| arena.get(id).and_then(|n| n.link.handle()).map(|h| h as *const _)).collect()
    };
    let object = registry_value(scope, code);
    let object = v8::Local::<v8::Object>::try_from(object).ok();
    for &h in &handles {
        // SAFETY: the handles of the root's tree, which the arena holds; nothing in between runs script.
        unsafe { &*h }.set_registry(scope, code, object);
    }
    if dom(scope).arena.ce_reactions.is_scoped_registry(code) {
        let doc = dom(scope).arena.shadow_including_root(root);
        let doc = Some(doc).filter(|&d| dom(scope).arena.is_document(d));
        // (…a root no document's tree: its node document's, which its handle holds)
        let doc = doc.or_else(|| {
            let h = *handles.first()?;
            // SAFETY: as above.
            let object = unsafe { &*h }.document(scope)?;
            crate::node_handle::nid_of(scope, object.into())
        });
        if let Some(doc) = doc {
            dom(scope).arena.ce_reactions.associate_document(code, doc);
        }
    }
}

// __dom.ceNamed(registry, name) -> the bindings' object for registry `registry`'s definition named `name`, or undefined.
fn ce_named(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let code = args.get(0).uint32_value(scope).unwrap_or(UNSET);
    let name = name_key_arg(scope, args.get(1));
    let reactions = &dom(scope).arena.ce_reactions;
    let found = reactions.registry(code).and_then(|r| r.named.get(&name)).and_then(|&id| reactions.definition_object(id));
    if let Some(object) = weak_local(scope, found) {
        rv.set(object);
    }
}

// __dom.ceLookUp(registry, localName, isValue) -> the bindings' object for the definition HTML "look up a custom element
// definition" finds in registry `registry` (`look_up`; `isValue` undefined for none), or undefined.
fn ce_look_up(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let code = args.get(0).uint32_value(scope).unwrap_or(UNSET);
    let local_name = name_key_arg(scope, args.get(1));
    let is = (!args.get(2).is_null_or_undefined()).then(|| name_key_arg(scope, args.get(2)));
    let reactions = &dom(scope).arena.ce_reactions;
    let found = reactions.look_up(code, &local_name, is.as_deref()).and_then(|id| reactions.definition_object(id));
    if let Some(object) = weak_local(scope, found) {
        rv.set(object);
    }
}

// `id`, where that slot still holds the bindings' object `value` (a definition object keeps the id it was given, which a
// slot a realm freed may be another's by now).
fn definition_id(scope: &mut v8::PinScope<'_, '_>, id: v8::Local<'_, v8::Value>, value: v8::Local<'_, v8::Value>) -> Option<u32> {
    let id = id.uint32_value(scope).filter(|_| id.is_number())?;
    let held = dom(scope).arena.ce_reactions.definition_object(id)?;
    // SAFETY: as `weak_local`'s.
    (unsafe { &*held } == &value).then_some(id)
}

// __dom.ceHook(nid, element, which, args) -> whether the backup element queue's microtask is to be queued: the element's
// definition's `which` callback, where it has one, enqueued with `args` (an array, or none).
fn ce_hook(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let which = args.get(2).int32_value(scope).unwrap_or(-1).max(0) as usize;
    let weak = dom(scope).arena.ce_reactions.callback_of(id, which);
    let Some(callback) = weak_global(scope, weak) else { return rv.set_bool(false) };
    let element = v8::Global::new(scope, args.get(1));
    let list = held_list(scope, args.get(3));
    rv.set_bool(dom(scope).arena.ce_reactions.enqueue(id, element, callback, list));
}

// __dom.ceEnqueueUpgrade(nid, element, upgrade, args) -> whether the backup element queue's microtask is to be queued: HTML
// "enqueue a custom element upgrade reaction" — `upgrade`, the bindings' steps that upgrade the element, called on it with
// `args` (its definition's constructor) as its reactions run — however often it is enqueued: the element joins the
// element queue of the call that enqueued it each time, and an upgrade it no longer owes returns at once ("upgrade an
// element" step 1), so a constructor that moves a later element of its own fragment upgrades it before it goes on
// (Chrome, Firefox).
fn ce_enqueue_upgrade(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let element = v8::Global::new(scope, args.get(1));
    let upgrade = v8::Global::new(scope, args.get(2));
    let list = held_list(scope, args.get(3));
    rv.set_bool(dom(scope).arena.ce_reactions.enqueue(id, element, upgrade, list));
}

// __dom.ceSubtreeHook(rootNid, which) -> whether the backup element queue's microtask is to be queued: `which` enqueued
// for every custom element of the root's shadow-including inclusive descendants whose definition
// has it, in shadow-including tree order — the connected and disconnected callbacks a tree change owes. With
// `which` CONNECTED_MOVE, an element whose definition has no connectedMoveCallback is owed its disconnected and connected
// callbacks instead (HTML "Reactions to atomic move are called in order of element").
fn ce_subtree_hook(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(root) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let which = args.get(1).int32_value(scope).unwrap_or(-1).max(0) as usize;
    let cid = realm_id(scope, &args);
    let mut queue = false;
    for id in realm(scope, cid).custom_elements_in(root) {
        queue |= enqueue_callback(scope, id, which, &[]);
    }
    rv.set_bool(queue);
}
// …enqueued for the one element `id`, its arguments `list`.
pub(crate) fn enqueue_callback(scope: &mut v8::PinScope<'_, '_>, id: NodeId, which: usize, list: &[v8::Global<v8::Value>]) -> bool {
    let weak: Vec<*const v8::Weak<v8::Value>> = {
        let reactions = &dom(scope).arena.ce_reactions;
        let mv = which == CONNECTED_MOVE && reactions.callback_of(id, CONNECTED_MOVE).is_none();
        let order: &[usize] = if mv { &[DISCONNECTED, CONNECTED] } else { std::slice::from_ref(&which) };
        order.iter().filter_map(|&w| reactions.callback_of(id, w)).collect()
    };
    let callbacks: Vec<v8::Global<v8::Value>> = weak.into_iter().filter_map(|w| weak_global(scope, Some(w))).collect();
    if callbacks.is_empty() {
        return false;
    }
    let element = crate::dom::node_value(scope, Some(id));
    let element = v8::Global::new(scope, element);
    let mut queue = false;
    for callback in callbacks {
        queue |= dom(scope).arena.ce_reactions.enqueue(id, element.clone(), callback, list.to_vec());
    }
    queue
}

// __dom.ceAttributeChanged(nid, element, localName, oldValue, value, namespace) -> whether the backup element queue's
// microtask is to be queued: the element's attributeChangedCallback enqueued with the change, where its definition
// observes the attribute (HTML "handle attribute changes" step 2).
fn ce_attribute_changed(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let name = utf16_arg(scope, args.get(2));
    rv.set_bool(enqueue_attribute_changed(scope, id, args.get(1), &name, [args.get(3), args.get(4), args.get(5)]));
}
// …the engine's: the change of the attribute `name` of `id` (`element`), `[oldValue, value, namespace]`.
pub(crate) fn enqueue_attribute_changed(scope: &mut v8::PinScope<'_, '_>, id: NodeId, element: v8::Local<'_, v8::Value>, name: &[u16], change: [v8::Local<'_, v8::Value>; 3]) -> bool {
    let callback = {
        let reactions = &dom(scope).arena.ce_reactions;
        reactions
            .definition_of(id)
            .filter(|d| d.observed.iter().any(|o| o[..] == *name))
            .and_then(|d| d.callbacks[ATTRIBUTE_CHANGED].as_ref())
            .map(|w| w as *const _)
    };
    let Some(callback) = weak_global(scope, callback) else { return false };
    let element = v8::Global::new(scope, element);
    let name = crate::dom::utf16_value(scope, name);
    let list = [name, change[0], change[1], change[2]].map(|v| v8::Global::new(scope, v)).to_vec();
    dom(scope).arena.ce_reactions.enqueue(id, element, callback, list)
}

// __dom.ceMakeRegistry(registry, scoped) -> its code: a CustomElementRegistry made in the calling realm, which a node's
// association names it by.
fn ce_make_registry(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let realm = realm_id(scope, &args);
    let object = v8::Weak::new(scope, args.get(0));
    let scoped = args.get(1).is_true();
    let reactions = &mut dom(scope).arena.ce_reactions;
    let registry = Registry { object, realm, scoped, named: HashMap::new(), builtins: HashMap::new(), running: false, documents: Vec::new() };
    reactions.registries.push(Some(registry));
    let code = FIRST_REGISTRY + reactions.registries.len() as u32 - 1;
    if scoped {
        reactions.any_scoped = true;
    } else {
        reactions.window_registries.insert(realm, code);
    }
    rv.set_uint32(code);
}

// __dom.ceRegistryOf(node, trackingNull) -> the node's registry association: undefined for none set, `trackingNull` (the
// bindings' sentinel) for the template contents' tracking null, null for the null registry, else the registry — undefined
// too for one its realm took with it.
fn ce_registry_of(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(handle) = crate::node_handle::handle_of(scope, args.get(0)) else { return };
    // SAFETY: the handle lives while its object, an argument, does.
    let code = unsafe { handle.as_ref() }.registry();
    match code {
        UNSET => {}
        TRACKING => rv.set(args.get(1)),
        NULL => rv.set_null(),
        _ => rv.set(registry_value(scope, code)),
    }
}

// __dom.ceSetRegistry(node, code, registry) — the node's registry association becomes `code` (`UNSET`, `TRACKING`,
// `NULL`, or `registry`'s from `ceMakeRegistry`), which the node then holds.
fn ce_set_registry(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(handle) = crate::node_handle::handle_of(scope, args.get(0)) else { return };
    let code = args.get(1).uint32_value(scope).unwrap_or(UNSET);
    let object = v8::Local::<v8::Object>::try_from(args.get(2)).ok().filter(|_| code >= FIRST_REGISTRY);
    // SAFETY: as above.
    unsafe { handle.as_ref() }.set_registry(scope, code, object);
}

// DOM "clone a node": the copy's registry association the node's — a registry (not one its realm took with it), the
// null registry or the tracking null; none set stays none.
pub(crate) fn copy_registry(scope: &mut v8::PinScope<'_, '_>, from: &crate::node_handle::NodeHandle, to: &crate::node_handle::NodeHandle) {
    let code = from.registry();
    // (…a window's the copy's document's, which none set tracks: DOM "clone a single node" step 2.3)
    if code == UNSET || dom(scope).arena.ce_reactions.is_window_registry(code) {
        return;
    }
    let object = (code >= FIRST_REGISTRY).then(|| registry_value(scope, code)).and_then(|v| v8::Local::<v8::Object>::try_from(v).ok());
    if code >= FIRST_REGISTRY && object.is_none() {
        return;
    }
    to.set_registry(scope, code, object);
}

// The value a registry code is to the bindings: null for none (`UNSET` or `NULL` — a window's of a document without a
// browsing context), else the registry, undefined for one its realm took with it.
fn registry_value<'s>(scope: &mut v8::PinScope<'s, '_>, code: u32) -> v8::Local<'s, v8::Value> {
    if code < FIRST_REGISTRY {
        return v8::null(scope).into();
    }
    let object = dom(scope).arena.ce_reactions.registry(code).map(|r| r.object.clone());
    object.and_then(|w| w.to_local(scope)).map_or_else(|| v8::undefined(scope).into(), Into::into)
}

// The registry of the node `value` is the object of, as HTML resolves it (an element's, a shadow root's, a document's):
// its own where one is set — none for the null registry or the template contents' null — else its node document's window
// registry (a document's own), or, for a node with no document, the calling realm's window registry.
pub(crate) fn registry_for(scope: &mut v8::PinScope<'_, '_>, cid: i32, value: v8::Local<'_, v8::Value>) -> Option<u32> {
    let handle = crate::node_handle::handle_of(scope, value)?;
    // SAFETY: the handle lives while its object, an argument, does.
    let handle = unsafe { handle.as_ref() };
    match handle.registry() {
        UNSET => {}
        TRACKING | NULL => return Some(NULL),
        code => return Some(code),
    }
    if let Some(doc) = handle.document(scope) {
        let doc = crate::node_handle::handle_of(scope, doc.into())?;
        // SAFETY: as above — the document is held by the node's handle.
        return Some(unsafe { doc.as_ref() }.window_registry());
    }
    let is_document = handle.nid().and_then(|id| dom(scope).arena.get(id)).is_some_and(|n| n.kind == crate::dom::NodeKind::Document);
    if is_document {
        return Some(handle.window_registry());
    }
    dom(scope).arena.ce_reactions.window_registries.get(&cid).copied()
}

// __dom.ceRegistryForeign(document, code) -> whether `code`, a registry a page asks a node of `document` to have, is one DOM
// refuses it: a global custom element registry that is not the document's.
fn ce_registry_foreign(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let code = args.get(1).uint32_value(scope).unwrap_or(UNSET);
    // SAFETY: the handle lives while its object, an argument, does.
    let own = crate::node_handle::handle_of(scope, args.get(0)).map_or(UNSET, |h| unsafe { h.as_ref() }.window_registry());
    rv.set_bool(code != own && dom(scope).arena.ce_reactions.is_window_registry(code));
}

// __dom.ceRegistryFor(node) -> the node's registry, as `registry_for` resolves it: null for the null registry.
fn ce_registry_for(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope, &args);
    let code = registry_for(scope, cid, args.get(0)).unwrap_or(NULL);
    rv.set(registry_value(scope, code));
}

// __dom.ceDefinitionFor(element) -> the bindings' object for the definition HTML "look up a custom element definition"
// finds for the element in its registry — an HTML element, by its local name and is value — or undefined.
fn ce_definition_for(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope, &args);
    let def = definition_for(scope, cid, args.get(0));
    let found = def.and_then(|d| dom(scope).arena.ce_reactions.definition_object(d));
    if let Some(object) = weak_local(scope, found) {
        rv.set(object);
    }
}
// …the definition's number, of the element `value` (its object).
fn definition_for(scope: &mut v8::PinScope<'_, '_>, cid: i32, value: v8::Local<'_, v8::Value>) -> Option<u32> {
    let handle = crate::node_handle::handle_of(scope, value)?;
    // SAFETY: the handle lives while its object, an argument, does.
    let id = unsafe { handle.as_ref() }.nid()?;
    let code = registry_for(scope, cid, value)?;
    let d = dom(scope);
    let n = d.arena.get(id).filter(|n| n.kind == crate::dom::NodeKind::Element && n.is_html())?;
    // (…its local name as the arena has it, with no copy — but exactly where it carries a lone surrogate)
    let is = n.is_value.as_deref().map(name_key);
    d.arena.ce_reactions.look_up(code, &exact_local_name(n), is.as_deref())
}
// The `DEFINE_*` flags of the definition the element `value` (its object) looks up — None where it finds none.
fn definition_flags(scope: &mut v8::PinScope<'_, '_>, cid: i32, value: v8::Local<'_, v8::Value>) -> Option<u32> {
    let def = definition_for(scope, cid, value)?;
    dom(scope).arena.ce_reactions.definitions.get(def as usize)?.as_ref().map(|d| d.flags)
}
// Whether it disables a shadow root (`disabledFeatures`' "shadow", as define() read it).
pub(crate) fn shadow_disabled(scope: &mut v8::PinScope<'_, '_>, cid: i32, value: v8::Local<'_, v8::Value>) -> bool {
    definition_flags(scope, cid, value).is_some_and(|flags| flags & DEFINE_DISABLE_SHADOW != 0)
}
// …and what it says of internals: disabled (its "internals"), allowed, or no definition to say it.
#[derive(PartialEq)]
pub(crate) enum Internals {
    Undefined,
    Disabled,
    Allowed,
}
pub(crate) fn internals_of(scope: &mut v8::PinScope<'_, '_>, cid: i32, value: v8::Local<'_, v8::Value>) -> Internals {
    match definition_flags(scope, cid, value) {
        None => Internals::Undefined,
        Some(flags) if flags & DEFINE_DISABLE_INTERNALS != 0 => Internals::Disabled,
        Some(_) => Internals::Allowed,
    }
}

// The registry objects the handles `registry_insertion_steps` took a registry away from held no longer — a node pinned to
// a frame's window registry, moved into template contents, kept that realm alive.
pub(crate) fn release_registries(scope: &mut v8::PinScope<'_, '_>, released: Vec<*const crate::node_handle::NodeHandle>) {
    for h in released {
        // SAFETY: the handles of nodes the insertion just moved, which the arena holds while they are in its trees.
        let h = unsafe { &*h };
        h.set_registry(scope, h.registry(), None);
    }
}

// __dom.ceKeepNull(shadowRoot) / ceSetKeepNull(shadowRoot, keep) — whether the shadow root keeps its null registry as it
// is adopted (HTML "keep custom element registry null": a declarative `shadowrootcustomelementregistry` root's).
fn ce_keep_null(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(handle) = crate::node_handle::handle_of(scope, args.get(0)) else { return rv.set_bool(false) };
    // SAFETY: the handle lives while its object, an argument, does.
    rv.set_bool(unsafe { handle.as_ref() }.keep_null());
}
fn ce_set_keep_null(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(handle) = crate::node_handle::handle_of(scope, args.get(0)) else { return };
    // SAFETY: as above.
    unsafe { handle.as_ref() }.set_keep_null(args.get(1).is_true());
}

// __dom.ceRestamp(rootNid, match, code, registry, elementsOnly) — the registry association of the root and of each node of
// its tree under it (not a shadow tree's, nor a template's contents; elements only where `elementsOnly`) whose association
// `match` names — a bit per code, `1 << UNSET` and on — becomes `code` (`registry`'s, where it is one): what a parse or a
// declarative shadow root stamps on the nodes it made.
fn ce_restamp(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(root) = nid_arg(scope, &args, 0) else { return };
    let matching = args.get(1).uint32_value(scope).unwrap_or(0);
    let code = args.get(2).uint32_value(scope).unwrap_or(UNSET);
    let object = v8::Local::<v8::Object>::try_from(args.get(3)).ok().filter(|_| code >= FIRST_REGISTRY);
    let elements_only = args.get(4).is_true();
    let cid = realm_id(scope, &args);
    let handles: Vec<*const crate::node_handle::NodeHandle> = {
        let arena = realm(scope, cid);
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let Some(n) = arena.get(id) else { continue };
            if let Some(h) = n.link.handle().filter(|_| !elements_only || n.kind == crate::dom::NodeKind::Element) {
                if h.registry() < FIRST_REGISTRY && matching & (1 << h.registry()) != 0 {
                    out.push(h as *const _);
                }
            }
            stack.extend(n.children.iter().copied());
        }
        out
    };
    for h in handles {
        // SAFETY: the handles of the root's tree, which the arena holds; nothing in between runs script.
        unsafe { &*h }.set_registry(scope, code, object);
    }
}

// What "upgrade an element" asks of the bindings (`ceUpgrade`): its constructor constructed, or a NotSupportedError
// thrown in its stead (its definition disables a shadow root it has); and the backup element queue's microtask queued.
const UPGRADE_CONSTRUCT: u32 = 1;
const UPGRADE_SHADOW_REFUSED: u32 = 2;
const UPGRADE_BACKUP: u32 = 4;

// The element `value` is the object of, and its realm's state bits.
fn element_of(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<(NodeId, i32, u32)> {
    let id = crate::node_handle::nid_of(scope, value)?;
    let n = dom(scope).arena.get(id).filter(|n| n.kind == crate::dom::NodeKind::Element)?;
    Some((id, n.realm, n.state))
}
// …its custom element state bits under `STATE_UPGRADED | STATE_PRECUSTOMIZED | STATE_CUSTOM | STATE_FORM_ASSOCIATED`
// written, in the realm whose node it is: a `:defined` it changes restyles that realm's tree.
fn set_custom_state(scope: &mut v8::PinScope<'_, '_>, id: NodeId, home: i32, bits: u32) {
    use crate::dom::{STATE_CUSTOM, STATE_FORM_ASSOCIATED, STATE_PRECUSTOMIZED, STATE_UPGRADED};
    let mask = STATE_UPGRADED | STATE_PRECUSTOMIZED | STATE_CUSTOM | STATE_FORM_ASSOCIATED;
    let arena = realm(scope, home);
    if let Some(had) = arena.get(id).map(|n| n.state).filter(|had| had & mask != bits) {
        arena.set_state(id, (had & !mask) | bits);
    }
}

// __dom.ceUpgrade(element, id, definition) -> what is left to the bindings (`UPGRADE_*`; 0 for nothing): HTML "upgrade
// an element" up to its constructor — for an element in state "undefined" or "uncustomized" (one any other returns at
// once), its definition the bindings' object `definition` (`id`): its definition set and its state "failed" (what a
// re-entrant upgrade returns on), an attributeChanged reaction enqueued for each attribute in its attribute list, in
// order, where the definition observes it, and a connected one where it is connected; the element pushed onto the
// definition's construction stack; and, where the definition disables a shadow root the element has, a NotSupportedError
// to throw, else its state "precustomized" and its constructor to construct. Its `ceUpgradeEnd` ends it, either way.
fn ce_upgrade(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    use crate::dom::{STATE_PRECUSTOMIZED, STATE_UPGRADED};
    let element = args.get(0);
    let Some((id, home, state)) = element_of(scope, element) else { return rv.set_uint32(0) };
    if state & STATE_UPGRADED != 0 {
        return rv.set_uint32(0);
    }
    let Some(def) = definition_id(scope, args.get(1), args.get(2)) else { return rv.set_uint32(0) };
    dom(scope).arena.ce_reactions.custom.insert(id, def);
    set_custom_state(scope, id, home, STATE_UPGRADED);
    let (attributes, connected, has_shadow) = {
        let arena = realm(scope, home);
        let Some(n) = arena.get(id) else { return rv.set_uint32(0) };
        let attributes: Vec<(String, Vec<u16>, Vec<u16>)> = n
            .attributes
            .iter()
            .map(|(key, _)| {
                let (ns, local) = n.attribute_name(key);
                (ns.to_owned(), local.encode_utf16().collect(), n.attr_units(key).map(|v| v.into_owned()).unwrap_or_default())
            })
            .collect();
        let has_shadow = n.shadow_root.is_some();
        (attributes, arena.is_connected(id), has_shadow)
    };
    let mut queue = false;
    for (ns, local, value) in attributes {
        let ns: v8::Local<'_, v8::Value> = if ns.is_empty() { v8::null(scope).into() } else { v8::String::new(scope, &ns).map_or_else(|| v8::null(scope).into(), Into::into) };
        let value = crate::dom::utf16_value(scope, &value);
        let null = v8::null(scope).into();
        queue |= enqueue_attribute_changed(scope, id, element, &local, [null, value, ns]);
    }
    if connected {
        let weak = dom(scope).arena.ce_reactions.callback_of(id, CONNECTED);
        if let Some(callback) = weak_global(scope, weak) {
            let element = v8::Global::new(scope, element);
            queue |= dom(scope).arena.ce_reactions.enqueue(id, element, callback, Vec::new());
        }
    }
    let held = v8::Global::new(scope, element);
    let reactions = &mut dom(scope).arena.ce_reactions;
    let Some(definition) = reactions.definitions.get_mut(def as usize).and_then(Option::as_mut) else { return rv.set_uint32(0) };
    definition.construction.push(Some(held));
    let refused = definition.flags & DEFINE_DISABLE_SHADOW != 0 && has_shadow;
    reactions.active.push(Active { def, registry: None });
    reactions.upgrading.push(id);
    reactions.set(CONSTRUCTING, reactions.active.len() as i32);
    if !refused {
        set_custom_state(scope, id, home, STATE_UPGRADED | STATE_PRECUSTOMIZED);
    }
    let backup = if queue { UPGRADE_BACKUP } else { 0 };
    rv.set_uint32(backup | if refused { UPGRADE_SHADOW_REFUSED } else { UPGRADE_CONSTRUCT });
}

// __dom.ceUpgradeEnd(element, id, definition, constructed) — the upgrade `ceUpgrade` began, ended: the last entry of its
// definition's construction stack removed, and then — its constructor having `constructed` the element — its state
// "custom" (a form-associated custom element where the definition is form-associated); else its definition taken back
// and its reaction queue emptied, its state left "failed" or "precustomized" as it was.
fn ce_upgrade_end(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    use crate::dom::{STATE_CUSTOM, STATE_FORM_ASSOCIATED, STATE_UPGRADED};
    // (…the map's entry and the construction stack's taken back first, whatever became of the element: its node freed as
    // its constructor ran ends nothing else)
    let def = definition_id(scope, args.get(1), args.get(2));
    if let Some(def) = def {
        dom(scope).arena.ce_reactions.pop_active(def, false);
    }
    let id = crate::node_handle::nid_of(scope, args.get(0));
    let reactions = &mut dom(scope).arena.ce_reactions;
    if let Some(at) = id.and_then(|id| reactions.upgrading.iter().rposition(|&e| e == id)) {
        reactions.upgrading.remove(at);
    }
    let Some((id, home, _)) = element_of(scope, args.get(0)) else { return };
    let reactions = &mut dom(scope).arena.ce_reactions;
    // (…a definition whose realm went as its constructor ran — a frame it removed — made it nothing: taken back, as a
    // failure's is, the element left "precustomized")
    let Some(def) = def else {
        reactions.custom.remove(&id);
        reactions.queues.remove(&id);
        return;
    };
    if !args.get(3).is_true() {
        reactions.custom.remove(&id);
        reactions.queues.remove(&id);
        return;
    }
    let associated = reactions.definitions.get(def as usize).and_then(Option::as_ref).is_some_and(|d| d.flags & DEFINE_FORM_ASSOCIATED != 0);
    set_custom_state(scope, id, home, STATE_UPGRADED | STATE_CUSTOM | if associated { STATE_FORM_ASSOCIATED } else { 0 });
}

// __dom.ceFormAssociated(element) -> whether it is a form-associated custom element: one whose custom element definition —
// set as its upgrade or its constructor began, taken back where the upgrade failed — is form-associated.
fn ce_form_associated(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let associated = crate::node_handle::nid_of(scope, args.get(0))
        .and_then(|id| dom(scope).arena.ce_reactions.definition_of(id))
        .is_some_and(|d| d.flags & DEFINE_FORM_ASSOCIATED != 0);
    rv.set_bool(associated);
}

// __dom.ceMakeCustom(element, id, definition) — an element its constructor makes custom (HTML's HTML element
// constructor, its definition's construction stack empty: a direct `new`, or "create an element" constructing
// synchronously): its definition the bindings' object `definition` (`id`), its state "custom".
fn ce_make_custom(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    use crate::dom::{STATE_CUSTOM, STATE_FORM_ASSOCIATED, STATE_UPGRADED};
    let Some((id, home, _)) = element_of(scope, args.get(0)) else { return };
    let Some(def) = definition_id(scope, args.get(1), args.get(2)) else { return };
    let reactions = &mut dom(scope).arena.ce_reactions;
    reactions.custom.insert(id, def);
    let associated = reactions.definitions.get(def as usize).and_then(Option::as_ref).is_some_and(|d| d.flags & DEFINE_FORM_ASSOCIATED != 0);
    set_custom_state(scope, id, home, STATE_UPGRADED | STATE_CUSTOM | if associated { STATE_FORM_ASSOCIATED } else { 0 });
}

// __dom.ceConstructingDefinition(newTarget) -> the bindings' object for the definition an upgrade constructs by
// `newTarget`, or undefined: HTML's "active custom element constructor map"[NewTarget], as "upgrade an element" sets it —
// the definition of the element's registry, whatever realm's HTML element constructor its `super()` reaches.
fn ce_constructing_definition(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let reactions = &dom(scope).arena.ce_reactions;
    let weak = reactions.constructing_by(args.get(0)).and_then(|a| reactions.definition_object(a.def));
    if let Some(object) = weak_local(scope, weak) {
        rv.set(object);
    }
}

// __dom.ceConstructionTop(newTarget) -> the last entry of the construction stack of the definition an upgrade constructs
// by `newTarget` (HTML's HTML element constructor, step 11): the element, null for the "already constructed" marker — or
// undefined where no upgrade constructs by it (the stack empty: a direct `new`, or "create an element"'s).
fn ce_construction_top(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let reactions = &dom(scope).arena.ce_reactions;
    let Some(active) = reactions.constructing_by(args.get(0)) else { return };
    let weak = reactions.definition_object(active.def);
    let registry = active.registry.clone();
    let top = reactions.definitions[active.def as usize].as_ref().map(|d| d.construction.last().cloned());
    let Some(definition) = weak_local(scope, weak) else { return };
    let registry: v8::Local<'_, v8::Value> = registry.map_or_else(|| v8::undefined(scope).into(), |r| v8::Local::new(scope, r));
    let top: v8::Local<'_, v8::Value> = match top.flatten() {
        Some(Some(element)) => v8::Local::new(scope, element),
        Some(None) => v8::null(scope).into(),
        None => v8::undefined(scope).into(),
    };
    rv.set(v8::Array::new_with_elements(scope, &[definition, registry, top]).into());
}

// __dom.ceCreating(id, definition, registry) / ceCreated(id, definition) — HTML "create an element" with the synchronous
// custom elements flag, around its construction of definition `definition`'s (`id`) constructor: the active custom
// element constructor map's entry for it set, the element created with `registry` (the bindings' value), and taken
// back.
fn ce_creating(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(def) = definition_id(scope, args.get(0), args.get(1)) else { return };
    let registry = Some(v8::Global::new(scope, args.get(2)));
    let reactions = &mut dom(scope).arena.ce_reactions;
    reactions.active.push(Active { def, registry });
    reactions.set(CONSTRUCTING, reactions.active.len() as i32);
}
fn ce_created(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if let Some(def) = definition_id(scope, args.get(0), args.get(1)) {
        dom(scope).arena.ce_reactions.pop_active(def, true);
    }
}
// __dom.ceMarkConstructed(newTarget) — that entry replaced with the "already constructed" marker (step 14): a second
// `super()` of the same constructor throws.
fn ce_mark_constructed(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let reactions = &mut dom(scope).arena.ce_reactions;
    let Some(def) = reactions.constructing_by(args.get(0)).map(|a| a.def) else { return };
    if let Some(top) = reactions.definitions[def as usize].as_mut().and_then(|d| d.construction.last_mut()) {
        *top = None;
    }
}

// What a form-associated custom element's reset re-derives (`ceFormStateReset`): its form owner, its disabled state.
const FORM_OWNER: u32 = 1;
const FORM_DISABLED_STATE: u32 = 2;

// __dom.ceFormStateReset(nid, element, which) -> whether the backup element queue's microtask is to be queued: a
// form-associated custom element's form owner (HTML "reset the form owner", `which` & 1) and disabled state (`which` &
// 2) re-derived, and where either is another than its callbacks were last told, its formAssociatedCallback (the new
// owner) or formDisabledCallback (whether it is disabled) enqueued — a new owner noted (`note_state_changed`).
fn ce_form_state_reset(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let which = args.get(2).uint32_value(scope).unwrap_or(0);
    let cid = realm_id(scope, &args);
    rv.set_bool(reset_form_state(scope, cid, id, args.get(1), which));
}
// __dom.ceFormOwnersReset(rootNid) -> the same for the form-associated custom elements of the root's tree whose `form`
// attribute names their owner (HTML: "an element with an ID is inserted into or removed from the Document, or its ID
// changes" — each resets its form owner, its formAssociatedCallback enqueued where it is another now). In a document
// only those naming an id whose element is another than the id lookup last gave (`form_ids`) — a change there asks
// those few ids, and walks the tree only where one moved; in any other tree (a shadow tree's) every one.
fn ce_form_owners_reset(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(root) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let cid = realm_id(scope, &args);
    let moved = if realm(scope, cid).get(root).is_some_and(|n| n.kind == crate::dom::NodeKind::Document) {
        let named: Vec<String> = dom(scope).arena.ce_reactions.form_ids.keys().filter(|(doc, _)| *doc == root).map(|(_, id)| id.clone()).collect();
        let mut moved = Vec::new();
        for id in named {
            let now = realm(scope, cid).element_by_id(root, &id.encode_utf16().collect::<Vec<u16>>());
            if let Some(had) = dom(scope).arena.ce_reactions.form_ids.get_mut(&(root, id.clone())).filter(|had| **had != now) {
                *had = now;
                moved.push(id);
            }
        }
        if moved.is_empty() {
            return rv.set_bool(false);
        }
        Some(moved)
    } else {
        None
    };
    let naming = crate::collections::form_naming_customs(realm(scope, cid), root, moved.as_deref());
    let mut queue = false;
    for id in naming {
        let element = crate::dom::node_value(scope, Some(id));
        queue |= reset_form_state(scope, cid, id, element, FORM_OWNER);
    }
    rv.set_bool(queue);
}
// __dom.ceDisabledReset(nid) -> the same for the disabled state of the form-associated custom elements a `disabled`
// attribute's change bears on: the element's own, or — a `<fieldset>`'s — its descendants' (HTML "actually disabled":
// a disabled fieldset's descendants are, but those in its first `<legend>`), each one's formDisabledCallback enqueued
// where it is another now.
fn ce_disabled_reset(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(false);
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope, &args);
    let arena = realm(scope, cid);
    let Some(n) = arena.get(id) else { return };
    let resets = if n.state & crate::dom::STATE_FORM_ASSOCIATED != 0 {
        vec![id]
    } else if n.is_html() && &*n.local_name == "fieldset" {
        crate::collections::form_associated_customs(arena, id)
    } else {
        return;
    };
    let mut queue = false;
    for id in resets {
        let element = crate::dom::node_value(scope, Some(id));
        queue |= reset_form_state(scope, cid, id, element, FORM_DISABLED_STATE);
    }
    rv.set_bool(queue);
}
// (…the id its `form` attribute names noted, in its document, with the element the id lookup gives it now)
fn note_form_id(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) {
    let arena = realm(scope, cid);
    let Some(named) = arena.get(id).and_then(|n| n.plain_attr("form")).map(str::to_owned) else { return };
    let root = arena.root_of(id);
    if arena.get(root).is_none_or(|n| n.kind != crate::dom::NodeKind::Document) || dom(scope).arena.ce_reactions.form_ids.contains_key(&(root, named.clone())) {
        return;
    }
    let found = realm(scope, cid).element_by_id(root, &named.encode_utf16().collect::<Vec<u16>>());
    dom(scope).arena.ce_reactions.form_ids.insert((root, named), found);
}
// (…one element's reset: its `element` object the receiver of the callbacks enqueued)
fn reset_form_state(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, element: v8::Local<'_, v8::Value>, which: u32) -> bool {
    let (owner, disabled) = {
        let arena = realm(scope, cid);
        if arena.get(id).is_none_or(|n| n.state & crate::dom::STATE_FORM_ASSOCIATED == 0) {
            return false;
        }
        (arena.form_owner(id), arena.is_actually_disabled(id))
    };
    let (told_owner, told_disabled) = dom(scope).arena.ce_reactions.form_states.get(&id).copied().unwrap_or((None, false));
    if which & FORM_OWNER != 0 {
        note_form_id(scope, cid, id);
    }
    let owner_changed = which & FORM_OWNER != 0 && owner != told_owner;
    let disabled_changed = which & FORM_DISABLED_STATE != 0 && disabled != told_disabled;
    if !owner_changed && !disabled_changed {
        return false;
    }
    let next = (if owner_changed { owner } else { told_owner }, if disabled_changed { disabled } else { told_disabled });
    dom(scope).arena.ce_reactions.form_states.insert(id, next);
    // (…a new owner what its form's live `elements` and named getter hold: an observable change, no tree's — in the realm
    // whose tree it is in)
    if owner_changed {
        let home = dom(scope).arena.get(id).map_or(cid, |n| n.realm);
        realm(scope, home).note_state_changed();
    }
    let element = v8::Global::new(scope, element);
    let mut queue = false;
    if owner_changed {
        let weak = dom(scope).arena.ce_reactions.callback_of(id, FORM_ASSOCIATED);
        if let Some(callback) = weak_global(scope, weak) {
            let owner = crate::dom::node_value(scope, owner);
            let owner = v8::Global::new(scope, owner);
            queue |= dom(scope).arena.ce_reactions.enqueue(id, element.clone(), callback, vec![owner]);
        }
    }
    if disabled_changed {
        let weak = dom(scope).arena.ce_reactions.callback_of(id, FORM_DISABLED);
        if let Some(callback) = weak_global(scope, weak) {
            let flag: v8::Local<'_, v8::Value> = v8::Boolean::new(scope, disabled).into();
            let flag = v8::Global::new(scope, flag);
            queue |= dom(scope).arena.ce_reactions.enqueue(id, element, callback, vec![flag]);
        }
    }
    queue
}

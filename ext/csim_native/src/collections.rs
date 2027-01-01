// The element lists the DOM names by a filter (DOM §4.2.6, HTML §3.1.3): `getElementsByClassName`, `getElementsByTagName`
// and its namespaced form, the document's `getElementsByName`, and its legacy collections (`forms`, `images`, `links`, `scripts`, `anchors`,
// `embeds`) — the scope's descendant elements in tree order (not into a shadow tree or a template's contents) that the
// filter takes, answered as `nodes_value` says (their objects), which the live collections wrap.

use std::collections::HashMap;
use rustc_hash::FxHashMap;

use web_atoms::ns;

use crate::dom::{f64_array, nid_arg, realm_id, utf16_arg, NodeData, NodeId, NodeKind, RealmArena};

enum Filter {
    // Every class of the list (ASCII-lowercased, and so compared, in a quirks-mode document).
    Classes(Vec<Vec<u16>>, bool),
    // A namespace (None for any) and a local name (None for any), exactly.
    TagNs(Option<String>, Option<String>),
    // A qualified name (None for any) and, in an HTML document, its lowercase, which an HTML element's is compared with.
    Tag(Option<(String, Option<String>)>),
    // An HTML element whose `name` is this, exactly (as UTF-16).
    Name(Vec<u16>),
    // The legacy document collections: an HTML element of a local name, and an attribute it must hold.
    Html(&'static [&'static str], Option<&'static str>),
    // A stylesheet's owner: an HTML or SVG `<style>`, an HTML `<link>` (by local name and namespace — an SVG `STYLE`
    // is none).
    SheetOwners,
}

use crate::validity::is_ascii_ws_unit as ascii_whitespace;

fn ascii_lower(t: &[u16]) -> Vec<u16> {
    t.iter().map(|&u| if (0x41..=0x5a).contains(&u) { u + 0x20 } else { u }).collect()
}

impl Filter {
    fn takes(&self, n: &NodeData) -> bool {
        match self {
            Filter::Classes(wanted, quirks) => {
                let fold = |u: u16| if *quirks && (0x41..=0x5a).contains(&u) { u + 0x20 } else { u };
                let same = |token: &mut dyn Iterator<Item = u16>, w: &[u16]| token.map(fold).eq(w.iter().copied());
                // (…the attribute as the arena holds it: UTF-16 where it has a lone surrogate, else its string, unsplit
                // into copies)
                let given = n.given_attr("class");
                if let Some(units) = n.get_attr_u16("class").filter(|_| given.is_none() && n.plain_attr("class").is_some()) {
                    let tokens: Vec<&[u16]> = units.split(|&u| ascii_whitespace(u)).filter(|t| !t.is_empty()).collect();
                    return wanted.iter().all(|w| tokens.iter().any(|t| same(&mut t.iter().copied(), w)));
                }
                let Some(value) = given.or_else(|| n.plain_attr("class")) else { return false };
                wanted.iter().all(|w| value.split_ascii_whitespace().any(|t| same(&mut t.encode_utf16(), w)))
            }
            Filter::TagNs(namespace, local) => {
                namespace.as_deref().is_none_or(|ns| &*n.ns == ns) && local.as_deref().is_none_or(|l| &*n.local_name == l)
            }
            Filter::Tag(name) => {
                let Some((name, lower)) = name else { return true };
                let want = match lower {
                    Some(l) if n.ns == ns!(html) => l,
                    _ => name,
                };
                match &n.prefix {
                    Some(p) => want.len() == p.len() + 1 + n.local_name.len() && want.starts_with(&**p) && want[p.len()..].starts_with(':') && want[p.len() + 1..] == *n.local_name,
                    None => *want == *n.local_name,
                }
            }
            Filter::Name(name) => n.ns == ns!(html) && n.plain_attr_is("name", name),
            Filter::Html(names, attr) => {
                n.ns == ns!(html) && names.contains(&&*n.local_name) && attr.is_none_or(|a| n.plain_attr(a).is_some())
            }
            Filter::SheetOwners => crate::sheet_owners::is_sheet_owner(n),
        }
    }
}

// The descendant elements of `scope` the filter takes, in tree order — and, for a document's sheet owners, its
// `<?xml-stylesheet?>` children among them (sheet_owners.rs `associates_sheet`).
fn collect(arena: &RealmArena, scope: NodeId, filter: &Filter) -> Vec<NodeId> {
    let mut out = Vec::new();
    if matches!(filter, Filter::SheetOwners) && arena.get(scope).is_some_and(|n| n.kind == NodeKind::Document) {
        for &child in arena.get(scope).map_or(&[][..], |n| &n.children[..]) {
            let Some(n) = arena.get(child) else { continue };
            if crate::sheet_owners::associates_sheet(arena, child) {
                out.push(child);
            } else if n.kind == NodeKind::Element {
                if filter.takes(n) {
                    out.push(child);
                }
                each_element(arena, child, |id, n| {
                    if filter.takes(n) {
                        out.push(id);
                    }
                });
            }
        }
        return out;
    }
    each_element(arena, scope, |id, n| {
        if filter.takes(n) {
            out.push(id);
        }
    });
    out
}

// The descendant elements of `scope` that are form-associated custom elements naming their form owner by a `form`
// attribute — one of the `ids` where they are given — in tree order.
pub(crate) fn form_naming_customs(arena: &RealmArena, scope: NodeId, ids: Option<&[String]>) -> Vec<NodeId> {
    let mut out = Vec::new();
    each_element(arena, scope, |id, n| {
        let named = n.state & crate::dom::STATE_FORM_ASSOCIATED != 0 && n.plain_attr("form").is_some_and(|f| ids.is_none_or(|ids| ids.iter().any(|i| i == f)));
        if named {
            out.push(id);
        }
    });
    out
}

// …and those of its descendants that are form-associated custom elements, in tree order.
pub(crate) fn form_associated_customs(arena: &RealmArena, scope: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    each_element(arena, scope, |id, n| {
        if n.state & crate::dom::STATE_FORM_ASSOCIATED != 0 {
            out.push(id);
        }
    });
    out
}

// Each descendant element of `scope` in tree order — not into a shadow tree or a template's contents.
fn each_element(arena: &RealmArena, scope: NodeId, mut visit: impl FnMut(NodeId, &NodeData)) {
    let mut stack: Vec<NodeId> = arena.get(scope).map_or(Vec::new(), |n| n.children.iter().rev().copied().collect());
    while let Some(id) = stack.pop() {
        let Some(n) = arena.get(id) else { continue };
        if n.kind != NodeKind::Element {
            continue;
        }
        visit(id, n);
        stack.extend(n.children.iter().rev());
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    crate::dom::register(scope, ns, "elementsBy", elements_by);
    crate::dom::register(scope, ns, "elementById", element_by_id);
    crate::dom::register(scope, ns, "documentNamed", document_named);
    crate::dom::register(scope, ns, "documentNames", document_names);
    crate::dom::register(scope, ns, "allNamed", all_named);
    crate::dom::register(scope, ns, "allNames", all_names);
    crate::dom::register(scope, ns, "windowNamed", window_named);
    crate::dom::register(scope, ns, "namedIn", named_in);
    crate::dom::register(scope, ns, "namesIn", names_in);
    crate::dom::register(scope, ns, "radioListValue", radio_list_value);
    crate::dom::register_fast(scope, ns, "namedGates", named_gates_op, NAMED_GATES_FAST, context_id);
}

// Which named-property lookups an element's `name` (or its `id`) may make it found by — the window's (an id, or the name
// of an embed, form, img, object, iframe or frame: `window_named`'s, a navigable's container's among them) and the
// document's (the name of an embed, form, iframe, img or object, the id of an object or an img: `document_names_of`'s)
// — which the bindings keep a gate of each by, so a miss is no tree walk. A superset of what the
// lookups find, never fewer.
const GATE_WINDOW: u32 = 1;
const GATE_DOCUMENT: u32 = 2;
fn named_gates(n: &NodeData, is_name: bool) -> u32 {
    if n.kind != NodeKind::Element {
        return 0;
    }
    let tag = if n.ns == ns!(html) { &*n.local_name } else { "" };
    let window = !is_name || matches!(tag, "embed" | "form" | "img" | "object" | "iframe" | "frame");
    let document = if is_name { matches!(tag, "embed" | "form" | "iframe" | "img" | "object") } else { matches!(tag, "object" | "img") };
    u32::from(window) * GATE_WINDOW | u32::from(document) * GATE_DOCUMENT
}
// __dom.namedGates(nid, isName) -> the gates (`GATE_*`) an element's `name` (isName) or `id` arms.
fn named_gates_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let is_name = args.get(1).is_true();
    let gates = nid_arg(scope, &args, 0).and_then(|id| crate::dom::dom(scope).arena.get(id).map(|n| named_gates(n, is_name)));
    rv.set_uint32(gates.unwrap_or(0));
}
fn named_gates_fast(_receiver: v8::Local<v8::Value>, nid: f64, is_name: bool, options: *mut v8::fast_api::FastApiCallbackOptions) -> u32 {
    let id = if nid >= 0.0 { NodeId::from_i64(nid as i64) } else { None };
    crate::dom::fast_dom(options).zip(id).and_then(|(d, id)| d.arena.get(id).map(|n| named_gates(n, is_name))).unwrap_or(0)
}
const NAMED_GATES_FAST: &[v8::fast_api::CFunction] = &[v8::fast_api::CFunction::new(
    named_gates_fast as _,
    &v8::fast_api::CFunctionInfo::new(
        v8::fast_api::Type::Uint32.as_info(),
        &[
            v8::fast_api::Type::V8Value.as_info(),
            v8::fast_api::Type::Float64.as_info(),
            v8::fast_api::Type::Bool.as_info(),
            v8::fast_api::Type::CallbackOptions.as_info(),
        ],
        v8::fast_api::Int64Representation::Number,
    ),
)];

// __dom.elementById(root, id, below) -> `getElementById`: the first element in tree order, the root node itself
// included but where only what is `below` it is asked for, whose id is `id` (exactly, as UTF-16) — none or it, as
// `nodes_value` answers.
fn element_by_id(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(root) = crate::node_handle::node_arg(scope, args.get(0)) else { return };
    let id = utf16_arg(scope, args.get(1));
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let mut found = arena.element_by_id(root, &id);
    if found == Some(root) && args.get(2).is_true() {
        found = arena.elements_by_id(root, &id).get(1).copied();
    }
    let answer = crate::dom::nodes_value(scope, cid, found.as_slice());
    rv.set(answer);
}

// __dom.documentNamed(docNid, name) -> the document's named elements with the name (`RealmArena::document_named`), as
// `nodes_value` answers.
fn document_named(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let name = utf16_arg(scope, args.get(1));
    let cid = realm_id(scope);
    let found = crate::dom::realm(scope, cid).document_named(doc, &name);
    rv.set(crate::dom::nodes_value(scope, cid, &found));
}

// __dom.documentNames(docNid) -> [name] — the document's supported property names (`RealmArena::document_names`).
fn document_names(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    let names = crate::dom::realm(scope, cid).document_names(doc);
    let strings: Vec<v8::Local<'_, v8::Value>> = names
        .iter()
        .filter_map(|units| v8::String::new_from_two_byte(scope, units, v8::NewStringType::Normal).map(Into::into))
        .collect();
    rv.set(v8::Array::new_with_elements(scope, &strings).into());
}

// __dom.allNamed(docNid, name) -> the document's all-named elements of the name (`RealmArena::all_named`), as
// `nodes_value` answers.
fn all_named(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let name = utf16_arg(scope, args.get(1));
    let cid = realm_id(scope);
    let found = crate::dom::realm(scope, cid).all_named(doc, &name);
    rv.set(crate::dom::nodes_value(scope, cid, &found));
}

// __dom.allNames(docNid) -> [name] — `document.all`'s supported property names (`RealmArena::all_names`).
fn all_names(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    let names = crate::dom::realm(scope, cid).all_names(doc);
    let strings: Vec<v8::Local<'_, v8::Value>> = names
        .iter()
        .filter_map(|units| v8::String::new_from_two_byte(scope, units, v8::NewStringType::Normal).map(Into::into))
        .collect();
    rv.set(v8::Array::new_with_elements(scope, &strings).into());
}

// __dom.windowNamed(docNid, name, kind) -> the named objects of the document's window with the name
// (`RealmArena::window_named`): its navigables' containers, its elements of the id alone, all its elements.
const WINDOW_NAVIGABLES: i32 = 0;
const WINDOW_IDS: i32 = 1;
const WINDOW_OBJECTS: i32 = 2;
fn window_named(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let name = utf16_arg(scope, args.get(1));
    let kind = args.get(2).int32_value(scope).unwrap_or(WINDOW_OBJECTS);
    let cid = realm_id(scope);
    let mut found = crate::dom::realm(scope, cid).window_named(doc, &name, kind);
    if kind == WINDOW_NAVIGABLES {
        // (…a target name the navigable gave itself only where its document is same origin with this one: HTML §7.2.2.3
        // step 5 — a cross-origin frame's own `window.name` is not the parent's to see)
        found.retain(|&container| {
            let arena = crate::dom::realm(scope, cid);
            let given = arena.get(container).is_some_and(|n| n.plain_attr_is("name", &name));
            let realm = arena.frame_realm(container);
            given || realm.is_none_or(|realm| crate::realm_location::same_origin(scope, cid, realm))
        });
    }
    rv.set(crate::dom::nodes_value(scope, cid, &found));
}

// The nodes of `list`, an array a live collection holds its elements in (each `live()` an op's or `filter`'s array), by
// index — none for an entry that is no node.
fn list_nodes(scope: &mut v8::PinScope<'_, '_>, list: v8::Local<'_, v8::Value>) -> Vec<Option<NodeId>> {
    let Ok(list) = v8::Local::<v8::Array>::try_from(list) else { return Vec::new() };
    (0..list.length()).map(|i| list.get_index(scope, i).and_then(|v| crate::node_handle::nid_of(scope, v))).collect()
}
// Whether `n` is one an HTMLCollection's named property `name` names (DOM §4.2.10.1): an element whose id is it, or an
// HTML element whose `name` attribute is (exactly, as UTF-16).
fn names(n: &NodeData, name: &[u16]) -> bool {
    n.kind == NodeKind::Element && (n.plain_attr_is("id", name) || (n.is_html() && n.plain_attr_is("name", name)))
}

// __dom.namedIn(list, name, all) -> the named lookup of a collection of `list`'s elements (DOM §4.2.10.1): the index of
// the first that `name` names, -1 for none — none for ''; with `all`, the indices of every one (HTMLFormControlsCollection's
// RadioNodeList's members). The first is looked for an entry at a time: a lookup that finds its element early — a form's
// first control of thousands — reads no more of the list.
fn named_in(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let name = utf16_arg(scope, args.get(1));
    let cid = realm_id(scope);
    let list = v8::Local::<v8::Array>::try_from(args.get(0)).ok().filter(|_| !name.is_empty());
    let named = |scope: &mut v8::PinScope<'_, '_>, list: v8::Local<'_, v8::Array>, i: u32| {
        let id = list.get_index(scope, i).and_then(|v| crate::node_handle::nid_of(scope, v));
        id.and_then(|id| crate::dom::realm(scope, cid).get(id)).is_some_and(|n| names(n, &name))
    };
    if !args.get(2).is_true() {
        let first = list.and_then(|list| (0..list.length()).find(|&i| named(scope, list, i)));
        return rv.set_double(first.map_or(-1.0, f64::from));
    }
    let found: Vec<f64> = match list {
        Some(list) => (0..list.length()).filter(|&i| named(scope, list, i)).map(f64::from).collect(),
        None => Vec::new(),
    };
    rv.set(f64_array(scope, &found).into());
}

// __dom.namesIn(list) -> [name] — the supported property names of a collection of `list`'s elements (DOM §4.2.10.1):
// each one's id and, an HTML element's, its `name`, in order, neither empty, each once.
fn names_in(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let nodes = list_nodes(scope, args.get(0));
    let cid = realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let mut out: Vec<Vec<u16>> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for n in nodes.into_iter().flatten().filter_map(|id| arena.get(id)).filter(|n| n.kind == NodeKind::Element) {
        let name = if n.is_html() { n.plain_attr_units("name") } else { None };
        for units in [n.plain_attr_units("id"), name].into_iter().flatten().filter(|u| !u.is_empty()) {
            if seen.insert(units.clone()) {
                out.push(units);
            }
        }
    }
    let strings: Vec<v8::Local<'_, v8::Value>> =
        out.iter().filter_map(|u| v8::String::new_from_two_byte(scope, u, v8::NewStringType::Normal).map(Into::into)).collect();
    rv.set(v8::Array::new_with_elements(scope, &strings).into());
}

// The ids of each tree asked for them since the last change that can move one (`id_epoch`: a node linked, unlinked or
// freed, an `id` written). A walk for an id stops at its element, and a page building a tree asks for one between
// insertions — so a map, a walk of the whole tree, is made only once the walks since that change have visited as many
// nodes as the tree holds: the label of every control of a form, a loop of reads, `getElementById(x).setAttribute(…)`
// over and over take the map, a find-insert-find loop the walks, which cost it no more than the map would.
#[derive(Default)]
pub(crate) struct IdIndex {
    epoch: u64,
    // The nodes walked since that change, and the maps made.
    walked: usize,
    maps: FxHashMap<NodeId, HashMap<Vec<u16>, Vec<NodeId>>>,
    // How many nodes each tree held when last walked whole — kept across changes, a tree's size moving little.
    sizes: FxHashMap<NodeId, usize>,
}

impl IdIndex {
    // Whether it holds no map.
    pub(crate) fn is_empty(&self) -> bool {
        self.maps.is_empty()
    }
    // A freed node is no tree's root any more.
    pub(crate) fn forget(&mut self, root: NodeId) {
        if !self.maps.is_empty() {
            self.maps.remove(&root);
        }
    }
    // (…a page making tree after detached tree asks of each: the sizes are a hint, dropped wholesale past a bound)
    fn note_size(&mut self, root: NodeId, size: usize) {
        if self.sizes.len() >= 4096 {
            self.sizes.clear();
        }
        self.sizes.insert(root, size);
    }
}

impl RealmArena {
    // The first element of `root`'s tree in tree order, `root` itself included, whose id is `id` (exactly, as UTF-16 —
    // a lone surrogate included) — none for '', which is no ID (DOM: an element's ID is a non-empty `id`)…
    pub(crate) fn element_by_id(&self, root: NodeId, id: &[u16]) -> Option<NodeId> {
        if id.is_empty() {
            return None;
        }
        self.with_ids(root, id, true, |ids| ids.get(id).and_then(|found| found.first().copied()), |found| found.first().copied())
    }
    // …and every one, in tree order.
    pub(crate) fn elements_by_id(&self, root: NodeId, id: &[u16]) -> Vec<NodeId> {
        if id.is_empty() {
            return Vec::new();
        }
        self.with_ids(root, id, false, |ids| ids.get(id).cloned().unwrap_or_default(), |found| found)
    }
    // An answer for the elements of `id` in `root`'s tree from its id map where it has one, or where the walks have come
    // to its size (`IdIndex`); else from a walk to them — to the first alone with `first`.
    fn with_ids<R>(
        &self,
        root: NodeId,
        id: &[u16],
        first: bool,
        indexed: impl FnOnce(&HashMap<Vec<u16>, Vec<NodeId>>) -> R,
        walked: impl FnOnce(Vec<NodeId>) -> R,
    ) -> R {
        let mut memo = self.id_index.borrow_mut();
        if memo.epoch != self.id_epoch {
            memo.maps.clear();
            memo.walked = 0;
            memo.epoch = self.id_epoch;
        }
        let size = memo.sizes.get(&root).copied().unwrap_or_else(|| self.realm_node_count());
        if !memo.maps.contains_key(&root) && memo.walked < size {
            drop(memo);
            let mut found = Vec::new();
            let (visited, whole) = self.each_element_from(root, |n, node| {
                if node.plain_attr_is("id", id) {
                    found.push(n);
                    return !first;
                }
                true
            });
            let mut memo = self.id_index.borrow_mut();
            memo.walked += visited;
            if whole {
                memo.note_size(root, visited);
            }
            return walked(found);
        }
        if !memo.maps.contains_key(&root) {
            let mut ids: HashMap<Vec<u16>, Vec<NodeId>> = HashMap::new();
            let (visited, _) = self.each_element_from(root, |n, node| {
                if let Some(units) = node.plain_attr_units("id") {
                    ids.entry(units).or_default().push(n);
                }
                true
            });
            // (…the maps of a page asking of fragment after fragment, dropped wholesale past a bound as the sizes are)
            if memo.maps.len() >= 256 {
                memo.maps.clear();
            }
            memo.maps.insert(root, ids);
            memo.note_size(root, visited);
        }
        indexed(&memo.maps[&root])
    }
    // Each element of `root`'s tree in tree order, `root` itself included, while `visit` says go on: how many nodes it
    // came to, and whether that was all of them.
    fn each_element_from(&self, root: NodeId, mut visit: impl FnMut(NodeId, &NodeData) -> bool) -> (usize, bool) {
        let mut stack = vec![root];
        let mut visited = 0;
        while let Some(n) = stack.pop() {
            let Some(node) = self.get(n) else { continue };
            visited += 1;
            if node.kind == NodeKind::Element && !visit(n, node) {
                return (visited, false);
            }
            stack.extend(node.children.iter().rev());
        }
        (visited, true)
    }

    // HTML's named properties of a document (§3.1.6) and of its window (§7.2.2.3), over the document tree — not into a
    // shadow tree or a template's contents.
    //
    // The names an element of a document is a named element with, its id's first: an embed, form, iframe, img or object
    // by its `name`, an object by its `id`, and an img by its `id` where it has a `name` too; none empty. (Any embed or
    // object, as HTML §3.1.6 has it now — it once took only an "exposed" one, which no object or showing object around it
    // hid; Chrome and Firefox name each, nested or not.)
    fn document_names_of(n: &NodeData) -> [Option<Vec<u16>>; 2] {
        if n.ns != ns!(html) {
            return [None, None];
        }
        let nonempty = |v: Option<Vec<u16>>| v.filter(|v| !v.is_empty());
        let name = nonempty(n.plain_attr_units("name"));
        let (by_name, by_id) = match &*n.local_name {
            "embed" | "form" | "iframe" => (true, false),
            "img" => (true, name.is_some()),
            "object" => (true, true),
            _ => (false, false),
        };
        [nonempty(n.plain_attr_units("id")).filter(|_| by_id), name.filter(|_| by_name)]
    }
    // The document's named elements with the name `name`, in tree order.
    pub(crate) fn document_named(&self, doc: NodeId, name: &[u16]) -> Vec<NodeId> {
        let mut out = Vec::new();
        if name.is_empty() {
            return out;
        }
        each_element(self, doc, |id, n| {
            if Self::document_names_of(n).iter().flatten().any(|v| v == name) {
                out.push(id);
            }
        });
        out
    }
    // The document's supported property names: each element's names in tree order, a later duplicate ignored.
    pub(crate) fn document_names(&self, doc: NodeId) -> Vec<Vec<u16>> {
        let (mut out, mut seen) = (Vec::new(), std::collections::HashSet::new());
        each_element(self, doc, |_, n| {
            for name in Self::document_names_of(n).into_iter().flatten() {
                if seen.insert(name.clone()) {
                    out.push(name);
                }
            }
        });
        out
    }
    // HTML's "all-named elements" of `document.all` (§2.6.2.1): an element is one by its `id`, and an `a`, `button`,
    // `embed`, `form`, `frame`, `frameset`, `iframe`, `img`, `input`, `map`, `meta`, `object`, `select` or `textarea`
    // by its `name` too — none empty.
    fn all_names_of(n: &NodeData) -> [Option<Vec<u16>>; 2] {
        const ALL_NAMED: &[&str] = &[
            "a", "button", "embed", "form", "frame", "frameset", "iframe", "img", "input", "map", "meta", "object", "select", "textarea"
        ];
        let nonempty = |v: Option<Vec<u16>>| v.filter(|v| !v.is_empty());
        let by_name = n.ns == ns!(html) && ALL_NAMED.contains(&&*n.local_name);
        [nonempty(n.plain_attr_units("id")), nonempty(n.plain_attr_units("name")).filter(|_| by_name)]
    }
    // The document's all-named elements of the name `name`, in tree order — none of no name.
    pub(crate) fn all_named(&self, doc: NodeId, name: &[u16]) -> Vec<NodeId> {
        let mut out = Vec::new();
        if name.is_empty() {
            return out;
        }
        each_element(self, doc, |id, n| {
            if Self::all_names_of(n).iter().flatten().any(|v| v == name) {
                out.push(id);
            }
        });
        out
    }
    // `document.all`'s supported property names: each element's id and all-named name in tree order, a later duplicate
    // ignored.
    pub(crate) fn all_names(&self, doc: NodeId) -> Vec<Vec<u16>> {
        let (mut out, mut seen) = (Vec::new(), std::collections::HashSet::new());
        each_element(self, doc, |_, n| {
            for name in Self::all_names_of(n).into_iter().flatten() {
                if seen.insert(name.clone()) {
                    out.push(name);
                }
            }
        });
        out
    }
    // The named objects of the document's window with the name `name` — by `kind`: 0 the containers of its document-tree
    // child navigables whose target name it is (the one its container's `name` gave it or the one it gave itself), in
    // their windows' order (navigables.rs `child_navigable_containers`); and, in tree order, 1 the elements whose id it
    // is; 2 those and the embed, form, img and object elements whose `name` it is.
    pub(crate) fn window_named(&self, doc: NodeId, name: &[u16], kind: i32) -> Vec<NodeId> {
        if name.is_empty() {
            return Vec::new();
        }
        if kind == WINDOW_IDS {
            return self.elements_by_id(doc, name);
        }
        if kind == WINDOW_NAVIGABLES {
            let mut containers = self.child_navigable_containers(doc, usize::MAX);
            containers.retain(|&c| self.get(c).is_some_and(|n| self.target_name_is(c, n, name)));
            return containers;
        }
        let mut out = Vec::new();
        each_element(self, doc, |id, n| {
            let named = |tags: &[&str]| n.ns == ns!(html) && tags.contains(&&*n.local_name) && n.plain_attr_is("name", name);
            if named(&["embed", "form", "img", "object"]) || n.plain_attr_is("id", name) {
                out.push(id);
            }
        });
        out
    }
}

const CLASSES: u32 = 0;
const TAG_NS: u32 = 1;
const TAG: u32 = 2;
const FORMS: u32 = 3;
const IMAGES: u32 = 4;
const LINKS: u32 = 5;
const SCRIPTS: u32 = 6;
const ANCHORS: u32 = 7;
const EMBEDS: u32 = 8;
const NAME: u32 = 9;
const SHEET_OWNERS: u32 = 10;
const SHADOW_INCLUDING_ELEMENTS: u32 = 14;
const CHILD_ELEMENTS: u32 = 15;
const IMAGE_ELEMENTS: u32 = 16;

// A string argument, or None for "*" (any).
fn name_arg(scope: &mut v8::PinScope<'_, '_>, v: v8::Local<'_, v8::Value>) -> Option<String> {
    let s = v.to_rust_string_lossy(scope);
    (s != "*").then_some(s)
}

// __dom.elementsBy(scopeNid, kind, a, b) -> the scope's descendant elements a filter takes, as `nodes_value` answers:
// class names (`kind` 0: `a` the list, `b` the nid of the document whose mode they match in), a namespace and local
// name (1: `a` the namespace, null for none, `b` the local name; "*" any), a qualified name (2: `a`, "*" any; `b` an
// HTML document), a legacy document collection (3 forms, 4 images, 5 links, 6 scripts, 7 anchors, 8 embeds), a `name`
// (9: `a`), the stylesheets' owners (10) — or every element of its
// shadow-including inclusive descendants (14: in shadow-including
// tree order, a host before its shadow tree's own, the scope itself first where it is one) — or its children that are
// elements (15: what its
// `children` holds) — or the image elements of its shadow-including inclusive descendants, in that order (16: an HTML
// `<img>` or `<input>`, an SVG `<image>` — what loads an image, an input once its type is Image).
fn elements_by(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(root) = nid_arg(scope, &args, 0) else { return };
    let kind = args.get(1).uint32_value(scope).unwrap_or(u32::MAX);
    let (a, b) = (args.get(2), args.get(3));
    let filter = match kind {
        CLASSES => {
            // (…in the mode of the scope's document, `b` its nid: `document_mode`)
            let doc = nid_arg(scope, &args, 3);
            let cid = crate::dom::realm_id(scope);
            let quirks = crate::dom::realm(scope, cid).document_mode(doc).0;
            let list = utf16_arg(scope, a);
            let wanted: Vec<Vec<u16>> = list
                .split(|&u| ascii_whitespace(u))
                .filter(|t| !t.is_empty())
                .map(|t| if quirks { ascii_lower(t) } else { t.to_vec() })
                .collect();
            if wanted.is_empty() {
                return rv.set(f64_array(scope, &[]).into());
            }
            Filter::Classes(wanted, quirks)
        }
        TAG_NS => {
            let namespace = if a.is_null_or_undefined() { Some(String::new()) } else { name_arg(scope, a) };
            Filter::TagNs(namespace, name_arg(scope, b))
        }
        TAG => {
            let html_doc = b.is_true();
            Filter::Tag(name_arg(scope, a).map(|n| {
                let lower = html_doc.then(|| n.to_ascii_lowercase());
                (n, lower)
            }))
        }
        FORMS => Filter::Html(&["form"], None),
        IMAGES => Filter::Html(&["img"], None),
        LINKS => Filter::Html(&["a", "area"], Some("href")),
        SCRIPTS => Filter::Html(&["script"], None),
        ANCHORS => Filter::Html(&["a"], Some("name")),
        EMBEDS => Filter::Html(&["embed"], None),
        NAME => Filter::Name(utf16_arg(scope, a)),
        SHEET_OWNERS => Filter::SheetOwners,
        SHADOW_INCLUDING_ELEMENTS | IMAGE_ELEMENTS => {
            let cid = realm_id(scope);
            let pick = |n: &crate::dom::NodeData| match kind {
                IMAGE_ELEMENTS => crate::image_requests::is_image_element(n),
                _ => true,
            };
            let ids = crate::dom::realm(scope, cid).shadow_including_elements(root, pick);
            return rv.set(crate::dom::nodes_value(scope, cid, &ids));
        }
        CHILD_ELEMENTS => {
            let cid = realm_id(scope);
            let arena = crate::dom::realm(scope, cid);
            let ids: Vec<NodeId> = arena.get(root).map_or_else(Vec::new, |n| {
                n.children.iter().copied().filter(|&c| arena.get(c).is_some_and(|c| c.kind == NodeKind::Element)).collect()
            });
            return rv.set(crate::dom::nodes_value(scope, cid, &ids));
        }
        _ => return,
    };
    let cid = realm_id(scope);
    let ids = collect(crate::dom::realm(scope, cid), root, &filter);
    let answer = crate::dom::nodes_value(scope, cid, &ids);
    rv.set(answer);
}

#[cfg(test)]
mod id_map_tests {
    use crate::dom::{NodeData, NodeId, NodeKind, RealmArena};
    use web_atoms::ns;

    fn element(arena: &mut RealmArena, parent: Option<NodeId>, id: Option<&str>) -> NodeId {
        let mut n = NodeData::of_kind(NodeKind::Element, Vec::new());
        n.local_name = "div".into();
        n.ns = ns!(html);
        n.attributes = id.map(|i| vec![("id".to_string(), i.to_string())]).unwrap_or_default();
        arena.create(n, parent)
    }

    #[test]
    fn an_id_map_survives_id_less_insertions_and_follows_an_id() {
        let mut arena = RealmArena::default();
        let doc = arena.create(NodeData::of_kind(NodeKind::Document, Vec::new()), None);
        let a = element(&mut arena, Some(doc), Some("a"));
        for _ in 0..50 {
            assert_eq!(arena.element_by_id(doc, &"a".encode_utf16().collect::<Vec<_>>()), Some(a));
        }
        let epoch = arena.id_epoch;
        element(&mut arena, Some(doc), None);
        assert_eq!(arena.id_epoch, epoch, "an id-less element keeps the maps");
        let b = element(&mut arena, Some(doc), Some("b"));
        assert_ne!(arena.id_epoch, epoch);
        assert_eq!(arena.element_by_id(doc, &"b".encode_utf16().collect::<Vec<_>>()), Some(b));
        arena.detach(b);
        assert_eq!(arena.element_by_id(doc, &"b".encode_utf16().collect::<Vec<_>>()), None);
    }
}

// __dom.radioListValue(list, value) -> RadioNodeList's `value` (HTML §2.6.2.3) of the list's nodes: the value of the
// first radio button among them that is checked, '' for none — or, given a `value` to set, the index in the list of the
// first radio button of that value, to check, -1 for none. A radio button's value is its `value` attribute, "on"
// without one (the value mode "default/on").
fn radio_list_value(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(list) = v8::Local::<v8::Array>::try_from(args.get(0)) else { return };
    let set = (!args.get(1).is_undefined()).then(|| utf16_arg(scope, args.get(1)));
    let ids: Vec<Option<NodeId>> = (0..list.length()).map(|i| list.get_index(scope, i).and_then(|v| crate::node_handle::nid_of(scope, v))).collect();
    let cid = realm_id(scope);
    let arena: &RealmArena = crate::dom::dom(scope).arena.enter(cid);
    let mut radios = ids.iter().enumerate().filter_map(|(i, id)| {
        let n = arena.get((*id)?).filter(|n| n.is_html_named("input") && n.input_type() == "radio")?;
        Some((i, (*id)?, n.plain_attr_units("value").unwrap_or_else(|| "on".encode_utf16().collect())))
    });
    match set {
        Some(value) => rv.set_double(radios.find(|(_, _, v)| *v == value).map_or(-1.0, |(i, _, _)| i as f64)),
        None => {
            let value = radios.find(|&(_, id, _)| arena.is_checked(id)).map(|(_, _, v)| v).unwrap_or_default();
            rv.set(crate::dom::utf16_value(scope, &value));
        }
    }
}

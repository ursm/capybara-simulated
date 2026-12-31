// DOM "adopt" (§4.5), from the document it changes: each of a subtree's shadow-including inclusive descendants — a
// host's shadow tree after the host, before its children — given its new node document, and its custom element registry
// association what the algorithm has it be in it, a shadow root's adopted stylesheets dropped (construct-stylesheets:
// "adopting a shadow host will empty adoptedStyleSheets" — every one of them was constructed in the document it
// leaves) but between a document and the one of its templates' contents (Chrome, Firefox), a custom element's
// adoptedCallback enqueued and a template's adopting steps run (HTML §4.12.3), its contents adopted into the new document's
// inert template document — and a document's target element, which `:target` matches in its node document alone, noted where
// it leaves it. What a node adopted has to do besides is the bindings': the names of its elements the new realm's named
// properties answer by; the op hands back the nodes that have it to do. And "clone a node"'s registries and documents for an
// imported clone.

use crate::ce_reactions::{ADOPTED, FIRST_REGISTRY, NULL, TRACKING, UNSET};
use crate::dom::{nid_arg, nodes_value, realm, realm_id, NodeId, NodeKind, STATE_CUSTOM};
use crate::node_handle::NodeHandle;
use std::rc::Rc;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "adoptInto", adopt_into);
    crate::dom::register(scope, ns, "importInto", import_into);
}

// What the walk of a tree leaves to do for a node, in shadow-including tree order.
enum Step {
    // A custom element's adoptedCallback reaction…
    Adopted(NodeId),
    // …a template's contents adopted in their turn.
    Contents(NodeId),
}
// The tree a step is of: the document it is adopted into, and its adoptedCallback's arguments — the old and the new.
struct Tree<'s> {
    doc: v8::Local<'s, v8::Object>,
    documents: Vec<v8::Global<v8::Value>>,
}
// What one adopt found: the nodes the bindings have steps for, and whether the backup element queue's microtask is to
// be queued.
#[derive(Default)]
struct Adoption {
    named: Vec<NodeId>,
    queue: bool,
}

// __dom.adoptInto(node, document) -> undefined where `node`'s node document is `document` already (the template
// contents' null registry it may have had no more its: an explicit adopt takes a node out of them), else `[queue, node,
// …]` — DOM "adopt" past the removal from its parent: whether the backup element queue's microtask is to be queued, and
// the nodes with steps of the bindings': the elements with an `id` or a `name`.
fn adopt_into<'s>(scope: &mut v8::PinScope<'s, '_>, args: v8::FunctionCallbackArguments<'s>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(root) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let Ok(doc) = v8::Local::<v8::Object>::try_from(args.get(1)) else { return };
    let cid = realm_id(scope);
    let old = crate::editing::document_of(scope, root);
    if old == Some(doc) {
        return leave_contents(scope, cid, root);
    }
    let mut adoption = Adoption::default();
    adopt(scope, cid, root, old, doc, &mut adoption);
    if crate::dom::factory_threw(scope) {
        return;
    }
    let mut out = vec![v8::Boolean::new(scope, adoption.queue).into()];
    out.extend(adoption.named.iter().map(|&id| crate::dom::node_value(scope, Some(id))));
    rv.set(v8::Array::new_with_elements(scope, &out).into());
}

// Each of `root`'s shadow-including inclusive descendants with the template contents' null registry given none set.
fn leave_contents(scope: &mut v8::PinScope<'_, '_>, cid: i32, root: NodeId) {
    let arena = realm(scope, cid);
    let mut tracking: Vec<*const NodeHandle> = Vec::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop().and_then(|id| arena.get(id)) {
        tracking.extend(n.link.handle().filter(|h| h.registry() == TRACKING).map(std::ptr::from_ref));
        stack.extend(n.children.iter().copied().chain(n.shadow_root));
    }
    for h in tracking {
        // SAFETY: the handles of the nodes walked, which the arena holds while they are in its trees.
        unsafe { &*h }.set_registry(scope, UNSET, None);
    }
}

// `root`, out of any parent, adopted from `old` into `doc`, and each template's contents after it from one inert
// template document into another's, before the nodes after the template — the steps left on a list, the last first, as
// templates nest deeper than the stack goes.
fn adopt<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    cid: i32,
    root: NodeId,
    old: Option<v8::Local<'s, v8::Object>>,
    doc: v8::Local<'s, v8::Object>,
    adoption: &mut Adoption,
) {
    let mut left = adopt_tree(scope, cid, root, old, doc, false, adoption);
    while let Some((step, tree)) = left.pop() {
        match step {
            Step::Adopted(id) => adoption.queue |= crate::ce_reactions::enqueue_callback(scope, id, ADOPTED, &tree.documents),
            Step::Contents(fragment) => {
                let Some(inert) = crate::documents::inert_template_document(scope, tree.doc) else { return };
                let old = crate::editing::document_of(scope, fragment);
                if old != Some(inert) {
                    left.extend(adopt_tree(scope, cid, fragment, old, inert, true, adoption));
                }
            }
        }
    }
}
// One tree of it — a template's contents (`contents`) keeping their registry associations as they are: its steps, the
// last first.
fn adopt_tree<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    cid: i32,
    root: NodeId,
    old: Option<v8::Local<'s, v8::Object>>,
    doc: v8::Local<'s, v8::Object>,
    contents: bool,
    adoption: &mut Adoption,
) -> Vec<(Step, Rc<Tree<'s>>)> {
    // (…registries are re-pointed where the window registry changes: a frame's boot skeleton and its current document
    // are of one window)
    let window = window_registry_of(scope, doc);
    let old_window = old.map(|d| window_registry_of(scope, d));
    let registry_change = old_window != Some(window);
    let out_of_inert = registry_change && old_window == Some(UNSET);
    let (handles, registries, steps, shadow_roots, targets) = {
        let arena = realm(scope, cid);
        let reactions = &arena.ce_reactions;
        let scoped = |code: u32| code >= FIRST_REGISTRY && !reactions.is_window_registry(code);
        let mut handles: Vec<*const NodeHandle> = Vec::new();
        let mut registries: Vec<(*const NodeHandle, u32)> = Vec::new();
        let mut steps: Vec<Step> = Vec::new();
        let mut shadow_roots: Vec<NodeId> = Vec::new();
        let mut targets: Vec<(i32, NodeId)> = Vec::new();
        // (…in tree order, each node with its parent's association as the walk left it — none for one with no parent or
        // an exclusive fragment's child — which a null element is asked for)
        let association = |p: NodeId| arena.get(p).filter(|pn| !(pn.kind == NodeKind::Fragment && pn.host.is_none())).and_then(|pn| pn.link.handle()).map(|h| h.registry());
        let mut stack = vec![(root, arena.parent_of(root).and_then(association))];
        while let Some((id, parent)) = stack.pop() {
            let Some(n) = arena.get(id) else { continue };
            let shadow_root = n.kind == NodeKind::Fragment && n.host.is_some();
            let mut decided = None;
            if let Some(h) = n.link.handle() {
                handles.push(h);
                let code = h.registry();
                let next = if contents {
                    code
                } else {
                    // (…template contents' null registry is none set once the node is out of them — and none set is null
                    // in a document without a window's)
                    let next = match code {
                        TRACKING | UNSET => if out_of_inert { NULL } else { UNSET },
                        _ => code,
                    };
                    if next >= FIRST_REGISTRY && !scoped(next) {
                        // A window's registry is the new document's, tracked…
                        if next == window && !registry_change { next } else { UNSET }
                    } else if next == NULL && registry_change {
                        if shadow_root {
                            // …a shadow root's null the document's too, unless it keeps it (a declarative one's)…
                            if h.keep_null() { NULL } else { UNSET }
                        } else {
                            // …and a null element's its parent's effective global registry (step 3.3.2) — a root's or
                            // an exclusive fragment's child's the document's: the window's, which none set tracks; none
                            // for a null or a scoped one — so one in a tree kept null stays null.
                            let inherited = parent.unwrap_or(UNSET);
                            if inherited == NULL || scoped(inherited) { NULL } else { UNSET }
                        }
                    } else {
                        next
                    }
                };
                if next != code {
                    registries.push((h, next));
                }
                decided = Some(next);
            }
            if n.state & STATE_CUSTOM != 0 {
                steps.push(Step::Adopted(id));
            }
            steps.extend(n.template_content.map(Step::Contents));
            if !contents && (n.plain_attr("id").is_some() || n.plain_attr("name").is_some()) {
                adoption.named.push(id);
            }
            if shadow_root {
                shadow_roots.push(id);
            }
            if arena.realm_state(n.realm).and_then(|s| s.target.as_ref()).is_some_and(|t| t.element == Some(id)) {
                targets.push((n.realm, id));
            }
            let own = (!(n.kind == NodeKind::Fragment && n.host.is_none())).then_some(decided.unwrap_or(UNSET));
            stack.extend(n.children.iter().rev().map(|&c| (c, own)));
            stack.extend(n.shadow_root.map(|sr| (sr, own)));
        }
        (handles, registries, steps, shadow_roots, targets)
    };
    // (…a document's target element taken into another document, whose `:target` it is not, or back)
    let into = crate::node_handle::nid_of(scope, doc.into());
    for (owner, id) in targets {
        realm(scope, cid).target_adopted(owner, id, into);
    }
    // (…a shadow root's adopted list emptied, and the cascade it moves stale where it had sheets — kept where it is in the
    // document they were constructed in yet, or in that of its templates' contents)
    for sr in shadow_roots {
        let arena = &crate::dom::dom(scope).arena;
        let Some(list) = arena.adopted_sheets.get(&sr) else { continue };
        let home = arena.realm_document(list.realm);
        let kept = into.is_some() && (into == home || home.is_some_and(|home| crate::documents::template_document_of(scope, home) == into));
        let arena = &mut crate::dom::dom(scope).arena;
        if !kept {
            arena.adopted_sheets.remove(&sr);
        }
        let handle = arena.get(sr).and_then(|n| crate::node_handle::holding(&n.link));
        if let Some(objects) = handle.as_ref().filter(|_| !kept).and_then(|h| h.get()).and_then(|h| crate::node_handle::adopted_sheet_objects(scope, h, false)) {
            crate::adopted_sheets::set_array_length(scope, objects, 0);
        }
        realm(scope, cid).stale_cascade(cid, true);
    }
    // (…the references set once the arena is let go of: setting one needs the scope)
    for h in handles {
        // SAFETY: the handles of the nodes walked, which the arena holds while they are in its trees; nothing between
        // the walk and here runs script or a collection.
        unsafe { &*h }.set_document(scope, Some(doc));
    }
    for (h, code) in registries {
        // SAFETY: as above. (…a code the walk gives is none set or the null registry, which holds no object)
        unsafe { &*h }.set_registry(scope, code, None);
    }
    let documents = old.into_iter().chain([doc]).map(|d| v8::Global::new(scope, v8::Local::<v8::Value>::from(d))).collect();
    let tree = Rc::new(Tree { doc, documents });
    steps.into_iter().rev().map(|step| (step, tree.clone())).collect()
}

// The code of `doc`'s window registry (`UNSET` for a document without a browsing context).
fn window_registry_of(scope: &mut v8::PinScope<'_, '_>, doc: v8::Local<'_, v8::Object>) -> u32 {
    // SAFETY: the handle lives while its object, the caller's, does.
    crate::node_handle::handle_of(scope, doc.into()).map_or(UNSET, |h| unsafe { h.as_ref() }.window_registry())
}
// __dom.importInto(rootNid, document, registryCode, registry) -> the elements with an `id` or a `name` of a clone
// `Document.importNode` made, its node document the source's yet, as `nodes_value` answers: each of its
// shadow-including inclusive descendants given `document` as its node document, and the registry association DOM "clone
// a node" gives it with a fallback registry — the option's (`registryCode`, `registry`), else the document's, which an
// association of none set tracks: an element without a registry — the null one, the template contents' null, or none
// set in a source document without a window's — takes the fallback; one with a window's registry tracks the document; a
// scoped one keeps it. A shadow root and the nodes in its tree take no fallback: without a registry, they have the null
// one. A template's contents are in the document's inert template document, their associations as the clone made them.
fn import_into(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(root) = nid_arg(scope, &args, 0) else { return };
    let doc = v8::Local::<v8::Object>::try_from(args.get(1)).ok();
    let source_inert = crate::editing::document_of(scope, root).is_none_or(|source| window_registry_of(scope, source) == UNSET);
    let window_registry = doc.map_or(UNSET, |doc| window_registry_of(scope, doc));
    let fallback = args.get(2).uint32_value(scope).filter(|&code| code != window_registry).unwrap_or(UNSET);
    let fallback_registry = v8::Local::<v8::Object>::try_from(args.get(3)).ok().filter(|_| fallback >= FIRST_REGISTRY);
    let cid = realm_id(scope);
    let (handles, contents, mapped, named) = {
        let arena = realm(scope, cid);
        let reactions = &arena.ce_reactions;
        let mut handles: Vec<*const NodeHandle> = Vec::new();
        let mut contents: Vec<*const NodeHandle> = Vec::new();
        let mut mapped: Vec<(*const NodeHandle, u32)> = Vec::new();
        let mut named: Vec<NodeId> = Vec::new();
        let mut stack = vec![(root, false)];
        while let Some((id, shadowed)) = stack.pop() {
            let Some(n) = arena.get(id) else { continue };
            let shadow_root = n.kind == NodeKind::Fragment && n.host.is_some();
            if let Some(h) = n.link.handle() {
                handles.push(h);
                let code = h.registry();
                if n.kind == NodeKind::Element || shadow_root {
                    if code == NULL || code == TRACKING || (code == UNSET && source_inert) {
                        mapped.push((h, if shadowed { NULL } else { fallback }));
                    } else if reactions.is_window_registry(code) {
                        mapped.push((h, UNSET));
                    }
                }
            }
            if n.kind == NodeKind::Element && (n.plain_attr("id").is_some() || n.plain_attr("name").is_some()) {
                named.push(id);
            }
            stack.extend(n.children.iter().rev().map(|&c| (c, shadowed || shadow_root)));
            if let Some(sr) = n.shadow_root {
                stack.push((sr, true));
            }
            // (…a template's contents, and those of the templates in them)
            let mut inner: Vec<NodeId> = n.template_content.into_iter().collect();
            while let Some(m) = inner.pop().and_then(|c| arena.get(c)) {
                contents.extend(m.link.handle().map(std::ptr::from_ref));
                inner.extend(m.children.iter().copied().chain(m.shadow_root).chain(m.template_content));
            }
        }
        (handles, contents, mapped, named)
    };
    // (…in the new document's inert template document)
    if !contents.is_empty() {
        let Some(inert) = doc.and_then(|doc| crate::documents::inert_template_document(scope, doc)) else { return };
        for h in contents {
            // SAFETY: as below — the hook makes a document, and runs no script of a page's.
            unsafe { &*h }.set_document(scope, Some(inert));
        }
    }
    for h in handles {
        // SAFETY: the clone's handles, which the arena holds while they are in its tree; nothing in between runs
        // script.
        unsafe { &*h }.set_document(scope, doc);
    }
    for (h, code) in mapped {
        // SAFETY: as above.
        unsafe { &*h }.set_registry(scope, code, fallback_registry.filter(|_| code >= FIRST_REGISTRY));
    }
    rv.set(nodes_value(scope, cid, &named));
}

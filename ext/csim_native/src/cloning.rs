// DOM "clone a node" (§4.5) — the engine's: each copy made of its source's kind, name and data, its attributes copied
// (their values exact, their namespaces), and the state the cloning steps carry over — the `is` value, the custom
// element registry association, a script's "already started" (HTML §4.12.1.1), an input's or a textarea's dirty
// checkedness, indeterminateness and live value (HTML §4.10.5), the nonce (HTML §2.6.4) — a shadow host's clonable
// shadow root attached by the bindings, whose state it is, and its tree cloned into it; and the steps of the bindings'
// own the op answers — an event handler's, a named property's, an image's, a select's, an open `<details>` /
// `<dialog>`'s.

use crate::dom::{NodeData, NodeId, NodeKind, RealmArena, STATE_CHECKED, STATE_CLEAN_VALUE, STATE_CHECKED_DIRTY, STATE_INDETERMINATE, STATE_IS_VALUE};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "cloneTree", clone_tree_op);
    crate::dom::register(scope, ns, "setCloneShadowRootHook", set_clone_shadow_root_hook);
    crate::dom::register(scope, ns, "takeCloneException", take_clone_exception);
}

// The attributes whose steps are the bindings' (`appendedAttributeSteps`, an event handler's content attribute) — a
// `media` element's `src` among them: one created with it invokes its resource selection algorithm (HTML §4.8.11.5).
pub(crate) fn bindings_steps(name: &str, media: bool) -> bool {
    matches!(name, "open" | "id" | "name") || name.starts_with("on") || (media && name == "src")
}

// __dom.cloneTree(node, deep, document) -> [copy, source, copy, names, …], or undefined where the engine declines: DOM
// "clone a node" (§4.5) of `node` (the object) — with its descendants, `deep` — the engine's whole: every copy made in
// the engine, of its source's kind, name, data, attributes and cloned state (`copy_of`), in its source's node document,
// its descendants appended in order; each one's object made only when the page is handed it (node_handle.rs
// `object_of`). After the copy, the elements whose cloning steps are the bindings' too — their attributes'
// (`bindings_steps`), an image's, a select's, a namespaced attribute's names — each with its source and the names of
// those attributes (undefined for none), in tree order. A document's copy is `document`, one the bindings made of the
// source's interface, its children's copies in it. Declined, for the bindings to clone, for a node in no tree of the
// engine's — an attribute.
fn clone_tree_op<'s>(scope: &mut v8::PinScope<'s, '_>, args: v8::FunctionCallbackArguments<'s>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let node = args.get(0);
    let Some(src) = crate::node_handle::nid_of(scope, node) else { return };
    begin_clone(scope);
    let deep = args.get(1).is_true();
    let Some(cid) = crate::dom::dom(scope).arena.get(src).map(|n| n.realm) else { return };
    let (mut held, mut steps) = (Vec::new(), Vec::new());
    let maker = crate::dom::realm_id(scope);
    let document = v8::Local::<v8::Object>::try_from(args.get(2)).ok();
    let copy = if let Some(object) = document {
        let Some(copy) = crate::node_handle::nid_of(scope, args.get(2)) else { return };
        crate::documents::copy(scope, node, src, object, copy);
        let children = crate::dom::dom(scope).arena.get(src).filter(|_| deep).map_or_else(Vec::new, |n| n.children.to_vec());
        for c in children {
            if clone_into(scope, cid, maker, c, Some(copy), Depth::Whole, Some(object), &mut held, &mut steps).is_none() {
                return;
            }
        }
        copy
    } else {
        if !clonable(&crate::dom::dom(scope).arena, src) {
            return;
        }
        let doc = crate::editing::document_of(scope, src);
        let Some(copy) = clone_into(scope, cid, maker, src, None, if deep { Depth::Whole } else { Depth::Alone }, doc, &mut held, &mut steps) else { return };
        copy
    };
    let mut out = vec![crate::dom::node_value(scope, Some(copy))];
    if crate::dom::factory_threw(scope) {
        return;
    }
    out.extend(bindings_value(scope, cid, &steps));
    if crate::dom::factory_threw(scope) {
        return;
    }
    rv.set(v8::Array::new_with_elements(scope, &out).into());
}
// The copies whose cloning steps are the bindings' too, each with its source and the names of the attributes whose
// steps are theirs (`bindings_steps`) — as the page has them: `[source, copy, names, …]`; none where a node factory
// threw (`factory_threw`, which the caller asks). And the steps of the media elements among the copies (text_tracks.rs
// `settle`), which are the engine's.
pub(crate) type BindingsSteps = Vec<(NodeId, NodeId, Vec<String>)>;
pub(crate) fn bindings_value<'s>(scope: &mut v8::PinScope<'s, '_>, cid: i32, steps: &BindingsSteps) -> Vec<v8::Local<'s, v8::Value>> {
    crate::text_tracks::settle(scope);
    let ids: Vec<NodeId> = steps.iter().flat_map(|(s, c, _)| [*s, *c]).collect();
    let Ok(nodes) = v8::Local::<v8::Array>::try_from(crate::dom::nodes_value(scope, cid, &ids)) else { return Vec::new() };
    if crate::dom::factory_threw(scope) {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(steps.len() * 3);
    for (k, (_, _, names)) in steps.iter().enumerate() {
        for i in [2 * k as u32, 2 * k as u32 + 1] {
            out.push(nodes.get_index(scope, i).unwrap_or_else(|| v8::null(scope).into()));
        }
        out.push(names_value(scope, names));
    }
    out
}
// The names of the attributes whose steps are the bindings', or undefined for none.
pub(crate) fn names_value<'s>(scope: &mut v8::PinScope<'s, '_>, names: &[String]) -> v8::Local<'s, v8::Value> {
    if names.is_empty() {
        return v8::undefined(scope).into();
    }
    let values: Vec<v8::Local<'_, v8::Value>> =
        names.iter().map(|n| v8::String::new(scope, n).map_or_else(|| v8::undefined(scope).into(), Into::into)).collect();
    v8::Array::new_with_elements(scope, &values).into()
}

// Whether the engine clones `src` as it is asked to: an element, character data, a processing instruction, a doctype or
// a fragment that is no shadow root.
pub(crate) fn clonable(arena: &RealmArena, src: NodeId) -> bool {
    arena.get(src).is_some_and(|n| match n.kind {
        NodeKind::Element | NodeKind::Text | NodeKind::Comment | NodeKind::ProcessingInstruction => true,
        NodeKind::Fragment => n.host.is_none(),
        NodeKind::Other => n.doctype_ids.is_some(),
        _ => false,
    })
}

// What a clone has left to do, the last first: a list of its own, as a tree nests deeper than the stack goes.
enum Work<'s> {
    // `src` copied into `parent`, with what it holds…
    Node { src: NodeId, parent: NodeId, depth: Depth, doc: Option<v8::Local<'s, v8::Object>> },
    // …after its children, a shadow host's clonable shadow root onto its copy, and that tree with it, of a node
    // copied alone too: the root the bindings attach as the source's was, whose state is theirs…
    Shadow { src: NodeId, copy: NodeId, depth: Depth, doc: Option<v8::Local<'s, v8::Object>> },
    // …the root's slots then assigned the copy's children, their `slotchange` signaled…
    Slots(NodeId),
    // …and a template's contents, deep: a fragment of their own, in the source contents' node document — the inert one
    // — with template contents' null registry, holding copies of theirs…
    Contents { src: NodeId, copy: NodeId },
    // …the copy's once it holds them.
    Filled { copy: NodeId, fragment: NodeId },
}
// How much of a node `clone_into` copies: it alone, all it holds, or that but the descendants — in its shadow trees too —
// which are excluded, with what they hold (DOM "clone a node", its excludeDescendant).
#[derive(Clone, Copy)]
pub(crate) enum Depth {
    Alone,
    Whole,
    But(fn(&NodeData) -> bool),
}
// The children of `src` to copy into `parent`, the first next.
fn push_children<'s>(scope: &mut v8::PinScope<'s, '_>, work: &mut Vec<Work<'s>>, src: NodeId, parent: NodeId, depth: Depth, doc: Option<v8::Local<'s, v8::Object>>) {
    let arena = &crate::dom::dom(scope).arena;
    let Some(n) = arena.get(src) else { return };
    let copied = |c: &NodeId| !matches!(depth, Depth::But(excluded) if arena.get(*c).is_some_and(excluded));
    work.extend(n.children.iter().rev().copied().filter(copied).map(|c| Work::Node { src: c, parent, depth, doc }));
}

// A copy of `src`, appended to `parent` (none: the clone's root), made by realm `maker`'s code, and — by its `depth` — its
// children's after it: each held (`held`) until its object is made or a tree holds it, and the elements whose steps are
// the bindings' too noted with their sources (`steps`), in tree order. None where a hook of the bindings threw
// (`clone_shadow_root`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn clone_into<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    cid: i32,
    maker: i32,
    src: NodeId,
    parent: Option<NodeId>,
    depth: Depth,
    doc: Option<v8::Local<'s, v8::Object>>,
    held: &mut Vec<v8::cppgc::Persistent<crate::node_handle::NodeHandle>>,
    steps: &mut BindingsSteps,
) -> Option<NodeId> {
    let root = copy_node(scope, cid, maker, src, parent, doc, held, steps)?;
    let mut work = Vec::new();
    push_rest(scope, &mut work, src, root, depth, doc);
    while let Some(next) = work.pop() {
        match next {
            Work::Node { src, parent, depth, doc } => {
                let copy = copy_node(scope, cid, maker, src, Some(parent), doc, held, steps)?;
                push_rest(scope, &mut work, src, copy, depth, doc);
            }
            Work::Shadow { src, copy, depth, doc } => {
                let shadow = crate::dom::dom(scope).arena.get(src).and_then(|n| n.shadow_root);
                if let (Some(shadow), Some(root)) = (shadow, clone_shadow_root(scope, cid, src, copy)?) {
                    work.push(Work::Slots(root));
                    push_children(scope, &mut work, shadow, root, depth, doc);
                }
            }
            Work::Slots(root) => {
                crate::dom::assign_slots_in(scope, cid, Some(root), &[]);
            }
            Work::Contents { src, copy } => {
                let Some(contents) = crate::dom::dom(scope).arena.get(src).and_then(|n| n.template_content) else { continue };
                let doc = crate::dom::dom(scope).arena.get(contents).and_then(|n| n.link.handle().map(|h| h as *const crate::node_handle::NodeHandle));
                // SAFETY: the source's handle lives while its node is in the arena, which this op does not change.
                let doc = doc.and_then(|h| unsafe { &*h }.document(scope));
                let fragment = crate::dom::realm(scope, cid).create(NodeData::of_kind(NodeKind::Fragment, Vec::new()), None);
                let handle = crate::node_handle::bare(scope, fragment, doc, maker);
                if let Some(h) = handle.get() {
                    h.set_registry_state(crate::ce_reactions::TRACKING);
                }
                held.push(handle);
                work.push(Work::Filled { copy, fragment });
                push_children(scope, &mut work, contents, fragment, Depth::Whole, doc);
            }
            Work::Filled { copy, fragment } => crate::dom::realm(scope, cid).set_template_content(copy, Some(fragment)),
        }
    }
    Some(root)
}
// What is left of `src` once `copy` is made of it.
fn push_rest<'s>(scope: &mut v8::PinScope<'s, '_>, work: &mut Vec<Work<'s>>, src: NodeId, copy: NodeId, depth: Depth, doc: Option<v8::Local<'s, v8::Object>>) {
    let Some(n) = crate::dom::dom(scope).arena.get(src) else { return };
    let deep = !matches!(depth, Depth::Alone);
    if deep && n.template_content.is_some() {
        work.push(Work::Contents { src, copy });
    }
    if n.shadow_root.is_some() {
        work.push(Work::Shadow { src, copy, depth: if deep { depth } else { Depth::Whole }, doc });
    }
    if deep {
        push_children(scope, work, src, copy, depth, doc);
    }
}

// One copy, of `src` alone, appended to `parent`: `clone_into`'s for each node.
#[allow(clippy::too_many_arguments)]
fn copy_node(
    scope: &mut v8::PinScope<'_, '_>,
    cid: i32,
    maker: i32,
    src: NodeId,
    parent: Option<NodeId>,
    doc: Option<v8::Local<'_, v8::Object>>,
    held: &mut Vec<v8::cppgc::Persistent<crate::node_handle::NodeHandle>>,
    steps: &mut BindingsSteps,
) -> Option<NodeId> {
    let arena = crate::dom::realm(scope, cid);
    let n = arena.get(src)?;
    let (data, state, value, bindings) = copy_of(n);
    let media = crate::media::is_media(n);
    let names: Vec<String> = n.attributes.iter().map(|(k, _)| k).filter(|k| bindings_steps(k, media)).cloned().collect();
    let attributes = (n.kind == NodeKind::Element)
        .then(|| (n.attributes.clone(), n.attr_u16.clone(), (n.attr_ns.clone(), n.attr_ns_u16.clone())));
    let copy = arena.create(data, parent);
    // (…its attributes written as any element's are — its id, its radio group, its direction, its slot, as the engine
    // notes them: `replace_attributes`)
    if let Some((attributes, attr_u16, namespaces)) = attributes {
        crate::dom::replace_attributes(scope, cid, copy, attributes, attr_u16, Some(namespaces));
    }
    let arena = crate::dom::realm(scope, cid);
    arena.media_created(copy);
    arena.media_made(copy, crate::text_tracks::Made::Whole);
    arena.clone_nonce(src, copy);
    let style_blocked = arena.get(src).map_or(0, |n| n.element_flags & crate::element_flags::STYLE_ATTRIBUTE_BLOCKED);
    let written = arena.get(src).and_then(|n| n.written_style.clone());
    // (…the copy's state and live value written as it is made, in no tree yet: nothing shows it, so no generation moves
    // — a clone read for its text alone keeps the page's rendered memo)
    if let Some(c) = arena.get_mut_quietly(copy) {
        c.state |= state;
        c.element_flags |= style_blocked;
        // (…the block its `style` attribute has, its `url()`s of the base they were parsed at)
        c.written_style = written;
        if value.is_some() {
            c.value = value;
        }
    }
    // (…a dirty checkedness its radio group's too)
    if state != 0 {
        arena.note_radio(copy);
    }
    let handle = crate::node_handle::bare(scope, copy, doc, maker);
    // (…an element's custom element registry association, the source's)
    let from = crate::dom::dom(scope).arena.get(src).filter(|n| n.kind == NodeKind::Element).and_then(|n| n.link.handle().map(|h| h as *const _));
    if let (Some(from), Some(to)) = (from, handle.get()) {
        // SAFETY: the source's handle lives while its node is in the arena, which this op does not change.
        crate::ce_reactions::copy_registry(scope, unsafe { &*from }, to);
    }
    held.push(handle);
    // (…noted too where it may be a custom element: the bindings upgrade the copies in the order they were made, as the
    // upgrade reactions "create an element" enqueues for them run)
    let candidate = crate::dom::dom(scope).arena.get(copy).is_some_and(|n| n.is_html() && (n.local_name.contains('-') || n.is_value.is_some()));
    if bindings || candidate {
        steps.push((src, copy, names));
    }
    Some(copy)
}

// The shadow root the bindings attach to `copy` for its source `src`'s, as DOM "clone a node" does a clonable one's —
// the hook of realm `cid`, whose nodes they are (dom-nodes.js `NATIVE_REALM.cloneShadowRoot`): Some(None) where it is
// not clonable (or the realm has no hook); None where the hook threw — what it threw kept for the bindings to rethrow
// once they have finished what the op changed (`takeCloneException`), the clone stopping there — or making an object
// did, its exception pending.
fn clone_shadow_root(scope: &mut v8::PinScope<'_, '_>, cid: i32, src: NodeId, copy: NodeId) -> Option<Option<NodeId>> {
    let source = crate::dom::node_value(scope, Some(src));
    let made = crate::dom::node_value(scope, Some(copy));
    if crate::dom::factory_threw(scope) {
        return None;
    }
    let hook = crate::dom::dom(scope).clone_shadow_hooks.get(&cid).cloned();
    let Some(hook) = hook.and_then(|h| h.to_local(scope)) else { return Some(None) };
    let global: v8::Local<'_, v8::Value> = scope.get_current_context().global(scope).into();
    v8::tc_scope!(let tc, scope);
    let root = hook.call(tc, global, &[source, made]);
    if let Some(exception) = tc.exception().filter(|_| root.is_none()) {
        let exception = v8::Global::new(tc, exception);
        crate::dom::dom(tc).clone_exception = Some(exception);
        return None;
    }
    let root = crate::node_handle::nid_of(tc, root?);
    // (…the copy as declarative as its source, with its `shadowrootadoptedstylesheets` as written — a serializable
    // one's getHTML round-trips it — and available to element internals where either is)
    let arena = &mut crate::dom::dom(tc).arena;
    let from = arena.get(src).and_then(|s| s.shadow_root).and_then(|r| arena.get(r)).map(|r| (r.shadow_init, r.adopted_sheets_attr.clone()));
    if let (Some(copy_root), Some((init, adopted))) = (root, from) {
        if let Some(n) = arena.get_mut_quietly(copy_root) {
            let carried = crate::dom::SHADOW_DECLARATIVE | crate::dom::SHADOW_INTERNALS;
            n.shadow_init = (n.shadow_init & !crate::dom::SHADOW_DECLARATIVE) | (init & carried);
            n.adopted_sheets_attr = adopted;
        }
    }
    Some(root)
}
// An op that clones, beginning: nothing thrown yet.
pub(crate) fn begin_clone(scope: &mut v8::PinScope<'_, '_>) {
    crate::dom::dom(scope).clone_exception = None;
}

// __dom.takeCloneException() -> `[exception]` where a shadow root's hook threw in the op that cloned last, the bindings
// to throw it once they have finished what that op changed; null for none.
fn take_clone_exception(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(exception) = crate::dom::dom(scope).clone_exception.take() else { return rv.set_null() };
    let exception = v8::Local::new(scope, exception);
    rv.set(v8::Array::new_with_elements(scope, &[exception]).into());
}

// __dom.setCloneShadowRootHook(hook) — the realm's hook a clone attaches a shadow root through (`clone_shadow_root`).
fn set_clone_shadow_root_hook(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(hook) = v8::Local::<v8::Function>::try_from(args.get(0)) else { return };
    let cid = crate::dom::realm_id(scope);
    let hook = v8::Weak::new(scope, hook);
    crate::dom::dom(scope).clone_shadow_hooks.insert(cid, hook);
}

// What a copy of `n` is made of — its attributes are written after (`replace_attributes`): its kind, data, name, `is`
// value and a script's "already started" (DOM
// "clone a node" steps 2-4, HTML's cloning steps); the element states the cloning steps carry over (an input's or a
// textarea's dirty checkedness and indeterminateness: HTML §4.10.5) and its live value; and whether the bindings have
// steps of their own for it (`bindings_steps`, an image, a select, a namespaced attribute's names).
fn copy_of(n: &NodeData) -> (NodeData, u32, Option<Box<[u16]>>, bool) {
    let control = n.is_html_named("input") || n.is_html_named("textarea");
    let state = n.state & if control { STATE_IS_VALUE | STATE_CHECKED_DIRTY | STATE_CHECKED | STATE_INDETERMINATE | STATE_CLEAN_VALUE } else { STATE_IS_VALUE };
    let data = NodeData {
        local_name: n.local_name.clone(),
        ns: n.ns.clone(),
        prefix: n.prefix.clone(),
        name_u16: n.name_u16.clone(),
        cdata: n.cdata,
        doctype_ids: n.doctype_ids.clone(),
        is_value: n.is_value.clone(),
        script_flags: n.script_flags & crate::script::SCRIPT_ALREADY_STARTED,
        ..NodeData::of_kind(n.kind, n.data.clone())
    };
    // (…an image's data the bindings' to update — an `<img>`, an `<input>` (an image button is one by its type, which
    // may change), an SVG `<image>`, a `<video poster>`: dom-nodes.js `hasImageRequest`)
    let image = n.is_html_named("input") || crate::image_requests::is_image_element(n);
    let media = crate::media::is_media(n);
    let bindings = n.kind == NodeKind::Element
        && (n.attributes.iter().any(|(k, _)| bindings_steps(k, media)) || image || n.is_html_named("select"));
    (data, state, if control { n.value.clone() } else { None }, bindings)
}

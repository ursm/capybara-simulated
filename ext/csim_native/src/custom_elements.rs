// Custom elements (HTML §4.13): which elements of a subtree a tree change owes reactions to — the connected, disconnected,
// adopted and move callbacks — in shadow-including tree order: those that are custom (`STATE_CUSTOM`; one an upgrade is
// constructing is not yet, nor is a failed one). The bindings run the callbacks.

use crate::dom::{nid_arg, realm_id, NodeData, NodeId, NodeKind, RealmArena, STATE_CUSTOM};

impl RealmArena {
    // The elements among `root`'s shadow-including inclusive descendants that `pick` takes, in shadow-including tree
    // order (a host, then its shadow tree, then its children).
    pub(crate) fn shadow_including_elements(&self, root: NodeId, pick: impl Fn(&NodeData) -> bool) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let Some(n) = self.get(id) else { continue };
            if n.kind == NodeKind::Element && pick(n) {
                out.push(id);
            }
            stack.extend(n.children.iter().rev());
            if let Some(shadow) = n.shadow_root {
                stack.extend(self.get(shadow).into_iter().flat_map(|s| s.children.iter().rev()));
            }
        }
        out
    }
    // …and the elements among `root`'s inclusive descendants — not a shadow tree's — that `pick` takes, in tree order.
    pub(crate) fn inclusive_elements(&self, root: NodeId, pick: impl Fn(&NodeData) -> bool) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let Some(n) = self.get(id) else { continue };
            if n.kind == NodeKind::Element && pick(n) {
                out.push(id);
            }
            stack.extend(n.children.iter().rev());
        }
        out
    }
    // …those that are custom.
    pub(crate) fn custom_elements_in(&self, root: NodeId) -> Vec<NodeId> {
        self.shadow_including_elements(root, |n| n.state & STATE_CUSTOM != 0)
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    crate::dom::register(scope, ns, "validCustomElementName", valid_custom_element_name, context_id);
    crate::dom::register(scope, ns, "customElementsIn", custom_elements_in, context_id);
    crate::dom::register(scope, ns, "attachShadowPlan", attach_shadow_plan, context_id);
    crate::dom::register(scope, ns, "declarativeShadowFlags", declarative_shadow_flags, context_id);
}

// What an element's local name makes of it as a shadow host (DOM "attach a shadow root" step 2, "valid shadow host
// name"): none (0) — another namespace's element, or a name neither listed nor a valid custom element name (`font-face`
// and the other reserved hyphenated names are none: Chrome's NotSupportedError) — one of the listed elements
// (`HOST_LISTED`), or a custom element's name (`HOST_CUSTOM`), whose definition may disable a shadow root.
const HOST_LISTED: u32 = 1;
const HOST_CUSTOM: u32 = 2;
const SHADOW_HOSTS: [&str; 18] = [
    "article", "aside", "blockquote", "body", "div", "footer", "h1", "h2", "h3", "h4", "h5", "h6", "header", "main", "nav",
    "p", "section", "span",
];
pub(crate) fn shadow_host_kind(node: &crate::dom::NodeData) -> u32 {
    let name = &*node.local_name;
    if !node.is_html() {
        0
    } else if SHADOW_HOSTS.contains(&name) {
        HOST_LISTED
    } else if crate::element_state::is_valid_custom_element_name(name) {
        HOST_CUSTOM
    } else {
        0
    }
}
// DOM "attach a shadow root" of an element, as `attachShadowPlan` answers it: refused — not a valid shadow host (step 2),
// or its definition, a custom element name's or an is value's, disables shadow roots (step 3): "does not support" — or,
// the element a shadow host already (step 4), refused unless its root is declarative and of the mode asked — "already
// hosts" — and else that root reused, its children replaced with none and its declarative flag cleared by the bindings
// (its other members kept as they were: whatwg/dom#1246); else a new root (steps 5-…), its flags the ones asked with
// "available to element internals" where the element is custom or precustomized — packed `flags << ATTACH_SHIFT |
// ATTACH_NEW`, what it comes to the bits under `ATTACH_HOW`.
const ATTACH_UNSUPPORTED: u32 = 0;
const ATTACH_HOSTS: u32 = 1;
const ATTACH_REUSE: u32 = 2;
const ATTACH_NEW: u32 = 3;
#[allow(dead_code)]
const ATTACH_HOW: u32 = 3;
const ATTACH_SHIFT: u32 = 2;
// __dom.attachShadowPlan(host, flags) -> what attaching a shadow root of the SHADOW_* `flags` (dom.rs) to the element
// `host` (its object) comes to.
fn attach_shadow_plan(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    use crate::dom::{SHADOW_CLOSED, SHADOW_DECLARATIVE, SHADOW_INTERNALS, STATE_PRECUSTOMIZED};
    rv.set_uint32(ATTACH_UNSUPPORTED);
    let Some(id) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let flags = args.get(1).uint32_value(scope).unwrap_or(0) as u8;
    let cid = realm_id(scope, &args);
    let Some(n) = crate::dom::dom(scope).arena.get(id) else { return };
    let kind = shadow_host_kind(n);
    let defined = kind == HOST_CUSTOM || n.is_value.is_some();
    if kind == 0 || (defined && crate::ce_reactions::shadow_disabled(scope, cid, args.get(0))) {
        return;
    }
    let arena = &crate::dom::dom(scope).arena;
    let Some(n) = arena.get(id) else { return };
    if let Some(root) = n.shadow_root.and_then(|r| arena.get(r)) {
        let reused = root.shadow_init & SHADOW_DECLARATIVE != 0 && root.shadow_init & SHADOW_CLOSED == flags & SHADOW_CLOSED;
        return rv.set_uint32(if reused { ATTACH_REUSE } else { ATTACH_HOSTS });
    }
    let internals = if n.state & (STATE_CUSTOM | STATE_PRECUSTOMIZED) != 0 { SHADOW_INTERNALS } else { 0 };
    rv.set_uint32(u32::from(flags | internals) << ATTACH_SHIFT | ATTACH_NEW);
}
// The shadow root a `<template shadowrootmode>` asks of its parser (HTML "insert a template start tag" steps): declarative
// and available to element internals, its mode `shadowrootmode`'s (`closed` in any case, else open), its delegatesFocus,
// clonable and serializable set by the `shadowrootdelegatesfocus` / `shadowrootclonable` / `shadowrootserializable`
// attributes, its slot assignment manual for a `shadowrootslotassignment` of `manual` — and its registry null
// (`DECLARATIVE_NULL_REGISTRY`) for a `shadowrootcustomelementregistry`.
const DECLARATIVE_NULL_REGISTRY: u32 = 1 << 8;
// __dom.declarativeShadowFlags(templateNid) -> the SHADOW_* flags (dom.rs), and `DECLARATIVE_NULL_REGISTRY`.
fn declarative_shadow_flags(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    use crate::dom::{SHADOW_CLONABLE, SHADOW_CLOSED, SHADOW_DECLARATIVE, SHADOW_DELEGATES_FOCUS, SHADOW_INTERNALS, SHADOW_MANUAL_SLOTS, SHADOW_SERIALIZABLE};
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_uint32(0) };
    let Some(n) = crate::dom::dom(scope).arena.get(id) else { return rv.set_uint32(0) };
    let has = |name: &str| n.plain_attr(name).is_some();
    let is = |name: &str, value: &str| n.plain_attr(name).is_some_and(|v| v.eq_ignore_ascii_case(value));
    let flags = [
        (true, SHADOW_DECLARATIVE | SHADOW_INTERNALS),
        (is("shadowrootmode", "closed"), SHADOW_CLOSED),
        (has("shadowrootdelegatesfocus"), SHADOW_DELEGATES_FOCUS),
        (has("shadowrootclonable"), SHADOW_CLONABLE),
        (has("shadowrootserializable"), SHADOW_SERIALIZABLE),
        (is("shadowrootslotassignment", "manual"), SHADOW_MANUAL_SLOTS),
    ]
    .into_iter()
    .fold(0, |acc, (on, bit)| if on { acc | bit } else { acc });
    let null_registry = if has("shadowrootcustomelementregistry") { DECLARATIVE_NULL_REGISTRY } else { 0 };
    rv.set_uint32(u32::from(flags) | null_registry);
}

// __dom.customElementsIn(rootNid) -> the custom elements of its subtree (`custom_elements_in`), as `nodes_value` answers.
fn custom_elements_in(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(root) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope, &args);
    let ids = crate::dom::realm(scope, cid).custom_elements_in(root);
    rv.set(crate::dom::nodes_value(scope, cid, &ids));
}

#[cfg(test)]
mod tests {
    use crate::dom::{NodeData, NodeId, NodeKind, RealmArena, STATE_CUSTOM};
    use web_atoms::ns;

    fn element(arena: &mut RealmArena, parent: Option<NodeId>, custom: bool) -> NodeId {
        let mut n = NodeData::of_kind(NodeKind::Element, Vec::new());
        n.local_name = "x-a".into();
        n.ns = ns!(html);
        n.state = if custom { STATE_CUSTOM } else { 0 };
        arena.create(n, parent)
    }

    #[test]
    fn a_shadow_host_is_listed_or_custom() {
        let html = |name: &str| NodeData { local_name: name.into(), ns: ns!(html), ..NodeData::of_kind(NodeKind::Element, Vec::new()) };
        assert_eq!(super::shadow_host_kind(&html("div")), super::HOST_LISTED);
        assert_eq!(super::shadow_host_kind(&html("x-a")), super::HOST_CUSTOM);
        assert_eq!(super::shadow_host_kind(&html("font-face")), 0);
        assert_eq!(super::shadow_host_kind(&html("img")), 0);
        let svg = NodeData { local_name: "div".into(), ns: ns!(svg), ..NodeData::of_kind(NodeKind::Element, Vec::new()) };
        assert_eq!(super::shadow_host_kind(&svg), 0);
    }

    #[test]
    fn custom_elements_in_shadow_including_order() {
        let mut arena = RealmArena::default();
        let host = element(&mut arena, None, true);
        let shadow = arena.create(NodeData::of_kind(NodeKind::Fragment, Vec::new()), None);
        arena.get_mut_quietly(host).unwrap().shadow_root = Some(shadow);
        let inner = element(&mut arena, Some(shadow), true);
        let child = element(&mut arena, Some(host), true);
        element(&mut arena, Some(child), false);
        assert_eq!(arena.custom_elements_in(host), vec![host, inner, child]);
    }
}

// __dom.validCustomElementName(name) -> whether `name` is a valid custom element name (element_state.rs).
fn valid_custom_element_name(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let name = args.get(0).to_rust_string_lossy(scope);
    rv.set_bool(crate::element_state::is_valid_custom_element_name(&name));
}

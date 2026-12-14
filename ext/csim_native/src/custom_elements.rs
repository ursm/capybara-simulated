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
    crate::dom::register(scope, ns, "checkConstructed", check_constructed, context_id);
    crate::dom::register(scope, ns, "checkAttachInternals", check_attach_internals, context_id);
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
// DOM "attach a shadow root" of an element, as `attachShadowPlan` answers it: refused, by an exception thrown — not a
// valid shadow host (step 2), or its definition, a custom element name's or an is value's, disables shadow roots (step
// 3), or a shadow host already (step 4) whose root is not declarative, or not of the mode asked — or that root reused
// (`ATTACH_REUSE`), its children replaced with none and its declarative flag cleared by the bindings (its other members
// kept as they were: whatwg/dom#1246) — else a new root (steps 5-…), its flags the ones asked with "available to
// element internals" where the element is custom or precustomized.
const ATTACH_REUSE: i32 = -1;
// __dom.attachShadowPlan(host, flags) -> the SHADOW_* flags (dom.rs) of the root to attach to the element `host` (its
// object) for one of `flags`, or `ATTACH_REUSE`.
fn attach_shadow_plan(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    use crate::dom::{SHADOW_CLOSED, SHADOW_DECLARATIVE, SHADOW_INTERNALS, STATE_PRECUSTOMIZED};
    let Some(id) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let flags = args.get(1).uint32_value(scope).unwrap_or(0) as u8;
    let cid = realm_id(scope, &args);
    let Some(n) = crate::dom::dom(scope).arena.get(id) else { return };
    let kind = shadow_host_kind(n);
    let defined = kind == HOST_CUSTOM || n.is_value.is_some();
    if kind == 0 || (defined && crate::ce_reactions::shadow_disabled(scope, cid, args.get(0))) {
        return crate::clone::throw_named(scope, "NotSupportedError", "Failed to execute 'attachShadow' on 'Element': This element does not support attachShadow");
    }
    let arena = &crate::dom::dom(scope).arena;
    let Some(n) = arena.get(id) else { return };
    if let Some(root) = n.shadow_root.and_then(|r| arena.get(r)) {
        if root.shadow_init & SHADOW_DECLARATIVE != 0 && root.shadow_init & SHADOW_CLOSED == flags & SHADOW_CLOSED {
            return rv.set_int32(ATTACH_REUSE);
        }
        return crate::clone::throw_named(scope, "NotSupportedError", "Failed to execute 'attachShadow' on 'Element': Shadow root cannot be created on a host which already hosts a shadow tree.");
    }
    let internals = if n.state & (STATE_CUSTOM | STATE_PRECUSTOMIZED) != 0 { SHADOW_INTERNALS } else { 0 };
    rv.set_int32(i32::from(flags | internals));
}

// __dom.checkConstructed(result, document, localName): DOM "create an element"'s checks of what a custom element's
// constructor returned (its node, undefined where it is none), as it is called for `document`'s `localName` — its
// refusal thrown: a TypeError where it is no HTMLElement (the constructor's callback conversion), else a
// NotSupportedError where the constructor gave it an attribute, a child, a parent, another document or another local
// name. (An element made so has no node document until the creation gives it one.)
fn check_constructed(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let (result, document) = (nid_arg(scope, &args, 0), nid_arg(scope, &args, 1));
    let local_name = args.get(2).to_rust_string_lossy(scope);
    let Some(result) = result.filter(|&r| crate::dom::dom(scope).arena.get(r).is_some_and(NodeData::is_html)) else {
        return crate::clone::throw_type_error(scope, "The result of a custom element's constructor must implement the HTMLElement interface");
    };
    let made_in = crate::dom::node_document(scope, result);
    let Some(n) = crate::dom::dom(scope).arena.get(result) else { return };
    let what = if !n.attributes.is_empty() {
        "must not have attributes"
    } else if !n.children.is_empty() {
        "must not have children"
    } else if n.parent.is_some() {
        "must not have a parent"
    } else if made_in.is_some() && made_in != document {
        "must be in the same document"
    } else if *n.local_name != *local_name {
        "must have the same local name"
    } else {
        return;
    };
    crate::clone::throw_named(scope, "NotSupportedError", &format!("The result of a custom element's constructor {what}"));
}

// __dom.checkAttachInternals(element, attached): HTML `attachInternals()`'s checks of the element, its object —
// `attached` whether it has an ElementInternals already — its refusal thrown: a customized built-in (its is value), one
// with no definition, or whose definition disables internals, or neither being upgraded nor custom (made before its
// definition and never upgraded, or failed).
fn check_attach_internals(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    use crate::ce_reactions::Internals;
    let Some(id) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let cid = realm_id(scope, &args);
    let definition = crate::ce_reactions::internals_of(scope, cid, args.get(0));
    let Some(n) = crate::dom::dom(scope).arena.get(id) else { return };
    let why = if n.is_value.is_some() || definition == Internals::Undefined {
        "Unable to attach ElementInternals to non-custom elements."
    } else if definition == Internals::Disabled {
        "ElementInternals is disabled by disabledFeatures static field."
    } else if args.get(1).is_true() {
        "ElementInternals for the specified element was already attached."
    } else if n.state & (STATE_CUSTOM | crate::dom::STATE_PRECUSTOMIZED) == 0 {
        "The element is not a custom element, nor being upgraded to one."
    } else {
        return;
    };
    crate::clone::throw_named(scope, "NotSupportedError", &format!("Failed to execute 'attachInternals' on 'HTMLElement': {why}"));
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

// HTML's content patching: a `<template for=name>` the parser meets puts what it holds where a `<?marker name=…?>` stands in
// its scope, or in place of what is between a `<?start name=…?>` and its `<?end?>` — out of the order of the markup — and is
// itself in no tree (§4.12.3 "prepare content patching", "find markers"; §13.2.6.4.4, a `template` start and end tag). The
// parser's build (html_parse.rs) asks as it would insert one (`patch`), has what goes into its contents go there
// (insertion_location.rs), and tells of it popped off the stack of open elements (`patched`).

use html5ever::ns;
use html5ever::Namespace;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::dom::{realm, NodeData, NodeId, NodeKind, RealmArena};
use crate::html_parse::{Build, BUILT_PATCHED};
use crate::insertion_location::Location;
use crate::validity::Asking;

// A `<template for>` the build made and is yet to insert, and the `<body>` on the stack of open elements.
pub(crate) struct TemplateFor {
    pub(crate) handle: i32,
    pub(crate) element: NodeId,
    pub(crate) body: Option<NodeId>,
}

// One that patches, until it is popped off that stack: its contents, which the redirection map has go to its "insertion
// target", and its "insertion start marker" and "insertion end marker" — one and the same for a `<?marker?>`, no end for a
// `<?start?>` that goes on to the end of its parent.
pub(crate) struct Patch {
    handle: i32,
    pub(crate) contents: NodeId,
    pub(crate) target: NodeId,
    start: NodeId,
    end: Option<NodeId>,
}

// …and what the tree builder is told of it: its "template content namespace", and how deep its contents go.
pub(crate) struct PatchPlace {
    pub(crate) template: i32,
    pub(crate) namespace: Namespace,
    pub(crate) depth: u32,
}

// The `<?marker?>`s and `<?start?>`s there are, by their `name`: what "find markers" looks for, which a walk of the whole
// scope for every `<template for>` of a page would find too late.
#[derive(Default)]
pub(crate) struct Markers {
    named: FxHashMap<Vec<u16>, Named>,
    names: FxHashMap<NodeId, Vec<u16>>,
    // …and those made, or whose data was written, since that was last read.
    unread: FxHashSet<NodeId>,
    // Moves with every node with children put into a tree, which may change the order of markers in it and out of it: a
    // marker put into one is `unread` again, and no other's order changes.
    moves: u64,
}

// The markers of one name, and those of them in a scope in tree order, the first last, as of `moves` — what the templates
// of a page that names them all alike take one after another.
#[derive(Default)]
struct Named {
    ids: FxHashSet<NodeId>,
    ordered: Option<(NodeId, u64, Vec<NodeId>)>,
}

impl Markers {
    fn drop_name(&mut self, id: NodeId) {
        let Some(name) = self.names.remove(&id) else { return };
        if let Some(named) = self.named.get_mut(&name) {
            named.ids.remove(&id);
            if named.ids.is_empty() {
                self.named.remove(&name);
            }
        }
    }
    pub(crate) fn forget(&mut self, id: NodeId) {
        self.unread.remove(&id);
        self.drop_name(id);
    }
}

impl RealmArena {
    // The node `id` was made, or its data written.
    pub(crate) fn note_marker(&mut self, id: NodeId) {
        if self.get(id).is_some_and(is_marker) {
            self.markers.unread.insert(id);
        }
    }
    // `nodes` are put into a tree.
    pub(crate) fn markers_moved(&mut self, nodes: &[NodeId]) {
        if self.markers.names.is_empty() && self.markers.unread.is_empty() {
            return;
        }
        for &id in nodes {
            match self.get(id) {
                Some(n) if is_marker(n) => _ = self.markers.unread.insert(id),
                Some(n) if !n.children.is_empty() => self.markers.moves += 1,
                _ => {}
            }
        }
    }
    // The first marker of `name` among the descendants of `scope`.
    fn first_marker(&mut self, scope: NodeId, asked: &[u16]) -> Option<NodeId> {
        let mut put = Vec::new();
        for id in std::mem::take(&mut self.markers.unread) {
            // (…one that had a name, moved or renamed: where it was in the order of that is nothing to go by)
            if let Some(had) = self.markers.names.get(&id).and_then(|name| self.markers.named.get_mut(name)) {
                had.ordered = None;
            }
            self.markers.drop_name(id);
            let Some(name) = self.get(id).and_then(marker_name) else { continue };
            let named = self.markers.named.entry(name.clone()).or_default();
            named.ids.insert(id);
            // (…one new to a name asked for put in its place below, as the contents of a patch may hold the next's marker)
            named.ordered.take_if(|_| name != *asked);
            if name == *asked {
                put.push(id);
            }
            self.markers.names.insert(id, name);
        }
        // (…taken out while the tree is asked, and put back)
        let mut named = self.markers.named.remove(asked)?;
        let moves = self.markers.moves;
        let inside = |id: &NodeId| self.is_inclusive_ancestor(scope, *id);
        // (…those a patch took out since, or that have another name now, passed over)
        let gone = |id: &NodeId, named: &Named| !named.ids.contains(id) || !inside(id);
        let kept = named.ordered.take().filter(|&(of, at, _)| of == scope && at == moves).and_then(|(.., mut ordered)| {
            while ordered.last().is_some_and(|id| gone(id, &named)) {
                ordered.pop();
            }
            for &id in put.iter().filter(|id| inside(id)) {
                // (…one taken out since in the way, and all are put in order again)
                let mut lost = false;
                let at = ordered.partition_point(|&o| {
                    let order = self.tree_order(id, o);
                    lost |= order.is_none();
                    order == Some(std::cmp::Ordering::Less)
                });
                if lost {
                    return None;
                }
                ordered.insert(at, id);
            }
            Some(ordered)
        });
        let ordered = kept.unwrap_or_else(|| {
            let mut ids: Vec<NodeId> = named.ids.iter().copied().filter(inside).collect();
            ids.sort_by(|&a, &b| self.tree_order(b, a).unwrap_or(std::cmp::Ordering::Equal));
            ids
        });
        let first = ordered.last().copied();
        named.ordered = Some((scope, moves, ordered));
        self.markers.named.insert(asked.to_vec(), named);
        first
    }
    // HTML "find markers": the first marker named `name` among the descendants of `scope` and the one that ends it — itself
    // for a `<?marker?>`, none for a `<?start?>` with no `<?end?>` of its own after it.
    fn find_markers(&mut self, scope: NodeId, name: &str) -> Option<(NodeId, Option<NodeId>)> {
        let start = self.first_marker(scope, &name.encode_utf16().collect::<Vec<u16>>())?;
        let instruction = |id: NodeId| self.get(id).filter(|n| n.kind == NodeKind::ProcessingInstruction).map(|n| &*n.local_name);
        if instruction(start) == Some("marker") {
            return Some((start, Some(start)));
        }
        let siblings = self.parent_of(start).and_then(|p| self.get(p)).map_or(&[][..], |p| &p.children[self.child_index(start) + 1..]);
        let mut nested = 0;
        for &sibling in siblings {
            match instruction(sibling) {
                Some("start") => nested += 1,
                Some("end") if nested == 0 => return Some((start, Some(sibling))),
                Some("end") => nested -= 1,
                _ => {}
            }
        }
        Some((start, None))
    }
    // What a template to go into `parent` patches: that, but the document element too for one in the document's body, where
    // that `body` is on the stack of open elements — not one a fragment's parse puts there.
    fn patch_scope(&self, parent: NodeId, body: Option<NodeId>) -> NodeId {
        let document = Some(self.root_of(parent)).filter(|&r| self.get(r).is_some_and(|r| r.kind == NodeKind::Document));
        let in_body = body == Some(parent) && document.is_some_and(|d| self.body_element(d) == Some(parent));
        self.parent_of(parent).filter(|_| in_body).unwrap_or(parent)
    }
    // HTML "resolve a parser context namespace" of the node a marker is in — but none for a MathML `annotation-xml` or a
    // MathML text integration point, which takes no patch. (…a template's contents and a shadow tree the HTML one)
    fn patch_namespace(&self, target: NodeId) -> Option<Namespace> {
        let Some(n) = self.get(target).filter(|n| n.kind == NodeKind::Element) else { return Some(ns!(html)) };
        match (&*n.ns, &*n.local_name) {
            ("http://www.w3.org/1998/Math/MathML", "annotation-xml" | "mi" | "mo" | "mn" | "ms" | "mtext") => None,
            ("http://www.w3.org/1998/Math/MathML", _) => Some(ns!(mathml)),
            ("http://www.w3.org/2000/svg", "foreignObject" | "desc" | "title") => Some(ns!(html)),
            ("http://www.w3.org/2000/svg", _) => Some(ns!(svg)),
            _ => Some(ns!(html)),
        }
    }
    // How many nodes are above `node`, out through the shadow trees and the template contents it is in.
    fn nesting(&self, node: NodeId) -> u32 {
        let out = |&id: &NodeId| self.parent_of(id).or_else(|| self.get(id).and_then(|n| n.host.or(n.template_host)));
        std::iter::successors(out(&node), out).count() as u32
    }
}

// Whether `n` is a `<?marker?>` or a `<?start?>`; and the `name` one has.
pub(crate) fn is_marker(n: &NodeData) -> bool {
    n.kind == NodeKind::ProcessingInstruction && matches!(&*n.local_name, "marker" | "start")
}
fn marker_name(n: &NodeData) -> Option<Vec<u16>> {
    let attributes = crate::character_data::pseudo_attributes(&n.data)?;
    attributes.into_iter().find(|(k, _)| k.iter().copied().eq("name".encode_utf16())).map(|(_, v)| v)
}

impl<'s> Build<'s> {
    // HTML "prepare content patching" for the template `t`, which the parser is to insert into `parent`: the place its
    // contents go instead, what was between the markers taken out. None, the template inserted as any is, for a customized
    // built-in one, and where its scope has no marker of its name or one that takes no patch.
    pub(crate) fn patch(&mut self, scope: &mut v8::PinScope<'s, '_>, t: &TemplateFor, parent: NodeId) -> Option<PatchPlace> {
        if self.customized(scope, t.element, parent) {
            return None;
        }
        let arena = realm(scope, self.cid);
        let template = arena.get(t.element)?;
        let (name, contents) = (template.plain_attr("for")?.to_string(), template.template_content?);
        let (start, end) = arena.find_markers(arena.patch_scope(parent, t.body), &name)?;
        let target = arena.parent_of(start)?;
        // (…a fragment's top-level nodes as good as in its context element)
        let fragment = self.node(0).filter(|&r| arena.get(r).is_some_and(|n| n.kind == NodeKind::Fragment));
        let top = fragment.is_some() && arena.parent_of(target) == fragment;
        let namespace = arena.patch_namespace(self.context.filter(|_| top).unwrap_or(target))?;
        let depth = arena.nesting(target);
        let next = |&id: &NodeId| arena.sibling(id, 1).filter(|&s| Some(s) != end);
        let replaced: Vec<NodeId> = if end == Some(start) { Vec::new() } else { std::iter::successors(next(&start), next).collect() };
        // (…held while the parser has use for them, wherever a script puts them)
        for node in [target, start].into_iter().chain(end) {
            self.held.extend(arena.get(node).and_then(|n| crate::node_handle::holding(&n.link)));
        }
        // (…with no connection steps to do it, the options its select has by now set up as each would be as it goes in)
        let select = arena.html_ancestor(target, "select", true).filter(|_| !self.live.as_ref().is_some_and(|l| l.browsing_context));
        if let Some(select) = select {
            crate::selected_content::finalize(arena, select, crate::selected_content::FINALIZE_PARSED);
        }
        self.redirections.redirect(contents, Location { parent: target, before: end });
        self.patches.push(Patch { handle: t.handle, contents, target, start, end });
        self.replace(scope, target, &replaced);
        Some(PatchPlace { template: t.handle, namespace, depth })
    }
    // Whether `template`, to go into `parent`, is a customized built-in element: its `is` value one its registry defines.
    fn customized(&self, scope: &mut v8::PinScope<'s, '_>, template: NodeId, parent: NodeId) -> bool {
        let is = realm(scope, self.cid).get(template).and_then(|n| n.is_value.as_deref().map(crate::ce_reactions::name_key));
        let Some(is) = is.filter(|is| crate::dom::dom(scope).arena.ce_reactions.defined_anywhere("template", Some(is))) else { return false };
        let parent = crate::dom::node_value(scope, Some(parent));
        crate::ce_reactions::definition_under(scope, self.cid, parent, "template", Some(&is)).is_some()
    }
    // What is between the markers removed — from a live document as any script removes it, by the bindings
    // (html-tree-builder.js `removeReplaced`): the steps of a frame among them run script.
    fn replace(&mut self, scope: &mut v8::PinScope<'s, '_>, parent: NodeId, nodes: &[NodeId]) {
        if self.live.is_none() {
            let arena = realm(scope, self.cid);
            arena.detach_all(nodes);
            arena.ask_for_reset(parent, nodes, Asking::Removed);
        } else if !nodes.is_empty() {
            let list = crate::dom::nodes_value(scope, self.cid, nodes);
            if !crate::dom::factory_threw(scope) {
                crate::dom::call_host_step(scope, "removeReplaced", &[list]);
            }
        }
    }
    // The element of `handle` popped off the stack of open elements: where it is a template that patched, its markers taken
    // out. (…as the input ends, too, where HTML's text leaves them: whatwg/html#13036, and Chrome and WebKit take them out)
    pub(crate) fn patched(&mut self, scope: &mut v8::PinScope<'s, '_>, handle: i32) {
        let Some(at) = self.patches.iter().position(|p| p.handle == handle) else { return };
        let patch = self.patches.remove(at);
        self.redirections.forget(patch.contents);
        for marker in std::iter::once(patch.start).chain(patch.end) {
            if realm(scope, self.cid).parent_of(marker).is_some() {
                self.take_out(scope, marker);
            }
        }
    }
    // `child` went into `parent` as a template on the stack of open elements patches, where the parser may have closed what
    // it is in before: an option settles its select's selectedness now, but a customizable one's in a page, which the
    // build pauses for (html_parse.rs `select_node`); and in the template's `target`, what any insertion into that does — a
    // media element's tracks, a picture's images and a fieldset's legend (`BUILT_PATCHED`, and what an option's select
    // shows), a script's text, which runs it before the parser goes on.
    pub(crate) fn patched_into(&mut self, scope: &mut v8::PinScope<'s, '_>, parent: NodeId, child: NodeId) {
        let arena = realm(scope, self.cid);
        let window = self.live.as_ref().is_some_and(|l| l.browsing_context);
        let option = arena.get(child).is_some_and(|n| n.is_html_named("option"));
        if option && !(window && crate::html_parse::select_node(arena, child, false)) {
            arena.ask_for_reset(parent, &[child], Asking::Inserted);
        }
        if self.live.is_none() {
            return;
        }
        if !self.patches.iter().any(|p| p.target == parent) {
            arena.track_parsed(parent, child);
        } else {
            arena.owe_images_of_change(parent, &[child], &[], None);
            if window && arena.get(parent).is_some_and(crate::attributes::is_script) {
                self.patched_script = Some(parent);
            }
            crate::text_tracks::children_inserted(scope, parent, &[child]);
        }
        if option || realm(scope, self.cid).get(parent).is_some_and(|n| n.is_html_named("picture") || n.is_html_named("fieldset")) {
            self.flag(child, BUILT_PATCHED);
        }
    }
}

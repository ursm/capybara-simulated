// The details element's name groups (HTML §4.11.1): a details element with a non-empty `name` shares a group with the
// other details elements of its tree that have the same one, of which at most one is open — the attribute change and
// insertion steps that keep it so ("ensure details exclusivity") are decided here (`detailsToClose`). The bindings remove
// the `open` attributes, whose change has steps of its own (the `toggle` task).
//
// …And its rendering (§15.5.5): a shadow tree of the browser's, a slot for its summary and one for the rest of its
// children, its `::details-content`. No tree of the page's shows either, so there is no shadow root here, as a customizable
// select has none (pickers.rs): the second slot is a generated box each details element is made with
// (`dom::DETAILS_CONTENT`), and the summary and that box are what the element has assigned to it, the rest what the box has.

use crate::dom::{nodes_value, realm, realm_id, NodeData, NodeId, NodeKind, RealmArena, DETAILS_CONTENT};
use crate::style::StyleEngine;

// An open details element with a name: one that may close another, or be closed by one.
fn open_named_details(n: &NodeData) -> bool {
    n.kind == NodeKind::Element && n.is_html_named("details") && n.plain_attr("open").is_some() && n.plain_attr("name").is_some_and(|v| !v.is_empty())
}

impl RealmArena {
    // The open details elements of `id`'s name group, `id` not among them, in tree order — none where it has no name.
    pub(crate) fn open_details_in_group(&self, id: NodeId) -> Vec<NodeId> {
        self.open_in_group_but(id, &[])
    }
    // …those `closed` (closed already by the steps that ask) left out too.
    fn open_in_group_but(&self, id: NodeId, closed: &[NodeId]) -> Vec<NodeId> {
        let Some(name) = self.get(id).and_then(|n| n.plain_attr_units("name")).filter(|v| !v.is_empty()) else { return Vec::new() };
        let mut out = Vec::new();
        let mut stack = vec![self.root_of(id)];
        while let Some(c) = stack.pop() {
            let Some(n) = self.get(c) else { continue };
            if c != id && open_named_details(n) && n.plain_attr_is("name", &name) && !closed.contains(&c) {
                out.push(c);
            }
            stack.extend(n.children.iter().rev().copied());
        }
        out
    }
    // HTML "ensure details exclusivity by closing the given element if needed", for each of `candidates` in turn: an open
    // details element closed where one of its group is still open — the ones closed before it counted closed.
    fn close_if_needed(&self, candidates: impl IntoIterator<Item = NodeId>, closed: &mut Vec<NodeId>) {
        for d in candidates {
            if self.get(d).is_some_and(open_named_details) && !self.open_in_group_but(d, closed).is_empty() {
                closed.push(d);
            }
        }
    }
    // The open details elements with a name among `root`'s shadow-including inclusive descendants, in shadow-including
    // tree order: those whose insertion steps may close them.
    pub(crate) fn open_named_details_in(&self, root: NodeId) -> Vec<NodeId> {
        self.shadow_including_elements(root, open_named_details)
    }

    // The box of what `details`, a details element, holds but its summary: its `::details-content`.
    pub(crate) fn details_content(&self, details: NodeId) -> Option<NodeId> {
        self.get(details)?.pseudo_box(DETAILS_CONTENT)
    }
    // Is `id` a details element with no summary child, whose summary is the one its UA shadow tree holds?
    pub(crate) fn lacks_summary(&self, id: NodeId) -> bool {
        self.get(id).is_some_and(|n| n.is_html_named("details") && !n.children.iter().any(|&c| self.get(c).is_some_and(|c| c.is_html_named("summary"))))
    }
    // …and is the viewport point (`x`, `y`) on that summary: in what its content box has beside its `::details-content`?
    pub(crate) fn on_missing_summary(&self, id: NodeId, [x, y]: [f64; 2]) -> bool {
        if !self.lacks_summary(id) {
            return false;
        }
        let holds = |[left, top, w, h]: [f64; 4]| x >= left && x < left + w && y >= top && y < top + h;
        let Some(b) = crate::geometry::rendered_box(self, id) else { return false };
        let [pt, pr, pb, pl, bt, br, bb, bl, ..] = crate::geometry::edges(self, id).unwrap_or([0.0; 12]);
        let inner = crate::scroll_into_view::inset(b, [pt + bt, pr + br, pb + bb, pl + bl]);
        holds(inner) && !self.details_content(id).and_then(|content| crate::geometry::rendered_box(self, content)).is_some_and(holds)
    }
    pub(crate) fn make_details_content(&mut self, details: NodeId) {
        self.link_generated(details, DETAILS_CONTENT);
        self.assign_details(details);
    }
    // The children of `parent`, where it is a details element, assigned to its two slots as they are now.
    pub(crate) fn assign_details(&mut self, parent: NodeId) {
        let Some((node, content)) = self.get(parent).and_then(|n| Some((n, n.pseudo_box(DETAILS_CONTENT)?))) else { return };
        let summary = node.children.iter().copied().find(|&c| self.get(c).is_some_and(|c| c.is_html_named("summary")));
        let rest: Vec<NodeId> = node.children.iter().copied().filter(|&c| Some(c) != summary && self.is_slottable(c)).collect();
        let own: Vec<NodeId> = summary.into_iter().chain([content]).collect();
        let (_, moved) = self.reassign(vec![(parent, own), (content, rest)]);
        // (…one that went from the one to the other, its styles with it: what came or left has none to lose)
        let styled: Vec<NodeId> = moved.into_iter().filter(|&n| self.existing_style_slot(n).is_some()).collect();
        self.details_moved.extend(styled);
    }
    // …as `child` came to be one of them: but for a summary that may be the first now, one more of the rest, before the next
    // of those.
    pub(crate) fn details_child_inserted(&mut self, parent: NodeId, child: NodeId) {
        let Some(content) = self.details_content(parent) else { return };
        let Some(node) = self.get(parent) else { return };
        let after = &node.children[self.child_index(child) + 1..];
        let has_summary = node.assigned.len() > 1;
        if self.get(child).is_some_and(|c| c.is_html_named("summary")) && !(has_summary && after.is_empty()) {
            self.assign_details(parent);
        } else if self.is_slottable(child) {
            let next = after.iter().copied().find(|&n| self.get(n).is_some_and(|n| n.assigned_slot == Some(content)));
            if let Some(content) = self.get_mut(content) {
                let at = next.and_then(|next| content.assigned.iter().position(|&n| n == next)).unwrap_or(content.assigned.len());
                content.assigned.insert(at, child);
            }
            if let Some(child) = self.get_mut(child) {
                child.assigned_slot = Some(content);
            }
        }
    }
    // …and as `run`, some of them, left.
    pub(crate) fn details_children_left(&mut self, parent: NodeId, run: &[NodeId]) {
        let Some(content) = self.details_content(parent) else { return };
        match *run {
            [child] if self.get(child).is_some_and(|c| c.assigned_slot == Some(content)) => {
                if let Some(content) = self.get_mut(content) {
                    // (…from both ends: a list is emptied from one or the other)
                    let last = content.assigned.len().wrapping_sub(1);
                    if let Some(at) = (0..content.assigned.len()).flat_map(|k| [k, last - k]).find(|&at| content.assigned[at] == child) {
                        content.assigned.remove(at);
                    }
                }
                if let Some(child) = self.get_mut(child) {
                    child.assigned_slot = None;
                }
            }
            _ => self.assign_details(parent),
        }
    }
    pub(crate) fn is_slottable(&self, id: NodeId) -> bool {
        self.get(id).is_some_and(|n| matches!(n.kind, NodeKind::Element | NodeKind::Text))
    }
    // The style engine told of the children that went from one slot to the other since it last was.
    pub(crate) fn tell_details_moved(&mut self, engine: &mut StyleEngine) {
        for node in std::mem::take(&mut self.details_moved) {
            engine.node_left(self, node);
            if let Some(slot) = self.get(node).and_then(|n| n.assigned_slot) {
                engine.slot_assignment_changed(self, slot);
            }
        }
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "detailsToClose", details_to_close);
}

// What `detailsToClose` is asked of: an element's `open` set (`OPENED`: "ensure details exclusivity by closing other
// elements if needed" — the rest of its group closed), its `name` set (`NAMED`: "…by closing the given element if
// needed"), or nodes inserted (`INSERTED`: the details element's insertion steps, for each open named one among their
// shadow-including inclusive descendants in tree order).
const OPENED: u32 = 0;
const NAMED: u32 = 1;
const INSERTED: u32 = 2;

// __dom.detailsToClose([node, …], how) -> the details elements whose `open` the steps `how` asks for remove, in the
// order they close (`OPENED`, `NAMED`, `INSERTED`), as `nodes_value` answers.
fn details_to_close(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let how = args.get(1).uint32_value(scope).unwrap_or(OPENED);
    let cid = realm_id(scope);
    // (…none to look for where the isolate has no details element: what every insertion asks first)
    if how == INSERTED && crate::dom::dom(scope).arena.details_elements == 0 {
        return rv.set(v8::Array::new(scope, 0).into());
    }
    let nodes: Vec<NodeId> = match v8::Local::<v8::Array>::try_from(args.get(0)) {
        Ok(list) => (0..list.length()).filter_map(|i| list.get_index(scope, i).and_then(|v| crate::node_handle::nid_of(scope, v))).collect(),
        Err(_) => Vec::new(),
    };
    let arena = realm(scope, cid);
    let mut closed = Vec::new();
    match how {
        OPENED => closed.extend(nodes.first().map_or_else(Vec::new, |&d| arena.open_details_in_group(d))),
        NAMED => arena.close_if_needed(nodes, &mut closed),
        INSERTED => {
            for node in nodes {
                let candidates = arena.open_named_details_in(node);
                arena.close_if_needed(candidates, &mut closed);
            }
        }
        _ => {}
    }
    rv.set(nodes_value(scope, cid, &closed));
}

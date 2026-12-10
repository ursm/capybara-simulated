// The details element's name groups (HTML §4.11.1): a details element with a non-empty `name` shares a group with the
// other details elements of its tree that have the same one, of which at most one is open — the attribute change and
// insertion steps that keep it so ("ensure details exclusivity") are decided here (`detailsToClose`). The bindings remove
// the `open` attributes, whose change has steps of its own (the `toggle` task).

use crate::dom::{nodes_value, realm, realm_id, NodeData, NodeId, NodeKind, RealmArena};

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
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    crate::dom::register(scope, ns, "detailsToClose", details_to_close, context_id);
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
    let cid = realm_id(scope, &args);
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

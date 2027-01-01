// A parse under a sanitizer's configuration (HTML "parser sanitizer configuration"): what the parser (html_parse.rs) makes
// of markup the configuration doesn't keep. The element is made all the same, as the parser's stack of open elements has
// it — with no attribute, of the inert document and the null registry, so that nothing comes of it — and is never
// inserted: one it removes holds what the parser puts into it, out of the page's tree; one it replaces with its children
// holds nothing, what would go into it going where it would have gone itself (the parser's insertion target redirection
// map: insertion_location.rs).

use rustc_hash::{FxHashMap, FxHashSet};

use crate::dom::NodeId;
use crate::insertion_location::{Location, Redirections};
use crate::sanitizer::Action;

// What a parse made and its configuration doesn't keep: nothing, of a parse that has none.
#[derive(Default)]
pub(crate) struct Unkept {
    actions: FxHashMap<NodeId, Action>,
    // Of a replaced one that has no place yet — the adoption agency gives an element its children before it inserts it —
    // what goes where it will go…
    waiting: FxHashMap<NodeId, Vec<NodeId>>,
    // …and the replaced ones whose place is the end of an element: as that place moves, theirs does.
    at_end: FxHashMap<NodeId, Vec<NodeId>>,
    // What is out of the page's tree for it: the ones removed and what is in them, whose steps (`Build::answer`) none runs
    // — until the adoption agency moves it out of there (`Build::insert`).
    pub(crate) inert: FxHashSet<NodeId>,
    // …the bindings' steps of those, kept for that by a parse that goes on.
    pub(crate) steps: Vec<(NodeId, Vec<String>, u32)>,
}

impl Unkept {
    pub(crate) fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }
    pub(crate) fn add(&mut self, node: NodeId, action: Action) {
        if action != Action::Keep {
            self.actions.insert(node, action);
        }
        if action == Action::Remove {
            self.inert.insert(node);
        }
    }
    pub(crate) fn action(&self, node: NodeId) -> Action {
        self.actions.get(&node).copied().unwrap_or(Action::Keep)
    }
    // `root`, a template's contents or a shadow root, out of the page's tree where its `owner` is.
    pub(crate) fn inherit(&mut self, root: NodeId, owner: NodeId) {
        if self.inert.contains(&owner) {
            self.inert.insert(root);
        }
    }
    // `child` put into `parent` before `before` (none: last): whether that has to wait for the place of `parent`, a
    // replaced one without any.
    pub(crate) fn waits(&mut self, parent: NodeId, child: NodeId, before: Option<NodeId>, map: &Redirections) -> bool {
        if before.is_none() && self.action(child) == Action::Replace {
            self.at_end.entry(parent).or_default().push(child);
        }
        let waits = self.action(parent) == Action::Replace && map.of(Location { parent, before }).is_none();
        if waits {
            self.waiting.entry(parent).or_default().push(child);
        }
        waits
    }
    // The replaced `node` in its place, and the replaced ones whose place is the end of it: what waited for that.
    pub(crate) fn place(&mut self, node: NodeId, to: Location, map: &mut Redirections) -> Vec<NodeId> {
        let mut placed = vec![node];
        while let Some(node) = placed.pop() {
            map.redirect(node, to);
            placed.extend(self.at_end.get(&node).into_iter().flatten());
        }
        self.waiting.remove(&node).unwrap_or_default()
    }
    // The children of `from` become those of `to` (the adoption agency's): the replaced ones at its end now at `to`'s.
    pub(crate) fn reparented(&mut self, from: NodeId, to: NodeId, map: &mut Redirections) {
        let Some(moved) = self.at_end.remove(&from) else { return };
        for &node in &moved {
            self.place(node, Location { parent: to, before: None }, map);
        }
        self.at_end.entry(to).or_default().extend(moved);
    }
}

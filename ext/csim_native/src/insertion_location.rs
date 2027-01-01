// Where the HTML parser inserts what it makes (HTML "Creating and inserting nodes"): an insertion location, and the
// parser's insertion target redirection map, by which what the tree builder puts under one node goes somewhere else —
// under a fragment parser's root `<html>`, where its stream inserts; under an element that is replaced with its children,
// where the element would have gone; under the contents of a `<template for>`, where the marker it names is
// (content_patching.rs). The builder (html_parse.rs `Build::location`) asks it of every insertion it makes.

use rustc_hash::FxHashMap;

use crate::dom::NodeId;

// An insertion location: the target parent, and the reference child it inserts before — none for the parent's end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Location {
    pub(crate) parent: NodeId,
    pub(crate) before: Option<NodeId>,
}

// The insertion target redirection map, its keys the nodes the tree builder inserts into. An entry holds neither its key
// nor where it leads: a node that has been collected since is one a `NodeId` names no more.
#[derive(Debug, Default)]
pub(crate) struct Redirections(FxHashMap<NodeId, Location>);

impl Redirections {
    pub(crate) fn redirect(&mut self, node: NodeId, to: Location) {
        self.0.insert(node, to);
    }
    // `node` taken from where it was: nothing goes there for it any more.
    pub(crate) fn forget(&mut self, node: NodeId) {
        self.0.remove(&node);
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    // Where the location `at` is redirected to, its reference child one it had as the entry was made; none where its parent
    // is no key. (An entry leads to a location adjusted already, so no chain of them is followed.)
    pub(crate) fn of(&self, at: Location) -> Option<Location> {
        self.0.get(&at.parent).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::{Location, Redirections};
    use crate::dom::NodeId;

    #[test]
    fn a_location_is_redirected_by_its_parent_alone() {
        let node = |idx| NodeId { idx, generation: 1 };
        let at = |parent, before: Option<u32>| Location { parent: node(parent), before: before.map(node) };
        let mut map = Redirections::default();
        assert_eq!(map.of(at(1, None)), None);
        map.redirect(node(1), at(2, Some(3)));
        assert_eq!(map.of(at(1, None)), Some(at(2, Some(3))));
        assert_eq!(map.of(at(2, Some(3))), None);
        // (…an entry made again takes the place of the one there was; a slot taken again by another node is no key)
        map.redirect(node(1), at(4, None));
        assert_eq!(map.of(at(1, None)), Some(at(4, None)));
        map.forget(node(1));
        assert_eq!(map.of(at(1, None)), None);
        map.redirect(node(1), at(4, None));
        assert_eq!(map.of(Location { parent: NodeId { idx: 1, generation: 2 }, before: None }), None);
    }
}

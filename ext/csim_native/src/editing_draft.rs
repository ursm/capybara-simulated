// The execCommand draft's algorithms that change the tree (w3c.github.io/editing/docs/execCommand), as the engine carries a
// script's command out in an editing host: a `Draft` is one command's — the active range it goes by, moved with every
// change the way a live range is and, where the draft has nodes MOVED, the way "move a node, preserving its descendants'
// boundary points" says; the document's two settings, and its state and value overrides; the changes it made, for the
// bindings to finish. What is common to the commands is here: nodes wrapped, split out of their parent, put where they
// may be, and the line breaks that leaves too many of; the inline formatting commands are editing_style.rs's, the block
// ones editing_blocks.rs's. What a node IS the draft's terms say (editing_terms.rs). Where Chrome and Firefox both do
// something else than the draft, these do as they do, and say so.
//
// A step answers None where a change could not be made — the page's own exception, or a tree its code left another one.

use crate::dom::{realm, NodeId, NodeKind};
use crate::editing_insert::Edit;
use crate::editing_terms::{Kept, Overrides, Point, Range, Style, Terms, RECORDED};

type Scope<'s, 'i> = v8::PinScope<'s, 'i>;

// What "wrap" takes along of what is beside its nodes: the white space and the `<br>` that ends their line, one of the two,
// each alone.
#[derive(Clone, Copy, PartialEq)]
enum Taken {
    Around,
    Blanks,
    LineEnd,
}

pub(crate) struct Draft<'s, 'a> {
    pub(crate) edit: Edit<'s, 'a>,
    // The active range's start and end, and any other points a command keeps through its changes.
    pub(crate) points: Vec<Point>,
    // The document's CSS styling flag, and its default single-line container name.
    pub(crate) css: bool,
    pub(crate) separator: &'static str,
    overrides: Overrides,
    kept: Kept,
    // The comments beside the nodes the command wrapped that went in with them (`wrap_nodes`).
    pub(crate) taken_in: Vec<NodeId>,
    // Whether a question was asked: the styles' states are looked at for the first (style.rs `states_held`).
    asked: bool,
}

// The values an inline command's nodes had, recorded before a change of the tree takes them from under the elements that
// gave them.
pub(crate) type Values = Vec<(NodeId, Style, Option<String>)>;

impl<'s, 'a> Draft<'s, 'a> {
    pub(crate) fn new(edit: Edit<'s, 'a>, (start, end): Range, settings: &crate::editing_terms::Settings) -> Self {
        Draft {
            edit,
            points: vec![start, end],
            css: settings.css,
            separator: settings.separator(),
            overrides: settings.overrides.clone(),
            kept: Kept::default(),
            taken_in: Vec::new(),
            asked: false,
        }
    }
    pub(crate) fn range(&self) -> Range {
        (self.points[0], self.points[1])
    }
    pub(crate) fn select(&mut self, (start, end): Range) {
        (self.points[0], self.points[1]) = (start, end);
    }
    pub(crate) fn collapse(&mut self, at: Point) {
        self.select((at, at));
    }
    // …at `at` after a change of the tree made elsewhere.
    pub(crate) fn moved_to(&mut self, at: Point) {
        self.collapse(at);
        self.changed();
    }
    // The state and value overrides, those of another selection forgotten.
    pub(crate) fn overrides(&mut self) -> &mut Overrides {
        let range = self.range();
        self.overrides.of(range)
    }
    // What `question` finds of the tree as it is now, its styles up to date — the type's default where there is no engine to
    // ask.
    pub(crate) fn ask<R: Default>(&mut self, scope: &mut Scope<'_, '_>, mut question: impl FnMut(&mut Terms<'_>) -> R) -> R {
        let mut kept = std::mem::take(&mut self.kept);
        let asked = std::mem::replace(&mut self.asked, true);
        let found = crate::rendered::with_engine_in(scope, self.edit.cid, |engine, arena, now| {
            engine.states_held = asked;
            let mut terms = Terms { engine, arena, now, kept: std::mem::take(&mut kept) };
            let found = question(&mut terms);
            kept = std::mem::take(&mut terms.kept);
            found
        });
        self.kept = kept;
        found.unwrap_or_default()
    }
    pub(crate) fn changed(&mut self) {
        self.kept = Kept::default();
    }
    pub(crate) fn parent(&self, scope: &mut Scope<'_, '_>, node: NodeId) -> Option<NodeId> {
        realm(scope, self.edit.cid).parent_of(node)
    }
    pub(crate) fn index(&self, scope: &mut Scope<'_, '_>, node: NodeId) -> u32 {
        realm(scope, self.edit.cid).child_index(node) as u32
    }
    pub(crate) fn sibling(&self, scope: &mut Scope<'_, '_>, node: NodeId, step: isize) -> Option<NodeId> {
        realm(scope, self.edit.cid).sibling(node, step)
    }
    pub(crate) fn children(&self, scope: &mut Scope<'_, '_>, node: NodeId) -> Vec<NodeId> {
        realm(scope, self.edit.cid).get(node).map_or_else(Vec::new, |n| n.children.to_vec())
    }
    pub(crate) fn length(&self, scope: &mut Scope<'_, '_>, node: NodeId) -> u32 {
        crate::range_contents::node_length(realm(scope, self.edit.cid), node)
    }
    pub(crate) fn is_text(&self, scope: &mut Scope<'_, '_>, node: NodeId) -> bool {
        realm(scope, self.edit.cid).get(node).is_some_and(|n| n.kind == NodeKind::Text)
    }
    pub(crate) fn is_html(&self, scope: &mut Scope<'_, '_>, node: NodeId, names: &[&str]) -> bool {
        crate::editing_insert::tag_in(realm(scope, self.edit.cid), node, names)
    }

    // ── changes ──────────────────────────────────────────────────────────────────────────────────────────────────────

    pub(crate) fn element(&mut self, scope: &mut Scope<'_, '_>, name: &str) -> NodeId {
        let host = self.edit.host;
        self.edit.element(scope, host, name)
    }
    // `node`, in no tree, put in `parent` at `index` (past its last child: at its end).
    pub(crate) fn insert(&mut self, scope: &mut Scope<'_, '_>, parent: NodeId, node: NodeId, index: u32) -> Option<()> {
        let before = realm(scope, self.edit.cid).get(parent)?.children.get(index as usize).copied();
        self.edit.insert(scope, parent, &[node], before)?;
        for point in self.points.iter_mut().filter(|p| p.0 == parent && p.1 > index) {
            point.1 += 1;
        }
        self.changed();
        Some(())
    }
    pub(crate) fn insert_before(&mut self, scope: &mut Scope<'_, '_>, node: NodeId, reference: NodeId) -> Option<()> {
        let (parent, index) = (self.parent(scope, reference)?, self.index(scope, reference));
        self.insert(scope, parent, node, index)
    }
    pub(crate) fn insert_after(&mut self, scope: &mut Scope<'_, '_>, node: NodeId, reference: NodeId) -> Option<()> {
        let (parent, index) = (self.parent(scope, reference)?, self.index(scope, reference));
        self.insert(scope, parent, node, index + 1)
    }
    pub(crate) fn append(&mut self, scope: &mut Scope<'_, '_>, parent: NodeId, node: NodeId) -> Option<()> {
        self.insert(scope, parent, node, u32::MAX)
    }
    pub(crate) fn remove(&mut self, scope: &mut Scope<'_, '_>, node: NodeId) -> Option<()> {
        let (parent, index) = (self.parent(scope, node)?, self.index(scope, node));
        let arena = realm(scope, self.edit.cid);
        for point in &mut self.points {
            if arena.is_inclusive_ancestor(node, point.0) {
                *point = (parent, index);
            } else if point.0 == parent && point.1 > index {
                point.1 -= 1;
            }
        }
        self.edit.remove(scope, node)?;
        self.changed();
        Some(())
    }
    // "To move a node to a new location, preserving ranges, remove the node from its original parent (if any), then insert
    // it in the new location. In doing so, follow these rules instead of those defined by the insert and remove
    // algorithms": a point beside the node goes with it, one inside it stays there. (`index`, as the new parent is before.)
    pub(crate) fn move_to(&mut self, scope: &mut Scope<'_, '_>, node: NodeId, parent: NodeId, index: u32) -> Option<()> {
        let (old_parent, old_index) = (self.parent(scope, node)?, self.index(scope, node));
        let arena = realm(scope, self.edit.cid);
        let children = &arena.get(parent)?.children;
        let index = index.min(children.len() as u32);
        let mut before = children.get(index as usize).copied();
        if before == Some(node) {
            before = children.get(index as usize + 1).copied();
        }
        for point in &mut self.points {
            if point.0 == parent && point.1 > index {
                point.1 += 1;
            }
            if point.0 == old_parent && (point.1 == old_index || point.1 == old_index + 1) {
                *point = (parent, point.1 - old_index + index);
            }
            if point.0 == old_parent && point.1 > old_index + 1 {
                point.1 -= 1;
            }
        }
        self.edit.remove(scope, node)?;
        self.edit.insert(scope, parent, &[node], before)?;
        self.changed();
        Some(())
    }
    // `node` put right beside `other` on the side `step`, no point beside it going with it, and those of `other` staying.
    pub(crate) fn put_beside(&mut self, scope: &mut Scope<'_, '_>, node: NodeId, other: NodeId, step: isize) -> Option<()> {
        self.remove(scope, node)?;
        if step > 0 {
            return self.insert_after(scope, node, other);
        }
        let start = (self.parent(scope, other)?, self.index(scope, other));
        self.insert_before(scope, node, other)?;
        for point in self.points.iter_mut().filter(|p| **p == start) {
            point.1 += 1;
        }
        Some(())
    }
    pub(crate) fn move_to_end(&mut self, scope: &mut Scope<'_, '_>, node: NodeId, parent: NodeId) -> Option<()> {
        self.move_to(scope, node, parent, u32::MAX)
    }
    // Every child of `node` moved to where it is, and it removed.
    pub(crate) fn unwrap(&mut self, scope: &mut Scope<'_, '_>, node: NodeId) -> Option<Vec<NodeId>> {
        let parent = self.parent(scope, node)?;
        let children = self.children(scope, node);
        for &child in &children {
            let index = self.index(scope, node);
            self.move_to(scope, child, parent, index)?;
        }
        self.remove(scope, node)?;
        Some(children)
    }
    // DOM "split" of the text `node` at `offset`: the new node after it.
    pub(crate) fn split_text(&mut self, scope: &mut Scope<'_, '_>, node: NodeId, offset: u32) -> Option<NodeId> {
        let (parent, index) = (self.parent(scope, node)?, self.index(scope, node));
        let (_, new) = self.edit.split_at(scope, (node, offset))?;
        let new = new?;
        for point in &mut self.points {
            if point.0 == node && point.1 > offset {
                *point = (new, point.1 - offset);
            } else if point.0 == parent && point.1 > index {
                point.1 += 1;
            }
        }
        self.changed();
        Some(new)
    }
    // The attribute under `key` of `node` set, or removed.
    pub(crate) fn set_attribute(&mut self, scope: &mut Scope<'_, '_>, node: NodeId, key: &str, value: Option<&[u16]>) {
        self.edit.set_attribute(scope, node, key, value);
        self.changed();
    }
    pub(crate) fn set_text_attribute(&mut self, scope: &mut Scope<'_, '_>, node: NodeId, key: &str, value: &str) {
        let units: Vec<u16> = value.encode_utf16().collect();
        self.set_attribute(scope, node, key, Some(&units));
    }
    pub(crate) fn set_style(&mut self, scope: &mut Scope<'_, '_>, node: NodeId, name: &str, value: Option<&str>) {
        self.edit.set_style(scope, node, name, value);
        self.changed();
    }
    // Every attribute of `from` copied to `to`, an element in no tree.
    pub(crate) fn copy_attributes(&mut self, scope: &mut Scope<'_, '_>, from: NodeId, to: NodeId) {
        for (key, value, record) in crate::attributes::all_of(realm(scope, self.edit.cid), from) {
            self.edit.written.extend(crate::attributes::write(scope, self.edit.cid, self.edit.caller, to, &key, Some(&value), record));
        }
    }
    // "To set the tag name of an element element to new name": an element of that name in its place, its attributes and its
    // children the element's.
    pub(crate) fn set_tag_name(&mut self, scope: &mut Scope<'_, '_>, element: NodeId, name: &str) -> Option<NodeId> {
        if self.is_html(scope, element, &[name]) || self.parent(scope, element).is_none() {
            return Some(element);
        }
        let replacement = self.element(scope, name);
        self.insert_before(scope, replacement, element)?;
        self.copy_attributes(scope, element, replacement);
        for child in self.children(scope, element) {
            self.move_to_end(scope, child, replacement)?;
        }
        self.remove(scope, element)?;
        Some(replacement)
    }

    // ── line breaks with no effect ───────────────────────────────────────────────────────────────────────────────────

    // "To remove extraneous line breaks before a node node, …"
    pub(crate) fn remove_extraneous_before(&mut self, scope: &mut Scope<'_, '_>, node: NodeId) -> Option<()> {
        let found = self.ask(scope, |t| {
            let mut at = t.arena.sibling(node, -1)?;
            while let Some(&last) = t.children(at).last() {
                at = last;
            }
            let parent = t.arena.parent_of(node);
            while !t.is_visible(at) && !t.is_extraneous_line_break(at) && Some(at) != parent {
                at = t.previous(at)?;
            }
            (t.is_editable(at) && t.is_extraneous_line_break(at)).then_some(at)
        });
        found.map_or(Some(()), |br| self.remove(scope, br))
    }
    // "To remove extraneous line breaks at the end of a node node, …"
    pub(crate) fn remove_extraneous_at_end(&mut self, scope: &mut Scope<'_, '_>, node: NodeId) -> Option<()> {
        let found = self.ask(scope, |t| {
            let mut at = node;
            while let Some(&last) = t.children(at).last() {
                at = last;
            }
            while !t.is_visible(at) && !t.is_extraneous_line_break(at) && at != node {
                at = t.previous(at)?;
            }
            if !t.is_editable(at) || !t.is_extraneous_line_break(at) {
                return None;
            }
            while let Some(parent) = t.arena.parent_of(at).filter(|&p| t.is_editable(p)) {
                if t.is_visible(parent) {
                    break;
                }
                at = parent;
            }
            Some(at)
        });
        found.map_or(Some(()), |br| self.remove(scope, br))
    }

    // ── wrapping, splitting ──────────────────────────────────────────────────────────────────────────────────────────

    // "To wrap a list node list of consecutive sibling nodes, …": into the sibling beside them that `criteria` takes, or the
    // element `instructions` make (none: nothing is wrapped). What holds them now.
    pub(crate) fn wrap(
        &mut self,
        scope: &mut Scope<'_, '_>,
        nodes: &[NodeId],
        criteria: impl Fn(&mut Terms<'_>, NodeId) -> bool,
        instructions: impl FnOnce(&mut Self, &mut Scope<'_, '_>) -> Option<Option<NodeId>>,
    ) -> Option<Option<NodeId>> {
        self.wrap_nodes(scope, nodes, Taken::Around, criteria, instructions)
    }
    // …in an element `instructions` makes, the white space beside them left where it is (Chrome, Firefox: a quotation an
    // indentation makes; the draft takes it along).
    pub(crate) fn wrap_alone(&mut self, scope: &mut Scope<'_, '_>, nodes: &[NodeId], instructions: impl FnOnce(&mut Self, &mut Scope<'_, '_>) -> NodeId) -> Option<Option<NodeId>> {
        self.wrap_nodes(scope, nodes, Taken::LineEnd, |_, _| false, |d, scope| Some(Some(instructions(d, scope))))
    }
    // …a node of a line, into the inline sibling beside it alone, the `<br>` that ends the line left where it is:
    // `<b>a</b>[b]<br>c`, bold, is `<b>ab</b><br>c` (Chrome, Firefox; the draft takes the `<br>` along).
    pub(crate) fn wrap_beside(&mut self, scope: &mut Scope<'_, '_>, node: NodeId, criteria: impl Fn(&mut Terms<'_>, NodeId) -> bool) -> Option<Option<NodeId>> {
        self.wrap_nodes(scope, &[node], Taken::Blanks, criteria, |_, _| Some(None))
    }
    fn wrap_nodes(
        &mut self,
        scope: &mut Scope<'_, '_>,
        nodes: &[NodeId],
        taken: Taken,
        criteria: impl Fn(&mut Terms<'_>, NodeId) -> bool,
        instructions: impl FnOnce(&mut Self, &mut Scope<'_, '_>) -> Option<Option<NodeId>>,
    ) -> Option<Option<NodeId>> {
        // (…without those a step before it took away, a line break it made one of no effect)
        let nodes: Vec<NodeId> = nodes.iter().copied().filter(|&n| self.parent(scope, n).is_some()).collect();
        let (nodes, comments, beside, spaced) = self.ask(scope, |t| {
            // "If every member of node list is invisible, and none is a br, return null and abort these steps."
            let mut nodes = std::collections::VecDeque::from(nodes.clone());
            if nodes.iter().all(|&n| !t.is_visible(n) && !t.is_html(n, &["br"])) {
                return (Vec::new(), Vec::new(), None, false);
            }
            let last = nodes[nodes.len() - 1];
            if let Some(br) = t.arena.sibling(last, 1).filter(|&n| t.is_html(n, &["br"])) {
                if taken != Taken::Blanks && t.is_inline(last) && !t.is_html(last, &["br"]) {
                    nodes.push_back(br);
                }
            }
            // (…the white space round the items of a list left where it is, and that between blocks: Chrome, Firefox)
            let listed = t.parent_is_html(last, &crate::editing_blocks::LISTS);
            let left = listed || taken == Taken::LineEnd;
            let own = nodes.clone();
            while let Some(before) = t.arena.sibling(nodes[0], -1).filter(|&n| !left && !t.is_visible(n) && !t.is_html(n, &["br"]) && !t.is_space_by_block(n, -1)) {
                nodes.push_front(before);
            }
            while let Some(after) = t.arena.sibling(nodes[nodes.len() - 1], 1).filter(|&n| !left && !t.is_visible(n) && (taken == Taken::Around || !t.is_html(n, &["br"])) && !t.is_space_by_block(n, 1)) {
                nodes.push_back(after);
            }
            let comments: Vec<NodeId> = nodes.iter().copied().filter(|n| t.is_comment(*n) && !own.contains(n)).collect();
            let ends = [(nodes[0], -1), (nodes[nodes.len() - 1], 1)];
            let mut beside = None;
            for (end, step) in ends {
                let past = if listed || !left { t.past_blanks(end, step) } else { t.arena.sibling(end, step).into_iter().collect() };
                beside = past.last().copied().filter(|&s| t.is_editable(s) && criteria(t, s));
                if beside.is_some() {
                    // (…what is between goes with them, but in a list, or into a block that would show it)
                    let stays = listed || !beside.is_some_and(|n| t.hides_blanks(n));
                    for &space in past[..past.len() - 1].iter().filter(|_| !stays) {
                        if step < 0 { nodes.push_front(space) } else { nodes.push_back(space) }
                    }
                    break;
                }
            }
            (nodes.into(), comments, beside, !left)
        });
        if nodes.is_empty() {
            return Some(None);
        }
        self.taken_in.extend(comments);
        let holder = match beside {
            Some(sibling) => sibling,
            None => match instructions(self, scope)? {
                Some(made) => made,
                None => return Some(None),
            },
        };
        let original = self.parent(scope, nodes[0])?;
        if self.parent(scope, holder).is_none() {
            let index = self.index(scope, nodes[0]);
            self.insert(scope, original, holder, index)?;
            // "If any range has a boundary point with node equal to the parent of new parent and offset equal to the index
            // of new parent, add one to that boundary point's offset."
            for point in self.points.iter_mut().filter(|p| **p == (original, index)) {
                point.1 += 1;
            }
        }
        let before = realm(scope, self.edit.cid);
        let holder_first = crate::ranges::compare_points(before, (holder, 0), (nodes[0], 0)) == Some(std::cmp::Ordering::Less);
        // (…a line of the parent's and one of theirs run together kept apart by a `br`)
        let apart = self.ask(scope, |t| {
            if !t.is_block(holder) {
                return false;
            }
            let held = t.arena.get(holder).map_or(&[][..], |n| &n.children[..]);
            let (theirs, ours, end) = if holder_first {
                (held.iter().rev().copied().find(|&n| t.is_visible(n)), nodes.iter().copied().find(|&n| t.is_visible(n)), held.last().copied())
            } else {
                (held.iter().copied().find(|&n| t.is_visible(n)), nodes.iter().rev().copied().find(|&n| t.is_visible(n)), nodes.last().copied())
            };
            theirs.is_some_and(|n| t.is_inline(n)) && ours.is_some_and(|n| t.is_inline(n)) && !end.is_some_and(|n| t.is_html(n, &["br"]))
        });
        if apart {
            let br = self.element(scope, "br");
            self.insert(scope, holder, br, if holder_first { u32::MAX } else { 0 })?;
        }
        if holder_first {
            for &node in &nodes {
                self.move_to_end(scope, node, holder)?;
            }
        } else {
            for &node in nodes.iter().rev() {
                self.move_to(scope, node, holder, 0)?;
            }
        }
        if self.ask(scope, |t| t.is_editable(original) && t.children(original).is_empty()) {
            self.remove(scope, original)?;
        }
        // (…and the sibling after it that `criteria` takes too joined to it, with the white space between)
        let after = self.ask(scope, |t| {
            let past = if spaced { t.past_blanks(holder, 1) } else { t.arena.sibling(holder, 1).into_iter().collect() };
            let (&next, between) = past.split_last().filter(|&(&n, _)| t.is_editable(n) && criteria(t, n))?;
            let hides = t.hides_blanks(holder);
            Some((next, if hides { between.to_vec() } else { Vec::new() }))
        });
        if let Some((next, between)) = after {
            let apart = self.ask(scope, |t| {
                let (last, first) = (t.children(holder).last().copied(), t.children(next).first().copied());
                t.is_block(holder)
                    && last.is_some_and(|n| t.is_inline(n) && !t.is_html(n, &["br"]))
                    && first.is_some_and(|n| t.is_inline(n))
            });
            if apart {
                let br = self.element(scope, "br");
                self.append(scope, holder, br)?;
            }
            for child in between.into_iter().chain(self.children(scope, next)) {
                self.move_to_end(scope, child, holder)?;
            }
            self.remove(scope, next)?;
        }
        // (…the `<br>` that ended the line before it kept: Chrome, Firefox — and the one of a line an inline element is put
        // round: `<b>a<br></b>`, Firefox; `<b>a</b><br>`, Chrome)
        if self.ask(scope, |t| t.is_block(holder)) {
            self.remove_extraneous_at_end(scope, holder)?;
        }
        Some(Some(holder))
    }
    // …into a new element of the name `name`.
    pub(crate) fn wrap_in(&mut self, scope: &mut Scope<'_, '_>, nodes: &[NodeId], name: &str) -> Option<Option<NodeId>> {
        self.wrap(scope, nodes, |_, _| false, |d, scope| Some(Some(d.element(scope, name))))
    }

    // "To split the parent of a list node list of consecutive sibling nodes, …": the nodes out of it, into its own parent,
    // what came before them in a copy of it and what came after them staying in it — it gone where that leaves nothing —
    // each line's end kept.
    pub(crate) fn split_parent(&mut self, scope: &mut Scope<'_, '_>, nodes: &[NodeId]) -> Option<()> {
        self.split_out(scope, nodes, false)
    }
    // …the `<br>` that ends the last of their lines staying, before a block though it is, or last of all (Chrome, Firefox as
    // they outdent).
    pub(crate) fn split_lines_out(&mut self, scope: &mut Scope<'_, '_>, nodes: &[NodeId]) -> Option<()> {
        self.split_out(scope, nodes, true)
    }
    fn split_out(&mut self, scope: &mut Scope<'_, '_>, nodes: &[NodeId], keeps_break: bool) -> Option<()> {
        let (&first, &last) = (nodes.first()?, nodes.last()?);
        let Some(original) = self.parent(scope, first) else { return Some(()) };
        let Some(outer) = self.parent(scope, original).filter(|_| self.ask(scope, |t| t.is_editable(original))) else { return Some(()) };
        let children = self.children(scope, original);
        let (starts, ends) = (children.first() == Some(&first), children.last() == Some(&last));
        if starts {
            self.remove_extraneous_before(scope, original)?;
        }
        let follows = starts && self.ask(scope, |t| t.follows_line_break(original));
        let precedes = ends && self.ask(scope, |t| t.precedes_line_break(original));
        if !starts && ends {
            for &node in nodes.iter().rev() {
                let index = self.index(scope, original) + 1;
                self.move_to(scope, node, outer, index)?;
            }
            self.break_after(scope, last, precedes)?;
            return self.remove_extraneous_at_end(scope, original);
        }
        if !starts {
            self.part(scope, original, first)?;
        }
        for &node in nodes {
            let index = self.index(scope, original);
            self.move_to(scope, node, outer, index)?;
        }
        if follows && !self.ask(scope, |t| t.follows_line_break(first)) {
            let br = self.element(scope, "br");
            self.insert_before(scope, br, first)?;
        }
        let spent = self.ask(scope, |t| {
            let br = t.children(original).first().copied().filter(|&c| t.is_html(c, &["br"]))?;
            (t.is_inline(last) && !t.is_html(last, &["br"]) && t.is_block(original)).then_some(br)
        });
        if let Some(br) = spent {
            self.remove(scope, br)?;
        }
        if self.children(scope, original).is_empty() {
            self.remove(scope, original)?;
            self.break_after(scope, last, precedes)?;
        } else if !keeps_break {
            self.remove_extraneous_before(scope, original)?;
        }
        if !keeps_break && self.sibling(scope, last, 1).is_none() {
            if let Some(parent) = self.parent(scope, last) {
                self.remove_extraneous_at_end(scope, parent)?;
            }
        }
        Some(())
    }
    // The children of `element` before `child` moved to a copy of it, before it.
    pub(crate) fn part(&mut self, scope: &mut Scope<'_, '_>, element: NodeId, child: NodeId) -> Option<()> {
        let clone = self.edit.copy(scope, element)?;
        self.set_attribute(scope, element, "id", None);
        self.insert_before(scope, clone, element)?;
        for before in self.children(scope, element).into_iter().take_while(|&c| c != child) {
            self.move_to_end(scope, before, clone)?;
        }
        Some(())
    }
    // `element` split round its children `first` to `last`: the part of it that has those alone.
    pub(crate) fn isolate(&mut self, scope: &mut Scope<'_, '_>, element: NodeId, first: NodeId, last: NodeId) -> Option<NodeId> {
        if self.sibling(scope, first, -1).is_some() {
            self.part(scope, element, first)?;
        }
        match self.sibling(scope, last, 1) {
            Some(next) => {
                self.part(scope, element, next)?;
                self.sibling(scope, element, -1)
            }
            None => Some(element),
        }
    }
    // (…none after a comment that no line comes before)
    fn break_after(&mut self, scope: &mut Scope<'_, '_>, node: NodeId, precedes: bool) -> Option<()> {
        if precedes && !self.ask(scope, |t| t.precedes_line_break(node) || t.is_comment(node) && t.follows_line_break(node)) {
            let br = self.element(scope, "br");
            self.insert_after(scope, br, node)?;
        }
        Some(())
    }
    // "To remove a node node while preserving its descendants, split the parent of node's children if it has any. If it has
    // no children, instead remove it from its parent."
    pub(crate) fn remove_preserving_descendants(&mut self, scope: &mut Scope<'_, '_>, node: NodeId) -> Option<()> {
        let children = self.children(scope, node);
        if children.is_empty() { self.remove(scope, node) } else { self.split_parent(scope, &children) }
    }

    // "To fix disallowed ancestors of node, …": it, made of another name or wrapped where no ancestor of its may hold it,
    // and split out of those that may not, up to one that may. What `node` is now.
    pub(crate) fn fix_disallowed_ancestors(&mut self, scope: &mut Scope<'_, '_>, node: NodeId) -> Option<NodeId> {
        let values = self.record_values(scope, &[node]);
        let node = self.split_out_of_ancestors(scope, node)?;
        self.restore_values(scope, &values)?;
        Some(node)
    }
    // …without the values it had of them.
    pub(crate) fn split_out_of_ancestors(&mut self, scope: &mut Scope<'_, '_>, node: NodeId) -> Option<NodeId> {
        if !self.ask(scope, |t| t.is_editable(node)) {
            return Some(node);
        }
        if self.has_no_place(scope, node) {
            if self.is_html(scope, node, &["dd", "dt"]) {
                let plain_dl = |t: &mut Terms<'_>, n: NodeId| t.is_html(n, &["dl"]) && t.arena.get(n).is_some_and(|n| n.attributes.is_empty());
                self.wrap(scope, &[node], plain_dl, |d, scope| Some(Some(d.element(scope, "dl"))))?;
                return Some(node);
            }
            let block = self.ask(scope, |t| t.is_prohibited(node) && t.host_of(node).is_some_and(|host| t.allows(host, "p")));
            if !block {
                return Some(node);
            }
            let node = self.set_tag_name(scope, node, self.separator)?;
            // (…which may be where one of the new name may, and no more may not than before: once)
            if !self.has_no_place(scope, node) {
                self.fix_disallowed_ancestors(scope, node)?;
            }
            for child in self.children(scope, node) {
                if self.ask(scope, |t| t.is_prohibited(child)) {
                    let values = self.record_values(scope, &[child]);
                    self.split_parent(scope, &[child])?;
                    self.restore_values(scope, &values)?;
                }
            }
            return Some(node);
        }
        while self.ask(scope, |t| t.arena.parent_of(node).is_some_and(|p| t.is_editable(p) && !t.allowed(node, p))) {
            self.split_parent(scope, &[node])?;
        }
        Some(node)
    }
    // Whether `node` is not an allowed child of any of its ancestors in its editing host.
    pub(crate) fn has_no_place(&mut self, scope: &mut Scope<'_, '_>, node: NodeId) -> bool {
        self.ask(scope, |t| !t.ancestors(node).take_while(|&a| t.in_same_host(node, a)).any(|a| t.allowed(node, a)))
    }

    // ── values recorded, restored ────────────────────────────────────────────────────────────────────────────────────

    // "To record the values of a list of nodes node list, return a list of (node, command, specified command value)
    // triples".
    pub(crate) fn record_values(&mut self, scope: &mut Scope<'_, '_>, nodes: &[NodeId]) -> Values {
        self.ask(scope, |t| {
            nodes.iter().flat_map(|&node| RECORDED.map(|style| (node, style))).map(|(node, style)| (node, style, t.nearest_specified(node, style).map(|(_, v)| v))).collect()
        })
    }
    // "To restore the values specified by a list values returned by the record the values algorithm, …"
    pub(crate) fn restore_values(&mut self, scope: &mut Scope<'_, '_>, values: &Values) -> Option<()> {
        for (node, style, value) in values {
            let (node, style, value) = (*node, *style, value.as_deref());
            let now = self.ask(scope, |t| t.nearest_specified(node, style).map(|(_, v)| v));
            match (value, now) {
                (None, Some(_)) => self.push_down_values(scope, node, style, None)?,
                (Some(_), now) if !self.ask(scope, |t| t.equivalent(style, now.as_deref(), value)) => self.force_value(scope, node, style, value)?,
                _ => {}
            }
        }
        Some(())
    }
}

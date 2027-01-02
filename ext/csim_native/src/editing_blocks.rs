// The execCommand draft's block formatting commands (§ "Block formatting command definitions"), each over the
// block-extended selection: lists made, changed and undone (`toggle_lists`), blocks indented and outdented, aligned
// (`justify`) and given another name (`format_block`); and a horizontal rule, an image, and a fragment inserted.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::dom::{realm, NodeId, NodeKind, RealmArena};
use crate::editing_draft::Draft;
use crate::editing_terms::{Point, Range, Terms};

type Scope<'s, 'i> = v8::PinScope<'s, 'i>;

pub(crate) const LISTS: [&str; 2] = ["ol", "ul"];
// The blocks an alignment is put on, rather than round.
const ALIGNED: [&str; 10] = ["center", "div", "h1", "h2", "h3", "h4", "h5", "h6", "p", "table"];
// "A formattable block name": those `formatBlock` takes.
// (…the sections and `blockquote` too, where the draft has the blocks of a single line alone: Chrome, Firefox and its tests)
pub(crate) const FORMATTABLE_BLOCKS: [&str; 21] = [
    "address", "article", "aside", "blockquote", "dd", "div", "dt", "footer", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hgroup", "main", "nav", "p", "pre",
    "section",
];

impl Draft<'_, '_> {
    // The nodes at the front of `nodes` that follow one another as siblings, taken off it: the first, and each `more` takes
    // of the last and the next, with the comments between the two.
    fn run(&mut self, scope: &mut Scope<'_, '_>, nodes: &mut VecDeque<NodeId>, mut more: impl FnMut(&mut Self, &mut Scope<'_, '_>, NodeId, NodeId) -> bool) -> Vec<NodeId> {
        let mut taken: Vec<NodeId> = nodes.pop_front().into_iter().collect();
        while let (Some(&next), Some(&last)) = (nodes.front(), taken.last()) {
            let comments = self.ask(scope, |t| {
                let past: Vec<NodeId> = std::iter::successors(t.arena.sibling(last, 1), |&n| t.arena.sibling(n, 1).filter(|_| n != next && t.is_comment(n))).collect();
                past.split_last().filter(|&(&n, _)| n == next).map(|(_, comments)| comments.to_vec())
            });
            let Some(comments) = comments.filter(|_| more(self, scope, last, next)) else { break };
            nodes.pop_front();
            taken.extend(comments);
            taken.push(next);
        }
        taken
    }
    // …of one line: inline content up to a `<br>`; or a block.
    fn line(&mut self, scope: &mut Scope<'_, '_>, nodes: &mut VecDeque<NodeId>) -> Vec<NodeId> {
        self.run(scope, nodes, |d, scope, last, next| !d.is_html(scope, last, &["br"]) && d.ask(scope, |t| t.is_inline(last) && t.is_inline(next)))
    }
    // The selection made one a block command, which makes elements of the name `made`, can go by: a caret beside its
    // element's first or last block on the line it shows on, in an empty block on the line of a `<br>` put there (Chrome,
    // Firefox); and an inline element its lines take part of, and more than it, split where they start or end —
    // `<b>a<br>b[]</b>c`, whose line is `b` and `c`, two of them.
    pub(crate) fn onto_lines(&mut self, scope: &mut Scope<'_, '_>, made: Option<&str>) -> Option<()> {
        self.leave_empty_text(scope)?;
        let (at, end) = self.range();
        if at == end {
            let line = self.ask(scope, |t| Some(t.on_line(at)))?;
            self.collapse(line);
            let host = self.edit.host;
            if made.is_some_and(|made| self.ask(scope, |t| t.is_block(line.0) && t.children(line.0).is_empty() && (line.0 != host || t.allows(host, made)))) {
                let br = self.element(scope, "br");
                self.append(scope, line.0, br)?;
            }
        }
        for ending in [false, true] {
            let range = self.range();
            let parted = self.ask(scope, |t| {
                let (start, end) = t.block_extend(range);
                let (at, other) = if ending { (end, start) } else { (start, end) };
                let mut parted = Vec::new();
                let (mut holder, mut child) = (at.0, t.child(at)?);
                while t.is_inline(holder) && t.is_editable(holder) && !crate::editing::within(t.arena, holder, other.0) {
                    parted.push((holder, child));
                    (holder, child) = (t.arena.parent_of(holder)?, holder);
                }
                // (…those with more of the lines beside them)
                parted.last().copied().filter(|&(holder, _)| !t.is_at_edge(holder, other, !ending)).map(|_| parted)
            });
            for (element, child) in parted.into_iter().flatten() {
                self.part(scope, element, child)?;
                // (…the `<br>` that ends the line before out of the part that has it, where it ends that line for what
                // follows)
                let br = self.sibling(scope, element, -1).and_then(|part| self.children(scope, part).last().copied()).filter(|&n| self.is_html(scope, n, &["br"]));
                if let Some(br) = br {
                    let (parent, index) = (self.parent(scope, element)?, self.index(scope, element));
                    self.move_to(scope, br, parent, index)?;
                }
            }
        }
        Some(())
    }
    // The place in a text with no characters, which holds nothing, made the one it is at, and the text gone (Chrome,
    // Firefox).
    fn leave_empty_text(&mut self, scope: &mut Scope<'_, '_>) -> Option<()> {
        let ((at, _), end) = self.range();
        if end.0 != at || !self.is_text(scope, at) || self.length(scope, at) != 0 {
            return Some(());
        }
        let place = (self.parent(scope, at)?, self.index(scope, at));
        self.remove(scope, at)?;
        self.collapse(place);
        Some(())
    }
    // The nodes contained in the block-extended selection that `keep` keeps — outermost: no descendant of one.
    fn blocks(&mut self, scope: &mut Scope<'_, '_>, keep: impl Fn(&mut Terms<'_>, NodeId) -> bool) -> Vec<NodeId> {
        let (range, host) = (self.range(), self.edit.host);
        self.ask(scope, |t| {
            let extended = t.block_extend(range);
            t.blocks_in(extended, host, &keep)
        })
    }

    // ── lists ────────────────────────────────────────────────────────────────────────────────────────────────────────

    // "To normalize sublists in a node item, …": a list an `li` holds put after it, what followed it there in an `li` of its
    // own.
    fn normalize_sublists(&mut self, scope: &mut Scope<'_, '_>, item: NodeId) -> Option<()> {
        let applies = self.ask(scope, |t| t.is_html(item, &["li"]) && t.is_editable(item) && t.arena.parent_of(item).is_some_and(|p| t.is_editable(p)));
        if !applies {
            return Some(());
        }
        // (…a selection that ends after the item's last list, with nothing shown after it there, ending in that one's last item,
        // where it still holds it; and one that starts at the item's end, and takes more than the line's end, still starting
        // after that list)
        let (start, end) = self.range();
        let inside = self.ask(scope, |t| t.end_of_last_item(end).filter(|_| end.0 == item));
        let arena = realm(scope, self.edit.cid);
        if let Some(inside) = inside.filter(|&inside| crate::ranges::compare_points(arena, start, inside) == Some(std::cmp::Ordering::Less)) {
            self.points[1] = inside;
        }
        let starts_after = start == (item, crate::range_contents::node_length(arena, item))
            && !crate::editing_delete::starts(arena, crate::editing::block_of(arena, end.0, self.edit.host), end);
        let mut made: Option<NodeId> = None;
        while self.children(scope, item).iter().any(|&c| self.is_html(scope, c, &LISTS)) {
            let child = *self.children(scope, item).last()?;
            let hidden = self.ask(scope, |t| t.is_between_items(child));
            if made.is_none() && hidden {
                self.put_beside(scope, child, item, 1)?;
                if starts_after && self.points[0].0 == item {
                    self.points[0] = (self.parent(scope, child)?, self.index(scope, child) + 1);
                }
                continue;
            }
            if self.is_html(scope, child, &LISTS) {
                made = None;
                let (parent, index) = (self.parent(scope, item)?, self.index(scope, item) + 1);
                self.move_to(scope, child, parent, index)?;
                continue;
            }
            let holder = match made {
                Some(holder) => holder,
                None => {
                    let holder = self.element(scope, "li");
                    self.insert_after(scope, holder, item)?;
                    made = Some(holder);
                    holder
                }
            };
            self.move_to(scope, child, holder, 0)?;
        }
        Some(())
    }
    // …in the `li`s the selection's ends are in, out to the one that what is selected goes beside: those round that keep
    // theirs (Chrome, Firefox).
    fn normalize_items(&mut self, scope: &mut Scope<'_, '_>) -> Option<()> {
        let (start, end) = self.range();
        let items = self.ask(scope, |t| {
            let mut items: Vec<NodeId> = Vec::new();
            for (from, other) in [(start.0, end.0), (end.0, start.0)] {
                let mut found: Vec<NodeId> = Vec::new();
                for li in std::iter::once(from).chain(t.ancestors(from)).filter(|&n| t.is_html(n, &["li"])) {
                    let (inner, holds_both) = (found.last().copied(), crate::editing::within(t.arena, li, other));
                    let beside = inner.is_none_or(|inner| t.arena.parent_of(inner).is_some_and(|list| t.arena.parent_of(list) == Some(li)));
                    if !holds_both || beside {
                        found.push(li);
                    }
                    if holds_both && inner.is_some() {
                        break;
                    }
                }
                found.retain(|li| !items.contains(li));
                found.reverse();
                items.extend(found);
            }
            items
        });
        items.into_iter().try_for_each(|item| self.normalize_sublists(scope, item))
    }
    // "To toggle lists, given a string tag name (either "ol" or "ul"), …"
    pub(crate) fn toggle_lists(&mut self, scope: &mut Scope<'_, '_>, tag: &'static str) -> Option<()> {
        let range = self.range();
        let disable = self.ask(scope, |t| t.list_state(range) == tag);
        let other = if tag == "ol" { "ul" } else { "ol" };
        // (…a sublist left in the item it is in as that is made one of another list: Chrome, Firefox, where the draft moves
        // every one out)
        if disable {
            self.normalize_items(scope)?;
        }
        // (…the block-extended range, live as the lists of the other kind are changed)
        let range = self.range();
        let (start, end) = self.ask(scope, |t| {
            let range = t.with_item(range);
            let extended = if disable { t.block_extend(range) } else { t.block_extend(t.in_lists(range)) };
            Some(t.with_whole_lists(extended, other))
        })?;
        self.points.extend([start, end]);
        let nodes = self.items_of(scope, tag, other, disable);
        self.points.truncate(2);
        let mut nodes = nodes?;
        // (…a `div` alone round the list its lines are made, with no list beside it to go on: Chrome, Firefox, where the
        // draft makes it an item)
        let around = self.ask(scope, |t| {
            let &[only] = &nodes[..] else { return None };
            let beside = [-1, 1].iter().any(|&side| t.arena.sibling(only, side).is_some_and(|s| t.is_html(s, &[tag])));
            (!disable && t.is_html(only, &["div"]) && !beside).then(|| t.children(only).to_vec())
        });
        nodes = around.filter(|lines| !lines.is_empty()).unwrap_or(nodes);
        let mut nodes = VecDeque::from(nodes);
        while !nodes.is_empty() {
            if disable {
                self.disable_list(scope, &mut nodes, tag)?;
            } else {
                self.enable_list(scope, &mut nodes, tag, other)?;
            }
        }
        self.leave_comments_out(scope)
    }
    // The comments the lists took in with their items that are at the start or the end of one, beside it again (Chrome,
    // Firefox).
    fn leave_comments_out(&mut self, scope: &mut Scope<'_, '_>) -> Option<()> {
        let comments = std::mem::take(&mut self.taken_in);
        let lists = self.ask(scope, |t| {
            let mut lists: Vec<NodeId> = comments.iter().filter_map(|&c| t.arena.parent_of(c)).filter(|&p| t.is_html(p, &LISTS)).collect();
            lists.sort_unstable();
            lists.dedup();
            lists
        });
        let comments: HashSet<NodeId> = comments.into_iter().collect();
        for (list, step) in lists.into_iter().flat_map(|list| [(list, -1), (list, 1)]) {
            let mut ending: Vec<NodeId> = self.children(scope, list);
            if step > 0 {
                ending.reverse();
            }
            ending.truncate(ending.iter().take_while(|n| comments.contains(n)).count());
            if !ending.is_empty() && !self.ask(scope, |t| t.is_list_beside(list, step)) {
                ending.into_iter().try_for_each(|n| self.put_beside(scope, n, list, step))?;
            }
        }
        Some(())
    }
    // The nodes of the block-extended range (the last two of `points`) a list of the kind `tag` is made or undone of, those
    // of the `other` kind made ones of this first.
    fn items_of(&mut self, scope: &mut Scope<'_, '_>, tag: &'static str, other: &str, disable: bool) -> Option<Vec<NodeId>> {
        let extended = |d: &Self| (d.points[2], d.points[3]);
        let host = self.edit.host;
        if !disable {
            let range = extended(self);
            // (…but one that holds lists alone, theirs: Chrome, Firefox)
            let has_items = |t: &Terms<'_>, n: NodeId| t.children(n).iter().any(|&c| !t.is_html(c, &LISTS) && !t.is_between_items(c));
            // (…nor the sublist of an item whose line alone is selected)
            let selected = self.range();
            let lists = self.ask(scope, |t| {
                let selected = t.without_line_start(selected);
                t.contained_in(range, |t, n| t.is_html(n, &[other]) && t.is_editable_in(n, host) && has_items(t, n) && t.reaches_into(selected, n), false)
            });
            for list in lists {
                // (…the list before it left alone at a caret in its one item: Chrome, Firefox)
                let [before, after] = self.ask(scope, |t| [-1, 1].map(|side| t.arena.sibling(list, side).filter(|&s| t.is_html(s, &[tag]) && t.is_editable(s))));
                let children = self.children(scope, list);
                let apart = before.filter(|_| selected.0 == selected.1 && children.len() == 1);
                if (before != apart || after.is_some()) && !children.is_empty() {
                    let values = self.record_values(scope, &children);
                    self.split_parent(scope, &children)?;
                    self.wrap(scope, &children, |t, n| t.is_html(n, &[tag]) && Some(n) != apart, |_, _| Some(None))?;
                    self.restore_values(scope, &values)?;
                } else {
                    self.set_tag_name(scope, list, tag)?;
                }
            }
        }
        let range = extended(self);
        Some(self.ask(scope, |t| {
            let mut nodes = t.contained_in(range, |t, n| t.is_listed_in(n, host), true);
            nodes.retain(|&n| disable || !t.is_html(n, &LISTS) || t.parent_is_html(n, &LISTS));
            if disable { nodes } else { t.with_items(nodes) }
        }))
    }
    fn disable_list(&mut self, scope: &mut Scope<'_, '_>, nodes: &mut VecDeque<NodeId>, tag: &str) -> Option<()> {
        let first = *nodes.front()?;
        if self.is_html(scope, first, &[tag]) {
            // (…whatever it is indented in: Chrome, Firefox, where the draft outdents it of that)
            nodes.pop_front();
            return if self.ask(scope, |t| t.is_editable(first)) { self.undo_list(scope, first) } else { Some(()) };
        }
        let list = self.run(scope, nodes, |d, scope, _, next| !d.is_html(scope, next, &[tag]));
        self.take_out(scope, &list)
    }
    // The nodes of a list, items and what is between them, out of it.
    // (…and the comments beside them that would be all a list there holds into the list that stands on the other side —
    // Firefox; Chrome has them in a list of their own — or, where none does, gone: Chrome, Firefox)
    fn take_out(&mut self, scope: &mut Scope<'_, '_>, nodes: &[NodeId]) -> Option<()> {
        let items = self.trimmed(scope, nodes);
        let (Some(&first), Some(&last)) = (items.first(), items.last()) else { return Some(()) };
        // (…none where something else is on that side, nearest first)
        let [before, after] = self.ask(scope, |t| {
            [(first, -1), (last, 1)].map(|(end, step)| {
                let beside: Vec<NodeId> = std::iter::successors(t.arena.sibling(end, step), |&n| t.arena.sibling(n, step).filter(|_| t.is_comment(n))).collect();
                beside.iter().all(|&n| t.is_comment(n)).then_some(beside)
            })
        });
        let moved = before.is_none() && after.as_ref().is_some_and(|after| !after.is_empty());
        match (before, after) {
            (Some(before), Some(after)) => before.into_iter().chain(after).try_for_each(|n| self.remove(scope, n))?,
            (Some(before), None) => before.into_iter().try_for_each(|n| self.put_beside(scope, n, last, 1))?,
            (None, Some(after)) => after.into_iter().try_for_each(|n| self.put_beside(scope, n, first, -1))?,
            (None, None) => {}
        }
        let values = self.record_values(scope, items);
        // (…the selection ending after them where it did after the list and a comment that was in it)
        if moved { self.split_selected(scope, items)? } else { self.split_lines_out(scope, items)? }
        self.unlist(scope, items)?;
        self.restore_values(scope, &values)
    }
    // The last items of a list split out of it, a selection that ends right after the list ending after them (Chrome, Firefox as
    // they make a list of the other kind of them; the draft has it end before them).
    fn split_selected(&mut self, scope: &mut Scope<'_, '_>, items: &[NodeId]) -> Option<()> {
        let &last = items.last()?;
        let list = self.parent(scope, last)?;
        let (start, end) = self.range();
        let ends = start != end && end == (self.parent(scope, list)?, self.index(scope, list) + 1) && self.sibling(scope, last, 1).is_none();
        self.split_parent(scope, items)?;
        if ends {
            self.points[1] = (self.parent(scope, last)?, self.index(scope, last) + 1);
        }
        Some(())
    }
    fn enable_list(&mut self, scope: &mut Scope<'_, '_>, nodes: &mut VecDeque<NodeId>, tag: &'static str, other: &str) -> Option<()> {
        let mut items: Vec<NodeId> = Vec::new();
        let mut directed: Vec<(NodeId, Option<Vec<u16>>)> = Vec::new();
        while let Some(&next) = nodes.front() {
            if items.last().is_some_and(|&last| self.sibling(scope, last, 1) != Some(next)) {
                break;
            }
            if self.is_html(scope, next, &["p", "div"]) {
                nodes.pop_front();
                // (…each line of it an item: Chrome, Firefox, where the draft makes one of them all)
                for line in self.lines_apart(scope, next)? {
                    let item = self.set_tag_name(scope, line, "li")?;
                    let dir = self.ask(scope, |t| t.arena.get(item).and_then(|n| n.plain_attr("dir")).map(|dir| dir.encode_utf16().collect()));
                    directed.push((item, dir));
                    items.push(item);
                }
            } else if self.ask(scope, |t| t.is_html(next, &["li", "ol", "ul"]) || t.parent_is_html(next, &LISTS) && t.is_between_items(next)) {
                // (…what is between the items of a list among them)
                nodes.pop_front();
                items.push(next);
            } else {
                let line = self.line(scope, nodes);
                match self.wrap_in(scope, &line, "li")? {
                    Some(item) => items.push(item),
                    // (…nothing that shows)
                    None if items.is_empty() => return Some(()),
                    None => break,
                }
            }
        }
        let items = self.trimmed(scope, &items);
        let Some(&first) = items.first() else { return Some(()) };
        let parent = self.parent(scope, first)?;
        if self.is_html(scope, parent, &[tag]) || items.iter().all(|&n| self.is_html(scope, n, &LISTS)) {
            return Some(());
        }
        let is_tag = |t: &mut Terms<'_>, n: NodeId| t.is_html(n, &[tag]);
        if self.is_html(scope, parent, &[other]) {
            let values = self.record_values(scope, items);
            self.split_selected(scope, items)?;
            self.wrap(scope, items, is_tag, |d, scope| Some(Some(d.element(scope, tag))))?;
            return self.restore_values(scope, &values);
        }
        let mut fresh = false;
        let list = self.wrap(scope, items, is_tag, |d, scope| {
            // (…a list in an indentation element, after a list of the kind: a sublist of that one)
            let before = d.ask(scope, |t| {
                let parent = t.arena.parent_of(first).filter(|&p| t.is_editable(p) && t.is_indentation(p))?;
                t.arena.sibling(parent, -1).filter(|&s| t.is_editable(s) && t.is_html(s, &[tag]))
            });
            let Some(list) = before else {
                fresh = true;
                return Some(Some(d.element(scope, tag)));
            };
            if let Some(&last) = d.children(scope, list).last() {
                d.normalize_sublists(scope, last)?;
            }
            let last = d.children(scope, list).last().copied();
            let sublist = d.ask(scope, |t| last.filter(|&l| t.is_editable(l) && t.is_html(l, &[tag])));
            if sublist.is_some() {
                return Some(sublist);
            }
            let made = d.element(scope, tag);
            d.append(scope, list, made)?;
            Some(Some(made))
        })?;
        if let Some(list) = list {
            // (…a list of its own in the direction of the first block it is made of, and its items in no other: Firefox —
            // Chrome puts the list in that block)
            if fresh {
                for (item, _) in directed.iter().filter(|(_, dir)| dir.is_some()) {
                    self.set_attribute(scope, *item, "dir", None);
                }
                if let Some((_, Some(dir))) = directed.first().filter(|&&(item, _)| item == first) {
                    self.set_attribute(scope, list, "dir", Some(dir));
                }
            }
            self.fix_disallowed_ancestors(scope, list)?;
        }
        Some(())
    }
    // `block` split into one of each line that a `<br>` right in it ends, but where it holds blocks: the blocks, those `<br>`s gone
    // but the ones that are all of their line.
    fn lines_apart(&mut self, scope: &mut Scope<'_, '_>, block: NodeId) -> Option<Vec<NodeId>> {
        let children = self.children(scope, block);
        let (ending, starts) = self.ask(scope, |t| {
            let (mut ending, mut starts) = (Vec::new(), Vec::new());
            if children.iter().any(|&c| t.is_html(c, &["br"])) && children.iter().all(|&c| t.is_inline(c) || !t.arena.is_element(c)) {
                // (…whether the line shows something, and the `<br>` that ended the one before it, where nothing yet follows it)
                let (mut shown, mut ended): (bool, Option<NodeId>) = (false, None);
                for &child in &children {
                    let br = t.is_html(child, &["br"]);
                    if !br && !t.is_visible(child) {
                        continue;
                    }
                    starts.extend(ended.take().and_then(|at| t.arena.sibling(at, 1)));
                    if br {
                        ending.extend(shown.then_some(child));
                        ended = Some(child);
                    }
                    shown = !br;
                }
            }
            (ending, starts)
        });
        let mut lines = Vec::new();
        for start in starts {
            self.part(scope, block, start)?;
            lines.extend(self.sibling(scope, block, -1));
        }
        lines.push(block);
        ending.into_iter().try_for_each(|br| self.remove(scope, br))?;
        Some(lines)
    }
    // ── indentation ──────────────────────────────────────────────────────────────────────────────────────────────────

    // The nodes of a list a command takes, but for the white space and the comments before the first item and after the
    // last, which stay where they are (Chrome, Firefox).
    fn trimmed<'n>(&mut self, scope: &mut Scope<'_, '_>, nodes: &'n [NodeId]) -> &'n [NodeId] {
        self.ask(scope, |t| {
            let item = |&n: &NodeId| !t.is_between_items(n);
            match (nodes.iter().position(item), nodes.iter().rposition(item)) {
                (Some(first), Some(last)) => &nodes[first..=last],
                _ => &[],
            }
        })
    }
    // "To indent a list node list of consecutive sibling nodes, …" — in the `quotation` an indentation is.
    fn indent_nodes(&mut self, scope: &mut Scope<'_, '_>, nodes: &[NodeId]) -> Option<()> {
        let Some(&first) = nodes.first() else { return Some(()) };
        let parent = self.parent(scope, first)?;
        if let Some(tag) = LISTS.into_iter().find(|&tag| self.is_html(scope, parent, &[tag])) {
            let items = self.trimmed(scope, nodes);
            return self.wrap(scope, items, |t, n| t.is_html(n, &[tag]), |d, scope| Some(Some(d.element(scope, tag)))).map(|_| ());
        }
        // (…in one of its own, beside another too: Chrome, Firefox)
        let quote = self.wrap_alone(scope, nodes, Self::quotation)?;
        if let Some(quote) = quote {
            self.fix_disallowed_ancestors(scope, quote)?;
        }
        Some(())
    }
    // A `<blockquote>` an indentation is, with styles its margins its own rather than the page's (Chrome; Firefox has a
    // `margin-left` on the block instead, and the draft none).
    fn quotation(&mut self, scope: &mut Scope<'_, '_>) -> NodeId {
        let quote = self.element(scope, "blockquote");
        if self.css {
            self.set_text_attribute(scope, quote, "style", "margin: 0 0 0 40px; border: none; padding: 0px");
        }
        quote
    }
    // "indent"
    pub(crate) fn indent(&mut self, scope: &mut Scope<'_, '_>) -> Option<()> {
        let (range, host) = (self.range(), self.edit.host);
        // (…an item with the sublists it holds, and a sublist's items in it: Chrome, Firefox, where the draft moves the
        // sublists out first)
        let mut nodes = VecDeque::from(self.ask(scope, |t| {
            let range = t.with_item(range);
            let extended = t.block_extend(range);
            let nodes = t.blocks_in(extended, host, |t, n| t.allowed_in(n, "div") || t.allowed_in(n, "ol"));
            let lines = t.line_extend(range);
            t.itemed(&nodes, range, lines)
        }));
        while !nodes.is_empty() {
            let list = self.run(scope, &mut nodes, |_, _, _, _| true);
            // (…the white space beside the blocks at their ends left out: Chrome, Firefox)
            let shown = self.ask(scope, |t| {
                let first = list.iter().position(|&n| !t.is_whitespace(n))?;
                let last = list.iter().rposition(|&n| !t.is_whitespace(n))?;
                let start = if t.is_block(list[first]) { first } else { 0 };
                Some(start..=if t.is_block(list[last]) { last } else { list.len() - 1 })
            });
            self.indent_nodes(scope, shown.map_or(&list[..], |shown| &list[shown]))?;
        }
        Some(())
    }
    // "To outdent a node node, …": it, or the nodes of a line, together (Chrome, Firefox, where the draft has each on its
    // own), or of the lines of one element in the quotation, which stays one (Firefox).
    fn outdent_nodes(&mut self, scope: &mut Scope<'_, '_>, nodes: &[NodeId]) -> Option<()> {
        let (&node, &last) = (nodes.first()?, nodes.last()?);
        let (editable, indentation) = self.ask(scope, |t| (t.is_editable(node), t.is_indentation(node)));
        if !editable {
            return Some(());
        }
        if indentation {
            return self.remove_preserving_descendants(scope, node);
        }
        let (between, holder) = self.ask(scope, |t| t.indentation_of(node));
        if holder.is_none() {
            return if self.is_html(scope, node, &LISTS) { self.undo_list(scope, node) } else { Some(()) };
        }
        // (…out of the one it is in, and of each element between, split round it: what stays is as the page wrote it — Chrome,
        // Firefox)
        let (ends, _) = self.ask(scope, |t| t.indentation_of(last));
        let (mut first, _) = self.with_blank_edges(scope, node, node)?;
        for element in between {
            if self.sibling(scope, first, -1).is_some() {
                self.part(scope, element, first)?;
            }
            (first, _) = self.with_blank_edges(scope, element, element)?;
        }
        let (_, mut last) = self.with_blank_edges(scope, last, last)?;
        last = self.with_line_end(scope, last);
        for element in ends {
            let mut part = element;
            if let Some(next) = self.sibling(scope, last, 1) {
                self.part(scope, element, next)?;
                part = self.sibling(scope, element, -1)?;
                first = if first == element { part } else { first };
            }
            (_, last) = self.with_blank_edges(scope, part, part)?;
            last = self.with_line_end(scope, last);
        }
        let holder = self.parent(scope, first)?;
        let children = self.children(scope, holder);
        let at = |node: NodeId| children.iter().position(|&c| c == node);
        self.split_lines_out(scope, &children[at(first)?..=at(last)?])
    }
    // The `<br>` that ends the line of `last`, which goes with it (Chrome, Firefox); else `last`.
    fn with_line_end(&mut self, scope: &mut Scope<'_, '_>, last: NodeId) -> NodeId {
        let br = self.ask(scope, |t| {
            let br = t.arena.sibling(last, 1).filter(|&n| t.is_html(n, &["br"]));
            br.filter(|_| t.is_inline(last) && !t.is_html(last, &["br"]))
        });
        br.unwrap_or(last)
    }
    // The children `first` to `last` of an element, and the white space that is all there is before them, or after.
    fn with_blank_edges(&mut self, scope: &mut Scope<'_, '_>, first: NodeId, last: NodeId) -> Option<(NodeId, NodeId)> {
        self.ask(scope, |t| {
            let mut edge = |node: NodeId, step: isize| {
                let mut at = node;
                while let Some(beside) = t.arena.sibling(at, step) {
                    if !t.is_whitespace(beside) {
                        return node;
                    }
                    at = beside;
                }
                at
            };
            Some((edge(first, -1), edge(last, 1)))
        })
    }
    // (…a list in no indentation element: its items out of it — it a `div` where it has a style to keep)
    fn undo_list(&mut self, scope: &mut Scope<'_, '_>, list: NodeId) -> Option<()> {
        for name in ["reversed", "start", "type"] {
            self.set_attribute(scope, list, name, None);
        }
        let children = self.children(scope, list);
        let keeps = self.ask(scope, |t| t.is_styled(list) && !t.parent_is_html(list, &LISTS));
        if keeps {
            self.set_tag_name(scope, list, "div")?;
        } else {
            let values = self.record_values(scope, &children);
            self.remove_preserving_descendants(scope, list)?;
            self.restore_values(scope, &values)?;
        }
        self.unlist(scope, &children)
    }
    // What was in a list, out of it, given a place there: an item's lines, no block of their own but where it has a style to
    // keep (Chrome, Firefox, where the draft makes a block of each).
    fn unlist(&mut self, scope: &mut Scope<'_, '_>, nodes: &[NodeId]) -> Option<()> {
        for &node in nodes {
            if self.ask(scope, |t| t.is_html(node, &["li"]) && !t.is_styled(node) && !t.parent_is_html(node, &LISTS)) {
                self.remove_preserving_descendants(scope, node)?;
            } else {
                self.fix_disallowed_ancestors(scope, node)?;
            }
        }
        Some(())
    }
    // "outdent"
    pub(crate) fn outdent(&mut self, scope: &mut Scope<'_, '_>) -> Option<()> {
        self.normalize_items(scope)?;
        let (range, host) = (self.range(), self.edit.host);
        let nodes = self.ask(scope, |t| {
            let range = t.with_item(range);
            let extended = t.block_extend(range);
            let nodes = t.blocks_in(extended, host, |t, n| {
                !t.has_descendant(n, |t, d| t.is_editable(d)) || t.is_html(n, &LISTS) || (t.is_html(n, &["li"]) && t.parent_is_html(n, &LISTS))
            });
            t.outdented_with(&nodes, extended)
        });
        let mut nodes = VecDeque::from(nodes);
        while let Some(&first) = nodes.front() {
            if !self.is_item(scope, first) {
                let mut lines = self.line(scope, &mut nodes);
                let shared = self.outermost_in_indentation(scope, first);
                while let Some(&next) = nodes.front().filter(|_| shared.is_some()) {
                    if self.is_item(scope, next) || self.outermost_in_indentation(scope, next) != shared {
                        break;
                    }
                    lines.extend(self.line(scope, &mut nodes));
                }
                self.outdent_nodes(scope, &lines)?;
                continue;
            }
            let items = self.run(scope, &mut nodes, |d, scope, _, next| !d.is_html(scope, next, &LISTS));
            self.take_out(scope, &items)?;
        }
        Some(())
    }
    // The first item of a list, out of it: into the list that is in, or on a line of its own there.
    pub(crate) fn out_of_list(&mut self, scope: &mut Scope<'_, '_>, item: NodeId) -> Option<()> {
        let values = self.record_values(scope, &[item]);
        let (first, _) = self.with_blank_edges(scope, item, item)?;
        let list = self.parent(scope, item)?;
        let (_, last) = self.with_blank_edges(scope, item, item)?;
        let last = if self.sibling(scope, last, 1).is_none() { last } else { item };
        let children = self.children(scope, list);
        let at = |node: NodeId| children.iter().position(|&c| c == node);
        self.split_parent(scope, &children[at(first)?..=at(last)?])?;
        self.restore_values(scope, &values)?;
        self.fix_disallowed_ancestors(scope, item).map(|_| ())
    }
    // The line of `first`, out of the quotation it is in, the white space before it there gone.
    pub(crate) fn out_of_quotation(&mut self, scope: &mut Scope<'_, '_>, first: NodeId) -> Option<()> {
        while let Some(blank) = self.sibling(scope, first, -1) {
            self.remove(scope, blank)?;
        }
        let nodes: Vec<NodeId> = std::iter::successors(Some(first), |&n| realm(scope, self.edit.cid).sibling(n, 1)).collect();
        self.outdent_nodes(scope, &nodes)
    }
    // Whether `node` is what a list holds, but another list.
    fn is_item(&mut self, scope: &mut Scope<'_, '_>, node: NodeId) -> bool {
        !self.is_html(scope, node, &LISTS) && self.parent(scope, node).is_some_and(|p| self.is_html(scope, p, &LISTS))
    }
    // The outermost element round `node` in the quotation it is outdented from.
    fn outermost_in_indentation(&mut self, scope: &mut Scope<'_, '_>, node: NodeId) -> Option<NodeId> {
        self.ask(scope, |t| {
            let (between, holder) = t.indentation_of(node);
            between.last().copied().filter(|_| holder.is_some() && t.is_editable(node) && !t.is_indentation(node))
        })
    }

    // ── alignment ────────────────────────────────────────────────────────────────────────────────────────────────────

    // "To justify the selection to a string alignment (either "center", "justify", "left", or "right"), …": a paragraph, a
    // heading, a `div` and what a cell holds by the block itself, where the draft puts a `div` round it (Chrome by its
    // `style`, as the draft's `div` says it, Firefox by `align`).
    pub(crate) fn justify(&mut self, scope: &mut Scope<'_, '_>, alignment: &'static str) -> Option<()> {
        let (range, host) = (self.range(), self.edit.host);
        let css = self.css;
        // (…but one whose `align` says this one already, where no styles are asked for: Chrome, Firefox)
        let kept = |t: &mut Terms<'_>, n: NodeId| {
            let align = t.arena.get(n).and_then(|d| d.plain_attr("align")).is_some_and(|a| a.eq_ignore_ascii_case(alignment));
            !css && align && t.inline_value(n, "text-align").is_empty() && t.alignment(n) == alignment
        };
        let aligned = self.ask(scope, |t| {
            let extended = t.block_extend(range);
            let says = |t: &mut Terms<'_>, n: NodeId| {
                t.is_editable_in(n, host) && !t.is_inline(n) && (t.arena.get(n).is_some_and(|d| d.plain_attr("align").is_some()) || !t.inline_value(n, "text-align").is_empty())
            };
            t.contained_in(extended, |t, n| t.arena.is_element(n) && says(t, n) && !kept(t, n), false)
        });
        for &element in &aligned {
            self.set_attribute(scope, element, "align", None);
            self.set_style(scope, element, "text-align", None);
            let bare = realm(scope, self.edit.cid).get(element).is_some_and(|n| n.attributes.is_empty());
            if bare && self.is_html(scope, element, &["span"]) {
                self.remove_preserving_descendants(scope, element)?;
            }
        }
        // (…one that said another by the new one, though it have that without)
        let said = |t: &mut Terms<'_>, n: NodeId| t.is_html(n, &ALIGNED) && !kept(t, n) && aligned.iter().any(|&a| crate::editing::within(t.arena, n, a));
        let nodes = self.blocks(scope, |t, n| t.allowed_in(n, "div") && (t.alignment(n) != alignment || said(t, n)));
        let mut nodes = VecDeque::from(nodes);
        while let Some(&first) = nodes.front() {
            if self.is_html(scope, first, &ALIGNED) {
                nodes.pop_front();
                self.set_style(scope, first, "text-align", Some(alignment));
                continue;
            }
            let list = self.run(scope, &mut nodes, |d, scope, _, next| !d.is_html(scope, next, &ALIGNED));
            let cell = self.ask(scope, |t| {
                let cell = t.arena.parent_of(first).filter(|&p| t.is_html(p, &["td"]) && t.is_editable(p))?;
                let whole = t.children(cell).to_vec().into_iter().all(|c| list.contains(&c) || !t.is_visible(c));
                (whole && list.iter().all(|&n| t.is_inline(n))).then_some(cell)
            });
            if let Some(cell) = cell {
                self.set_style(scope, cell, "text-align", Some(alignment));
                continue;
            }
            // (…one of its own, beside another so aligned too: Chrome, Firefox)
            if let Some(div) = self.wrap_in(scope, &list, "div")? {
                self.set_style(scope, div, "text-align", Some(alignment));
            }
        }
        Some(())
    }

    // ── formatBlock ──────────────────────────────────────────────────────────────────────────────────────────────────

    // "formatBlock": every line and block the selection takes some of in a block of the name `name`.
    pub(crate) fn format_block(&mut self, scope: &mut Scope<'_, '_>, name: &'static str) -> Option<()> {
        // (…but the items of a list in a block of that name: Chrome, Firefox and web-platform-tests)
        let nodes = self.blocks(scope, |t, n| {
            !t.is_list_in(n, name) && (t.is_non_list_single_line_container(n) || t.allowed_in(n, "p") || t.is_html(n, &["dd", "dt"])) && !t.has_descendant(n, |t, d| t.is_prohibited(d))
        });
        // (…the block of that name each was in)
        let held: HashMap<NodeId, NodeId> = self.ask(scope, |t| {
            let holder = |&n: &NodeId| Some((n, std::iter::once(n).chain(t.ancestors(n)).find(|&a| t.is_html(a, &[name]) && t.is_editable(a))?));
            nodes.iter().filter_map(holder).collect()
        });
        // (…those of the lines right in the host)
        let host = self.edit.host;
        let bare: HashSet<NodeId> = self.ask(scope, |t| {
            nodes.iter().copied().filter(|&n| t.arena.parent_of(n) == Some(host) && !t.is_single_line_container(n)).collect()
        });
        let values = self.record_values(scope, &nodes);
        // (…a line's together, where the draft has each node on its own, a line of its own then: Chrome, Firefox)
        let mut lines = VecDeque::from(nodes.clone());
        while !lines.is_empty() {
            let line = self.line(scope, &mut lines);
            while self.ask(scope, |t| t.ancestors(line[0]).take_while(|&a| t.in_same_host(line[0], a)).any(|a| t.is_formatted_block(a) && t.is_editable(a))) {
                self.split_parent(scope, &line)?;
            }
        }
        self.restore_values(scope, &values)?;
        let mut nodes = VecDeque::from(nodes);
        // (…the lines of a heading or a `pre` joined, those of the selection: not to a neighbour it takes none of, nor those
        // that were in such a block to any but its own, as Chrome and Firefox have it, where the draft joins those too)
        let joins = !matches!(name, "div" | "p");
        let mut made: Vec<(NodeId, Option<NodeId>)> = Vec::new();
        let mut blank: Vec<NodeId> = Vec::new();
        while let Some(&first) = nodes.front() {
            // (…a container renamed where it has attributes to keep, `<div style>` made a `p` being `<p style>`, Chrome,
            // Firefox and the draft's tests, where it makes the block anew — or a `<br>` after it, an empty line that would
            // end its own)
            let named = self.ask(scope, |t| {
                t.is_single_line_container(first)
                    && (t.arena.get(first).is_some_and(|n| !n.attributes.is_empty()) || t.arena.sibling(first, 1).is_some_and(|n| t.is_html(n, &["br"])))
            });
            if named {
                nodes.pop_front();
                let block = self.set_tag_name(scope, first, name)?;
                self.fix_disallowed_ancestors(scope, block)?;
                continue;
            }
            let mut lines = if self.ask(scope, |t| t.is_single_line_container(first)) {
                nodes.pop_front();
                let children = self.children(scope, first);
                let values = self.record_values(scope, &children);
                self.remove_preserving_descendants(scope, first)?;
                self.restore_values(scope, &values)?;
                children
            } else {
                self.run(scope, &mut nodes, |d, scope, last, next| !d.is_html(scope, last, &["br"]) && !d.ask(scope, |t| t.is_single_line_container(next)))
            };
            // (…the white space of a container before them that had nothing else, on their line with that gone — but where it
            // would show)
            if name != "pre" && blank.last().is_some_and(|&n| self.sibling(scope, n, 1) == lines.first().copied()) {
                lines.splice(0..0, blank.drain(..));
            }
            let was = held.get(&first).copied();
            let same = |t: &mut Terms<'_>, n: NodeId| made.contains(&(n, was)) && t.is_html(n, &[name]);
            let block = self.wrap(scope, &lines, same, |d, scope| Some(Some(d.element(scope, name))))?;
            if let Some(block) = block {
                // (…the comments before a line that was in no element left out of it: Chrome, Firefox)
                let children = if bare.contains(&first) { self.children(scope, block) } else { Vec::new() };
                let comments = self.ask(scope, |t| children.iter().take_while(|&&n| t.is_comment(n)).count());
                for &comment in children[..comments].iter().filter(|_| comments < children.len()) {
                    self.insert_before(scope, comment, block)?;
                }
                let block = self.fix_disallowed_ancestors(scope, block)?;
                made.extend(joins.then_some((block, was)));
            } else {
                blank = lines;
            }
        }
        Some(())
    }

    // ── insertions ───────────────────────────────────────────────────────────────────────────────────────────────────

    // The selection's contents deleted, the blocks it reaches across joined.
    pub(crate) fn delete(&mut self, scope: &mut Scope<'_, '_>) -> Option<()> {
        let range = self.range();
        if range.0 == range.1 {
            return Some(());
        }
        let took = crate::editing_delete::Took::Step;
        if let Some(at) = crate::editing_delete::delete(scope, &mut self.edit, range, took, None, Default::default())? {
            self.moved_to(at);
        }
        Some(())
    }
    // …left as they are ("block merging" false), but for what shows nothing then — the blocks and elements the range ended in,
    // the elements it started in — and the `<br>` that ended the line it ended on (`<p>a[b</p><p>c]</p>`, an `<hr>` in their
    // place, is `<p>a</p><hr>`: Chrome, Firefox). The place is after the block it started in, where it reaches out of that
    // (Chrome, where Firefox joins the two) — but in a list's item or a cell, in it.
    pub(crate) fn delete_apart(&mut self, scope: &mut Scope<'_, '_>) -> Option<()> {
        let (start, end) = self.range();
        if start == end {
            return Some(());
        }
        let host = self.edit.host;
        let arena = realm(scope, self.edit.cid);
        let (start_block, end_block) = (crate::editing::block_of(arena, start.0, host), crate::editing::block_of(arena, end.0, host));
        let across = start_block != end_block;
        let item = self.is_html(scope, start_block, &["li"]);
        // (…an item whole: what the end's line has left goes on in it, `<ul><li>[b</li><li>c]d</li></ul>` being
        // `<ul><li><hr>d</li></ul>`: Chrome, Firefox)
        let arena = realm(scope, self.edit.cid);
        if across && item && crate::editing_delete::starts(arena, start_block, start) {
            self.delete(scope)?;
            return self.fill_placeholder(scope);
        }
        let out = across && !crate::editing::within(arena, start_block, end.0) && !crate::editing::table_part(arena, start_block) && !item;
        let br = crate::editing_insert::br_after(arena, end).filter(|_| across && !crate::editing::table_part(arena, end_block));
        self.edit.delete_contents(scope, (start, end))?;
        self.moved_to(start);
        if let Some(br) = br {
            self.remove(scope, br)?;
        }
        let emptied = |t: &mut Terms<'_>, node: NodeId| {
            node != host && !crate::editing::table_part(t.arena, node) && !t.shows_something(node) && !t.has_descendant(node, Terms::shows_something)
        };
        let mut at = end.0;
        while !crate::editing::within(realm(scope, self.edit.cid), at, start.0) && self.ask(scope, |t| emptied(t, at)) {
            let parent = self.parent(scope, at)?;
            self.remove(scope, at)?;
            at = parent;
        }
        let mut at = start.0;
        while self.ask(scope, |t| (t.is_text(at) || t.is_inline(at) || (out && at == start_block)) && emptied(t, at)) {
            let place = (self.parent(scope, at)?, self.index(scope, at));
            self.remove(scope, at)?;
            self.moved_to(place);
            at = place.0;
        }
        // (…and the `<br>` before the start with the one after the end: Chrome, Firefox)
        let place = self.points[0];
        let line = crate::editing_insert::before_line_end(realm(scope, self.edit.cid), place);
        let joined = br.is_some() && line != place;
        if joined {
            let br = self.children(scope, line.0)[line.1 as usize];
            self.remove(scope, br)?;
            self.moved_to(line);
        }
        let (mut at, mut offset) = self.points[0];
        while at != host && offset == self.length(scope, at) && self.ask(scope, |t| (t.is_text(at) || !t.allows(at, "hr") || (out && !joined && at == start_block)) && !emptied(t, at)) {
            (at, offset) = (self.parent(scope, at)?, self.index(scope, at) + 1);
        }
        self.moved_to((at, offset));
        Some(())
    }
    // DOM "insert a node into a live range", `node` in no tree, at the active range's start.
    fn insert_node(&mut self, scope: &mut Scope<'_, '_>, node: NodeId) -> Option<()> {
        let (at, offset) = self.points[0];
        if !self.is_text(scope, at) {
            return self.insert(scope, at, node, offset);
        }
        if offset == 0 {
            return self.insert_before(scope, node, at);
        }
        if offset < self.length(scope, at) {
            self.split_text(scope, at, offset)?;
        }
        self.insert_after(scope, node, at)
    }
    fn collapse_after(&mut self, scope: &mut Scope<'_, '_>, node: NodeId) -> Option<()> {
        let at = (self.parent(scope, node)?, self.index(scope, node) + 1);
        self.collapse(at);
        Some(())
    }
    // "insertHorizontalRule", the selection's contents deleted.
    pub(crate) fn horizontal_rule(&mut self, scope: &mut Scope<'_, '_>, deleted: bool) -> Option<()> {
        self.settle_space(scope, false, deleted)?;
        self.past_last_line(scope);
        let ended = self.ended_line(scope);
        let rule = self.element(scope, "hr");
        self.insert_node(scope, rule)?;
        self.keep_space_beside(scope, rule, rule)?;
        self.fix_disallowed_ancestors(scope, rule)?;
        self.keep_ended(scope, ended)?;
        self.collapse_after(scope, rule)
    }
    // The white space about the place as it shows there, before what goes in makes more of it show — a text that held
    // nothing else gone —, one space of one between content, or, `apart`, one of each side's: with text going in, or where
    // what was between them was `deleted` (Chrome, Firefox);
    fn settle_space(&mut self, scope: &mut Scope<'_, '_>, deleted: bool, apart: bool) -> Option<()> {
        let place = self.points[0];
        let arena = realm(scope, self.edit.cid);
        let beside: Vec<NodeId> = [false, true].into_iter().flat_map(|forward| crate::editing::line_space(arena, place, forward).0).map(|(text, ..)| text).collect();
        let place = crate::editing::collapse_sides(scope, self.edit.caller, place, deleted, apart)?;
        self.collapse(place);
        let empty = crate::editing_insert::empty_text_after(realm(scope, self.edit.cid), place);
        for text in beside.into_iter().chain(empty) {
            if text != place.0 && self.parent(scope, text).is_some() && self.length(scope, text) == 0 {
                self.remove(scope, text)?;
            }
        }
        self.leave_empty_text(scope)
    }
    // and what then ends or starts the texts beside what went in, from `first` to `last`, showing as it did
    // (`a&nbsp;<i>z</i>b`: Chrome, Firefox).
    fn keep_space_beside(&mut self, scope: &mut Scope<'_, '_>, first: NodeId, last: NodeId) -> Option<()> {
        let places = [(self.parent(scope, first)?, self.index(scope, first)), (self.parent(scope, last)?, self.index(scope, last) + 1)];
        self.keep_space(scope, places[0], false)?;
        self.keep_space(scope, places[1], true)
    }
    // …the nearest going on from `place`, or back.
    fn keep_space(&mut self, scope: &mut Scope<'_, '_>, place: Point, forward: bool) -> Option<()> {
        let beside = crate::editing::line_space(realm(scope, self.edit.cid), place, forward).0.first().copied();
        if let Some((text, from, to)) = beside {
            let edge = if forward { from } else { to } as u32;
            crate::editing::rebalance_typed(scope, self.edit.caller, text, edge, edge)?;
        }
        Some(())
    }
    // "insertImage", likewise: outside the elements that style the place, as a fragment is, and those it is at the start or
    // the end of, a link too (Chrome, Firefox).
    pub(crate) fn image(&mut self, scope: &mut Scope<'_, '_>, source: &[u16]) -> Option<()> {
        self.settle_space(scope, false, false)?;
        self.join_last_line(scope);
        self.fill_placeholder(scope)?;
        let place = crate::editing_insert::out_of_edges(realm(scope, self.edit.cid), self.points[0], |_| true);
        self.collapse(place.unwrap_or(self.points[0]));
        let image = self.element(scope, "img");
        self.set_attribute(scope, image, "src", Some(source));
        let (parent, before) = self.edit.split_at(scope, self.points[0])?;
        let (parent, before) = self.out_of_styles(scope, parent, before)?;
        let index = before.map_or(u32::MAX, |b| self.index(scope, b));
        self.insert(scope, parent, image, index)?;
        self.keep_space_beside(scope, image, image)?;
        self.collapse_after(scope, image)
    }
    // (…the place after the `<br>` that ends its block's last line before it, for what goes on a line, as for what is typed
    // there: Chrome, Firefox)
    fn join_last_line(&mut self, scope: &mut Scope<'_, '_>) {
        let place = crate::editing_insert::before_line_end(&crate::dom::dom(scope).arena, self.points[0]);
        self.collapse(place);
    }
    // (…the line breaks after the place that hold its line open gone, which what goes in it does then)
    fn fill_placeholder(&mut self, scope: &mut Scope<'_, '_>) -> Option<()> {
        let (at, offset) = self.points[0];
        let props = self.ask(scope, |t| {
            if !t.is_block(at) {
                return Vec::new();
            }
            let after = t.children(at).get(offset as usize..).map_or_else(Vec::new, <[NodeId]>::to_vec);
            let ending = crate::editing_insert::island_line_end(t.arena, (at, offset));
            after.into_iter().filter(|&n| Some(n) == ending || (t.is_editable(n) && t.is_collapsed_block_prop(n))).collect::<Vec<_>>()
        });
        props.into_iter().try_for_each(|prop| self.remove(scope, prop))
    }
    // "insertHTML", likewise: the children `kids` of a fragment, `descendants` all it holds. (…the place after the last of
    // them. They go outside the elements that style the place, split there, and out of what may not hold them without the
    // values the draft restores to them: of their own style alone, Chrome, Firefox and web-platform-tests'
    // inserthtml-do-not-preserve-inline-styles. `joined`: the deletion of what was selected joined the line they go on to
    // another block's, which leaves a block no `<br>` beside it to keep: Chrome, Firefox.)
    pub(crate) fn fragment(&mut self, scope: &mut Scope<'_, '_>, kids: &[NodeId], descendants: &[NodeId], joined: bool) -> Option<()> {
        let mut last;
        self.settle_space(scope, joined, true)?;
        let arena = &crate::dom::dom(scope).arena;
        let starts = kids.iter().copied().find(|&n| !crate::editing::blank(arena, n));
        let block = starts.is_some_and(|n| crate::editing::inline_level(arena, n) == Some(false));
        if block && !joined {
            self.past_last_line(scope);
        }
        let after = block && !joined && crate::editing::has_content(&crate::dom::dom(scope).arena, self.points[0].0);
        if !after {
            self.join_last_line(scope);
        }
        self.fill_placeholder(scope)?;
        if block && joined {
            let place = self.points[0];
            let arena = &crate::dom::dom(scope).arena;
            if let Some(br) = crate::editing_insert::br_after(arena, place).filter(|&br| crate::editing::line_edge(arena, br, true) == crate::editing::Edge::Block) {
                self.remove(scope, br)?;
            }
        }
        let ended = if after { self.ended_line(scope) } else { None };
        // (…past what it is at an edge of, a link but for — and that too where a step on from outside it left the caret in it:
        // `<a>x</a>[]y`, Delete, is `<a>x</a>` with what is inserted after it, Chrome, Firefox)
        let range = self.range();
        let ahead = self.overrides().ahead_of(range);
        let arena = realm(scope, self.edit.cid);
        let place = self.points[0];
        let link = crate::editing_insert::link_of(arena, place.0);
        let outside = if link.is_none() || link == ahead { crate::editing_insert::out_of_edges(arena, place, |_| true) } else { None };
        let (parent, before) = self.edit.split_at(scope, outside.unwrap_or(place))?;
        let (mut parent, mut before) = self.out_of_styles(scope, parent, before)?;
        let items = self.ask(scope, |t| t.items_for(kids, parent));
        if items.is_some() {
            (parent, before) = self.between_items(scope, parent, before)?;
        }
        let kids = items.as_deref().unwrap_or(kids);
        last = *kids.last()?;
        for &kid in kids {
            self.edit.remove(scope, kid)?;
            let index = before.map_or(u32::MAX, |b| self.index(scope, b));
            self.insert(scope, parent, kid, index)?;
        }
        self.keep_space_beside(scope, *kids.first()?, last)?;
        if self.ask(scope, |t| t.is_block(parent) && !t.children(parent).to_vec().into_iter().any(|c| t.is_visible(c))) {
            let br = self.element(scope, "br");
            self.append(scope, parent, br)?;
        }
        for &node in descendants {
            // (…the list its items came without)
            if self.parent(scope, node).is_none() {
                continue;
            }
            let fixed = self.split_out_of_ancestors(scope, node)?;
            if node == last {
                last = fixed;
            }
        }
        self.lift_lines(scope, kids)?;
        self.collapse_after(scope, last)?;
        self.keep_ended(scope, ended)?;
        Some(())
    }
    // The lines of the fragment's children `kids` after a block of theirs, in no copy of the block the place was in, but where
    // the last goes on with what followed the place: `<h1>a[]</h1>`, `x<p>y</p>z` inserted, is `<h1>ax</h1><p>y</p>z`
    // (Chrome, Firefox, where the draft has `<h1>z</h1>`) — what shows nothing after it, the `<br>` that ended the line too,
    // still that block's (Chrome).
    fn lift_lines(&mut self, scope: &mut Scope<'_, '_>, kids: &[NodeId]) -> Option<()> {
        let inserted: HashSet<NodeId> = kids.iter().copied().collect();
        // (…the nearest before a line that is none of the fragment's, from where it was last looked for, and whether it holds
        // anything else)
        let mut before: Option<(NodeId, NodeId, bool)> = None;
        let blocks: Vec<bool> = kids.iter().map(|&n| crate::editing::inline_level(&crate::dom::dom(scope).arena, n) == Some(false)).collect();
        for at in (1..kids.len()).filter(|&at| blocks[at - 1] && !blocks[at]) {
            let line = kids[at..].iter().zip(&blocks[at..]).take_while(|(_, block)| !**block).count();
            let line = &kids[at..at + line];
            let lifted: HashSet<NodeId> = line.iter().copied().collect();
            let (Some(level), Some(holder)) = (self.parent(scope, kids[at - 1]), self.parent(scope, line[0])) else { continue };
            let arena = &crate::dom::dom(scope).arena;
            let holders: Vec<NodeId> = std::iter::successors(Some(holder), |&n| arena.parent_of(n)).take_while(|&n| n != level).collect();
            let Some(&copy) = holders.last().filter(|&&n| arena.parent_of(n) == Some(level)) else { continue };
            let rest = || holders.iter().filter_map(|&n| arena.get(n)).flat_map(|n| &n.children).filter(|&n| !lifted.contains(n) && !holders.contains(n));
            if rest().any(|&n| takes_room(arena, n)) || rest().filter(|&&n| crate::rendered::is_line_break(arena, n)).count() > 1 {
                // (…out of the inline elements what followed is in, a link of the place's: Chrome, Firefox)
                let styled = holders.iter().copied().take_while(|&n| crate::editing::inline_level(arena, n) == Some(true)).last();
                let ahead = |&&n: &&NodeId| arena.sibling(line[0], -1).is_none() && holders.iter().take_while(|&&h| h != n).all(|&h| arena.sibling(h, -1).is_none());
                if let Some(styled) = styled.as_ref().filter(ahead).copied() {
                    let parent = self.parent(scope, styled)?;
                    for &child in line {
                        let index = self.index(scope, styled);
                        self.move_to(scope, child, parent, index)?;
                    }
                }
                continue;
            }
            // (…with nothing of that block before the fragment, in what is left of it: Chrome, the draft)
            let Some(from) = arena.sibling(copy, -1) else { continue };
            let known = |n: NodeId| before.filter(|&(from, ..)| from == n);
            let Some(near) = std::iter::successors(Some(from), |&n| arena.sibling(n, -1)).find(|&n| known(n).is_some() || !inserted.contains(&n)) else { continue };
            let (first, holds) = match known(near) {
                Some((_, first, holds)) => (first, holds),
                None => (near, holds_other(arena, near, &inserted)),
            };
            before = Some((from, first, holds));
            if !holds {
                continue;
            }
            for child in self.children(scope, holder) {
                let (parent, index) = match first {
                    _ if lifted.contains(&child) => (level, self.index(scope, copy)),
                    _ if realm(scope, self.edit.cid).is_element(first) => (first, self.length(scope, first)),
                    _ => continue,
                };
                self.move_to(scope, child, parent, index)?;
            }
            self.remove(scope, copy)?;
        }
        Some(())
    }
    // A block inserted at the end of its block's last line goes after that line, which keeps the `<br>` that ends it, where
    // the draft takes that for one that shows nothing (`<p>a[]<br></p>`, an `<hr>` inserted, is `<p>a<br></p><hr>`: Chrome,
    // Firefox). The place before that `<br>` past it;
    fn past_last_line(&mut self, scope: &mut Scope<'_, '_>) {
        let arena = &crate::dom::dom(scope).arena;
        let (at, offset) = self.points[0];
        let Some(n) = arena.get(at) else { return };
        let (parent, k) = match n.parent {
            Some(parent) if n.kind == NodeKind::Text && offset as usize == n.data.len() => (parent, arena.child_index(at) as u32 + 1),
            _ => (at, offset),
        };
        let ended = arena.get(parent).is_some_and(|p| (k as usize) < p.children.len()) && crate::editing_insert::before_line_end(arena, (parent, k + 1)).1 == k;
        if ended && !crate::editing::line_starts_at(arena, (at, offset)) {
            self.collapse((parent, k + 1));
        }
    }
    // the block and the `<br>` right before the place, where that ends a line of it;
    fn ended_line(&self, scope: &mut Scope<'_, '_>) -> Option<(NodeId, NodeId)> {
        let arena = &crate::dom::dom(scope).arena;
        let (block, offset) = self.points[0];
        let line = crate::editing_insert::before_line_end(arena, (block, offset)).1;
        let br = arena.get(block)?.children.get(line as usize).copied()?;
        (line != offset && crate::editing::has_content(arena, block)).then_some((block, br))
    }
    // and that `<br>` back in its block, once the block is split.
    fn keep_ended(&mut self, scope: &mut Scope<'_, '_>, ended: Option<(NodeId, NodeId)>) -> Option<()> {
        match ended {
            Some((block, br)) if self.parent(scope, br).is_none() && self.parent(scope, block).is_some() => self.append(scope, block, br),
            _ => Some(()),
        }
    }
    // The place before `before` in the item `item` made one in its list: the item split there, or gone where it shows
    // nothing.
    fn between_items(&mut self, scope: &mut Scope<'_, '_>, item: NodeId, before: Option<NodeId>) -> Option<(NodeId, Option<NodeId>)> {
        let list = self.parent(scope, item)?;
        let children = self.children(scope, item);
        let at = before.map_or(children.len(), |b| children.iter().position(|&c| c == b).unwrap_or(children.len()));
        let arena = &crate::dom::dom(scope).arena;
        let shows = |nodes: &[NodeId]| nodes.iter().any(|&n| crate::editing::has_content(arena, n));
        match (shows(&children[..at]), shows(&children[at..])) {
            // (…the space either side showing as it did)
            (true, true) => {
                self.part(scope, item, before?)?;
                let first = self.sibling(scope, item, -1)?;
                let end = self.length(scope, first);
                self.keep_space(scope, (first, end), false)?;
                self.keep_space(scope, (item, 0), true)?;
                Some((list, Some(item)))
            }
            (false, true) => Some((list, Some(item))),
            (true, false) => Some((list, self.sibling(scope, item, 1))),
            (false, false) => {
                let next = self.sibling(scope, item, 1);
                self.remove(scope, item)?;
                Some((list, next))
            }
        }
    }
    // The place before `before` in `parent` made one outside the outermost "modifiable element" round it — its block, a
    // link and what is no element of the host's own around that: split there, or beside it where the place is at its edge,
    // or in the place of one that shows nothing.
    fn out_of_styles(&mut self, scope: &mut Scope<'_, '_>, parent: NodeId, before: Option<NodeId>) -> Option<(NodeId, Option<NodeId>)> {
        let styling = self.ask(scope, |t| {
            let (mut at, mut styling) = (Some(parent), None);
            while let Some(n) = at.filter(|&n| t.is_editable(n) && !t.is_block(n) && !t.is_link(n)) {
                styling = Some(n).filter(|&n| t.is_modifiable(n)).or(styling);
                at = t.arena.parent_of(n);
            }
            styling
        });
        let Some(styling) = styling else { return Some((parent, before)) };
        let (outer, next) = (self.parent(scope, styling)?, self.sibling(scope, styling, 1));
        let (mut shows_before, mut shows_after) = (false, false);
        let (mut at, mut following) = (parent, before);
        let mut preceding = match before {
            Some(b) => self.sibling(scope, b, -1),
            None => self.children(scope, parent).last().copied(),
        };
        while at != outer {
            let arena = &crate::dom::dom(scope).arena;
            let shows = |from: Option<NodeId>, step: isize| std::iter::successors(from, |&n| arena.sibling(n, step)).any(|n| crate::editing::has_content(arena, n));
            shows_before |= shows(preceding, -1);
            shows_after |= shows(following, 1);
            (preceding, following) = (arena.sibling(at, -1), arena.sibling(at, 1));
            at = arena.parent_of(at)?;
        }
        match (shows_before, shows_after) {
            (true, true) => {
                let (copy, next) = self.edit.split_inlines(scope, parent, before, outer)?;
                self.edit.insert(scope, outer, copy.as_slice(), next)?;
                self.changed();
                Some((outer, copy))
            }
            (false, true) => Some((outer, Some(styling))),
            (true, false) => Some((outer, next)),
            (false, false) => {
                self.remove(scope, styling)?;
                Some((outer, next))
            }
        }
    }
}

// Whether `id` shows something else than what was `inserted`.
fn holds_other(arena: &RealmArena, id: NodeId, inserted: &HashSet<NodeId>) -> bool {
    let mut stack = vec![id];
    while let Some(at) = stack.pop() {
        match arena.get(at) {
            _ if inserted.contains(&at) => {}
            Some(n) if !n.children.is_empty() => stack.extend(n.children.iter().copied()),
            _ if takes_room(arena, at) => return true,
            _ => {}
        }
    }
    false
}
// Whether `id` shows something on its line, or a box with nothing in it: a control, an inline-block, a non-editable island.
fn takes_room(arena: &RealmArena, id: NodeId) -> bool {
    let island = || arena.is_element(id) && arena.editing_host(id).is_none();
    let boxed = || arena.is_element(id) && (crate::rendered::is_atomic_inline(arena, id) || island());
    let inside = || arena.get(id).is_some_and(|n| n.children.iter().any(|&c| crate::deep_stack::on_deep_stack(|| takes_room(arena, c))));
    crate::editing::has_content(arena, id) || boxed() || inside()
}

impl Terms<'_> {
    // The items of the list the children `kids` of a fragment are, where they go in the item `place` of another that holds
    // no list: items of that one (Chrome, Firefox, where the draft puts the list in the item).
    fn items_for(&self, kids: &[NodeId], place: NodeId) -> Option<Vec<NodeId>> {
        let &[list] = kids else { return None };
        let item = self.is_html(place, &["li"]) && self.is_editable(place) && self.arena.parent_of(place).is_some_and(|p| self.is_html(p, &LISTS) && self.is_editable(p));
        if !item || !self.is_html(list, &LISTS) || self.children(place).iter().any(|&c| self.is_html(c, &LISTS)) {
            return None;
        }
        let items: Vec<NodeId> = self.children(list).iter().copied().filter(|&n| !self.is_text(n) || !self.is_blank(n)).collect();
        Some(items).filter(|items| !items.is_empty() && items.iter().all(|&n| self.is_html(n, &["li"])))
    }
    // The nodes to indent of `nodes`, for the selection `range`: the item one is in, where that has sublists, for what it
    // holds; and the items of a list for it, where it is a sublist, or its lines are not all among those the selection is
    // on, `lines` (Chrome, Firefox).
    fn itemed(&self, nodes: &[NodeId], (start, end): Range, lines: Range) -> Vec<NodeId> {
        let in_part = |n: NodeId| self.is_html(n, &LISTS) && [start.0, end.0].iter().any(|&at| crate::editing::within(self.arena, n, at)) && !self.is_contained(n, lines);
        let sublist = |n: NodeId| self.is_html(n, &LISTS) && self.parent_is_html(n, &["li"]);
        let mut found: Vec<NodeId> = Vec::new();
        for &node in nodes {
            if found.last().is_some_and(|&last| crate::editing::within(self.arena, last, node)) {
                continue;
            }
            let item = self.arena.parent_of(node).filter(|&p| self.is_html(p, &["li"]) && self.is_editable(p) && self.children(p).iter().any(|&c| sublist(c)));
            match item {
                _ if sublist(node) || in_part(node) => found.extend(self.children(node).iter().copied().filter(|&n| self.is_html(n, &["li", "ol", "ul"]))),
                Some(item) => found.push(item),
                None => found.push(node),
            }
        }
        found
    }
    // A selection of a list, from right before it to right after, as one of what it holds.
    fn in_lists(&self, (start, end): Range) -> Range {
        let listed = |n: &NodeId| self.is_html(*n, &["li", "ol", "ul"]);
        if start == end {
            return (start, end);
        }
        let mut inside = (start, end);
        while let Some(n) = self.child(inside.0).filter(listed) {
            inside.0 = (n, 0);
        }
        while let Some(n) = self.child_before(inside.1).filter(listed) {
            inside.1 = (n, self.length(n));
        }
        if crate::ranges::compare_points(self.arena, inside.0, inside.1) == Some(std::cmp::Ordering::Greater) { (start, end) } else { inside }
    }
    // The nodes `nodes` a list is made of, those of an item's own line — one the selection takes with some of its sublist, or
    // on from that — the item instead, and what is selected of its sublists before it.
    fn with_items(&self, nodes: Vec<NodeId>) -> Vec<NodeId> {
        let item = |n: NodeId| {
            let listed = self.is_html(n, &["li", "ol", "ul"]) || self.parent_is_html(n, &LISTS);
            self.ancestors(n).find(|&a| self.is_html(a, &["li"])).filter(|&li| !listed && self.is_editable(li) && self.parent_is_html(li, &LISTS))
        };
        let items: HashSet<NodeId> = nodes.iter().filter_map(|&n| item(n)).collect();
        if items.is_empty() {
            return nodes;
        }
        let mut seen = HashSet::new();
        let mut found: Vec<(usize, NodeId)> = nodes.into_iter().map(|n| item(n).unwrap_or(n)).filter(|&n| seen.insert(n)).map(|n| (self.ancestors(n).filter(|a| items.contains(a)).count(), n)).collect();
        found.sort_by_key(|&(depth, _)| std::cmp::Reverse(depth));
        found.into_iter().map(|(_, n)| n).collect()
    }
    // Whether the range from `start` to `end` takes some of what `list` holds.
    pub(crate) fn reaches_into(&self, (start, end): Range, list: NodeId) -> bool {
        use std::cmp::Ordering;
        crate::ranges::compare_points(self.arena, start, (list, self.length(list))) != Some(Ordering::Greater)
            && crate::ranges::compare_points(self.arena, end, (list, 0)) != Some(Ordering::Less)
    }
    fn is_styled(&self, id: NodeId) -> bool {
        self.arena.get(id).is_some_and(|n| n.plain_attr("style").is_some())
    }
    // The nodes of the editing host `host` contained in `range` that `keep` keeps, outermost.
    fn blocks_in(&mut self, range: Range, host: NodeId, keep: impl Fn(&mut Self, NodeId) -> bool) -> Vec<NodeId> {
        self.contained_in(range, |t, n| t.is_movable_in(n, host) && keep(t, n), true)
    }
    // Whether nothing is between `node` and the place `at` after it (`after`) or before it: only the ends of what holds
    // them.
    fn is_at_edge(&self, node: NodeId, at: Point, after: bool) -> bool {
        let beside = |n: NodeId| if after { self.after(n) } else { self.before(n) };
        let ends = |p: &Point| p.1 == if after { self.length(p.0) } else { 0 };
        std::iter::successors(beside(node), |p| beside(p.0).filter(|_| ends(p))).any(|p| p == at)
    }
    // The indentation element `node` is in, short of a list, and the elements between.
    fn indentation_of(&self, node: NodeId) -> (Vec<NodeId>, Option<NodeId>) {
        let mut between = Vec::new();
        for a in self.ancestors(node) {
            if !self.is_editable(a) || self.is_html(a, &LISTS) {
                break;
            }
            if self.is_indentation(a) {
                return (between, Some(a));
            }
            between.push(a);
        }
        (between, None)
    }
    // What outdenting `nodes`, of `range`, takes, each whole: the table of what is in a cell of one that is indented; the
    // outermost inline element in it of what is on a line.
    fn outdented_with(&mut self, nodes: &[NodeId], range: Range) -> Vec<NodeId> {
        let mut whole: Vec<NodeId> = Vec::new();
        for &node in nodes {
            if whole.last().is_some_and(|&last| crate::editing::within(self.arena, last, node)) {
                continue;
            }
            let (between, holder) = self.indentation_of(node);
            let table = between.iter().rev().copied().find(|&n| holder.is_some() && crate::editing::table_part(self.arena, n));
            let mut top = table.unwrap_or(node);
            while let Some(parent) = self.arena.parent_of(top).filter(|&p| table.is_none() && self.is_inline(top) && self.is_inline(p) && self.is_editable(p) && self.is_contained(p, range)) {
                top = parent;
            }
            whole.push(top);
        }
        whole
    }
    // Whether `node` is an item's, of a list in an element of the name `name` below its host.
    fn is_list_in(&self, node: NodeId, name: &str) -> bool {
        let holder = self.ancestors(node).find(|&a| !self.is_html(a, &["li", "ol", "ul"]));
        self.parent_is_html(node, &["li"]) && holder.is_some_and(|holder| self.is_html(holder, &[name]) && self.is_editable(holder))
    }
    // Whether a list of the kind of `list` is next to it on the side `step`, with no more between than white space, comments and
    // lists of those alone: one a comment taken out of `list` would keep apart from it.
    fn is_list_beside(&self, list: NodeId, step: isize) -> bool {
        let is_empty = |n: NodeId| self.is_between_items(n) || self.is_html(n, &LISTS) && self.children(n).iter().all(|&c| self.is_between_items(c));
        let beside = std::iter::successors(self.arena.sibling(list, step), |&n| self.arena.sibling(n, step)).find(|&n| !is_empty(n));
        beside.is_some_and(|n| LISTS.iter().any(|&tag| self.is_html(n, &[tag]) && self.is_html(list, &[tag])))
    }
    // Whether `id` is what may be written round the items of a list: white space or a comment.
    pub(crate) fn is_between_items(&self, id: NodeId) -> bool {
        self.is_comment(id) || self.is_blank(id)
    }
    // The end of the last item of the list a place in an item is after, with nothing shown after the place there, nor between.
    pub(crate) fn end_of_last_item(&self, (item, offset): Point) -> Option<Point> {
        let last = |id: NodeId, tags: &[&str]| self.children(id).iter().rev().copied().find(|&n| !self.is_between_items(n)).filter(|&n| self.is_html(n, tags));
        let list = last(item, &LISTS).filter(|&list| self.arena.child_index(list) < offset as usize)?;
        last(list, &["li"]).map(|n| (n, self.length(n)))
    }
    pub(crate) fn is_comment(&self, id: NodeId) -> bool {
        self.kind(id) == Some(NodeKind::Comment)
    }
    // Whether a text holds white space alone.
    pub(crate) fn is_blank(&self, text: NodeId) -> bool {
        self.arena.get(text).is_some_and(|n| n.kind == NodeKind::Text && n.data.iter().all(|&u| matches!(u, 0x09 | 0x0A | 0x0C | 0x0D | 0x20)))
    }
    // "…an HTML element with local name in formattable block names and no descendant that is a prohibited paragraph child".
    pub(crate) fn is_formatted_block(&self, id: NodeId) -> bool {
        self.is_html(id, &FORMATTABLE_BLOCKS) && !self.has_descendant(id, |t, d| t.is_prohibited(d))
    }
    // The block `formatBlock` would find `node` in — a list's item in the block that
    // holds the list, though that holds more than a paragraph may (Chrome, Firefox and web-platform-tests).
    fn formatted_block(&self, node: NodeId) -> Option<NodeId> {
        let (mut at, mut listed) = (node, false);
        while !self.is_html(at, &FORMATTABLE_BLOCKS) {
            let parent = self.arena.parent_of(at).filter(|&p| self.is_editable(p) && self.in_same_host(at, p))?;
            listed = self.is_html(at, &["ol", "ul"]);
            at = parent;
        }
        Some(at).filter(|&at| self.is_editable(at) && (listed || self.is_formatted_block(at)))
    }
    // The names of the blocks `formatBlock` finds the nodes in, "" for none — "dl" for terms and descriptions of one list
    // (Chrome, Firefox and web-platform-tests).
    pub(crate) fn block_names(&self, nodes: &[NodeId]) -> Vec<String> {
        let blocks: Vec<Option<NodeId>> = nodes.iter().map(|&n| self.formatted_block(n)).collect();
        let name = |n: Option<NodeId>| n.and_then(|n| self.arena.get(n)).map_or_else(String::new, |n| n.local_name.to_string());
        let names: Vec<String> = blocks.iter().map(|&n| name(n)).collect();
        let list = |n: Option<NodeId>| n.filter(|&n| self.is_html(n, &["dt", "dd"])).and_then(|n| self.arena.parent_of(n));
        let first = blocks.first().and_then(|&n| list(n));
        if first.is_some() && blocks.iter().all(|&n| list(n) == first) && names.windows(2).any(|pair| pair[0] != pair[1]) {
            return vec![name(first)];
        }
        names
    }
}

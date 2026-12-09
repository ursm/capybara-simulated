// `document.queryCommandIndeterm`, `queryCommandState` and `queryCommandValue` (the execCommand draft, "Methods to query
// and execute commands" and each command's Indeterminate / State / Value): what the document's active range — its
// selection's — shows of a command. The inline formatting commands are read off the nodes the range effectively
// contains, each one's EFFECTIVE COMMAND VALUE the resolved value of the command's CSS property (or, for the two
// scripts and the two decorations, what its ancestors make of it) — so a `<b>`, a `font-weight: bold` span and a rule of
// a style sheet all read as bold, whichever of them a command made. The alignments are read off the blocks of the
// block-extended range, the two lists off its list state. A command the draft gives none of the three answers false or
// the empty string, as does any with no active range.
//
// Not here: the state and value OVERRIDES a command sets on a collapsed selection for the typing that follows (the
// engine's formatting commands make none), `formatBlock`'s value, and the two commands that are a document's settings
// and no edit — `styleWithCSS` and `defaultParagraphSeparator`, which the engine does not carry out.

use std::collections::HashMap;

use crate::dom::{NodeId, NodeKind, RealmArena};
use crate::style::StyleEngine;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    crate::dom::register(scope, ns, "commandQuery", command_query_op, context_id);
}

type Point = (NodeId, u32);
type Range = (Point, Point);

// How a command's three answers are worked out.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Reads {
    // An inline command with activated values: its property, and the values that are its state.
    Activated(&'static str, &'static [&'static str]),
    // A standard inline value command: its property.
    Value(&'static str),
    // `fontSize`: the legacy font size of its pixels.
    FontSize,
    // An alignment.
    Align(&'static str),
    // A list: "ol" or "ul".
    List(&'static str),
    // `formatBlock`: the formattable block the selection is in.
    Block,
}
// (…of the commands `execCommand` carries out alone — editing_commands.rs `command_support` — so that what
// `queryCommandSupported` says of a command and whether it answers here are one table)
fn reads(command: &str) -> Option<Reads> {
    crate::editing_commands::command_support(command)?;
    Some(match command.to_ascii_lowercase().as_str() {
        "bold" => Reads::Activated("font-weight", &["bold", "600", "700", "800", "900"]),
        "italic" => Reads::Activated("font-style", &["italic", "oblique"]),
        "strikethrough" => Reads::Activated("line-through", &["line-through"]),
        "underline" => Reads::Activated("underline", &["underline"]),
        "subscript" => Reads::Activated("subscript", &["subscript"]),
        "superscript" => Reads::Activated("superscript", &["superscript"]),
        "backcolor" | "hilitecolor" => Reads::Value("background-color"),
        "fontname" => Reads::Value("font-family"),
        "forecolor" => Reads::Value("color"),
        "fontsize" => Reads::FontSize,
        "justifycenter" => Reads::Align("center"),
        "justifyfull" => Reads::Align("justify"),
        "justifyleft" => Reads::Align("left"),
        "justifyright" => Reads::Align("right"),
        "insertorderedlist" => Reads::List("ol"),
        "insertunorderedlist" => Reads::List("ul"),
        "formatblock" => Reads::Block,
        _ => return None,
    })
}

// What is asked of a command.
const INDETERM: u32 = 0;
const STATE: u32 = 1;
const VALUE: u32 = 2;

// The tree the answers are read from, and the styles — a node's `display` kept, asked for again and again.
struct Query<'a> {
    engine: &'a mut StyleEngine,
    arena: &'a RealmArena,
    now: f64,
    kept: Kept,
}
// What the queries of one selection found, kept for as long as nothing they read can have moved — the realm's
// generations (rendered.rs `Answered`'s) and the range asked of: each node's `display` and whether it is displayed at
// all, the formattable nodes the range effectively contains, and every answer given. A toolbar asks a dozen commands
// of the one selection, and asks them again at each `selectionchange`: over a document selected whole, each would walk
// it all.
#[derive(Default)]
pub(crate) struct Kept {
    key: Option<([u32; 5], Range)>,
    displays: HashMap<NodeId, String>,
    hidden: HashMap<NodeId, bool>,
    formattable: Option<Vec<NodeId>>,
    answers: HashMap<(Reads, u32), Answer>,
}
impl Kept {
    // …taken from the realm's arena for a query of `range`, emptied where the generations or the range moved, and
    // given back after it (`command_query_op`).
    fn take(arena: &mut RealmArena, range: Range) -> Kept {
        let g = &arena.generations;
        let key = ([crate::dom::GEN_SETTLE, crate::dom::GEN_CASCADE, crate::dom::GEN_STYLE_STATE, crate::dom::GEN_TREE, crate::dom::GEN_DIRTY].map(|w| g.get(w)), range);
        let kept = std::mem::take(&mut arena.command_reads);
        if kept.key == Some(key) { kept } else { Kept { key: Some(key), ..Kept::default() } }
    }
}

impl Query<'_> {
    fn css(&mut self, id: NodeId, property: &str) -> String {
        match crate::resolved::resolved_value(self.engine, self.arena, id, None, property, true, self.now) {
            crate::resolved::Resolved::Value(v) => v,
            _ => String::new(),
        }
    }
    fn display(&mut self, id: NodeId) -> String {
        if let Some(d) = self.kept.displays.get(&id) {
            return d.clone();
        }
        let d = self.css(id, "display");
        self.kept.displays.insert(id, d.clone());
        d
    }
    fn kind(&self, id: NodeId) -> Option<NodeKind> {
        self.arena.get(id).map(|n| n.kind)
    }
    fn is_text(&self, id: NodeId) -> bool {
        self.kind(id) == Some(NodeKind::Text)
    }
    fn is_html(&self, id: NodeId, names: &[&str]) -> bool {
        self.arena.get(id).is_some_and(|n| n.kind == NodeKind::Element && n.is_html() && names.contains(&&*n.local_name))
    }
    fn parent_is_html(&self, id: NodeId, names: &[&str]) -> bool {
        self.arena.parent_of(id).is_some_and(|p| self.is_html(p, names))
    }
    fn children(&self, id: NodeId) -> &[NodeId] {
        self.arena.get(id).map_or(&[], |n| &n.children[..])
    }
    fn length(&self, id: NodeId) -> u32 {
        crate::range_contents::node_length(self.arena, id)
    }
    // The next node in tree order; the next that is not a descendant; the one before.
    fn next(&self, id: NodeId) -> Option<NodeId> {
        self.children(id).first().copied().or_else(|| self.next_after(id))
    }
    fn next_after(&self, id: NodeId) -> Option<NodeId> {
        std::iter::successors(Some(id), |&n| self.arena.parent_of(n)).find_map(|n| {
            let parent = self.arena.parent_of(n)?;
            self.children(parent).get(self.arena.child_index(n) + 1).copied()
        })
    }
    fn previous(&self, id: NodeId) -> Option<NodeId> {
        let parent = self.arena.parent_of(id)?;
        let index = self.arena.child_index(id);
        if index == 0 {
            return Some(parent);
        }
        let mut at = self.children(parent)[index - 1];
        while let Some(&last) = self.children(at).last() {
            at = last;
        }
        Some(at)
    }

    // "A block node is either an Element whose "display" property does not have resolved value "inline",
    // "inline-block", "inline-table", or "none", or a document, or a DocumentFragment."
    fn is_block(&mut self, id: NodeId) -> bool {
        match self.kind(id) {
            Some(NodeKind::Element) => !matches!(self.display(id).as_str(), "inline" | "inline-block" | "inline-table" | "none"),
            Some(NodeKind::Document | NodeKind::Fragment) => true,
            _ => false,
        }
    }
    // "Something is editable if it is a node; it is not an editing host; it does not have a contenteditable attribute
    // set to the false state; its parent is an editing host or editable; and …" — in an editing host, and not one.
    fn is_editable(&self, id: NodeId) -> bool {
        let element = if self.arena.is_element(id) { Some(id) } else { self.arena.parent_of(id) };
        element.and_then(|el| self.arena.editing_host(el)).is_some_and(|host| host != id)
    }
    // "A whitespace node is either a Text node whose data is the empty string; or a Text node whose data consists only
    // of one or more tabs, line feeds, carriage returns, and/or spaces, and whose parent is an Element whose resolved
    // value for "white-space" is "normal" or "nowrap"; or … (no line feed) … "pre-line"."
    fn is_whitespace(&mut self, id: NodeId) -> bool {
        let Some(n) = self.arena.get(id).filter(|n| n.kind == NodeKind::Text) else { return false };
        if n.data.is_empty() {
            return true;
        }
        let blank = |with_lf: bool| n.data.iter().all(|&u| matches!(u, 0x09 | 0x0D | 0x20) || (with_lf && u == 0x0A));
        if !blank(true) {
            return false;
        }
        let Some(parent) = self.arena.parent_of(id).filter(|&p| self.arena.is_element(p)) else { return false };
        match self.css(parent, "white-space").as_str() {
            "normal" | "nowrap" => true,
            "pre-line" => blank(false),
            _ => false,
        }
    }
    // "A collapsed whitespace node": a whitespace node that shows nothing — empty; with no parent; in what is not
    // displayed; or with a block's edge or a `br` before it or after it in its block, no text or image between.
    fn is_collapsed_whitespace(&mut self, id: NodeId) -> bool {
        if !self.is_whitespace(id) {
            return false;
        }
        if self.arena.get(id).is_some_and(|n| n.data.is_empty()) {
            return true;
        }
        let Some(mut ancestor) = self.arena.parent_of(id) else { return true };
        if self.undisplayed(ancestor) {
            return true;
        }
        while !self.is_block(ancestor) {
            let Some(parent) = self.arena.parent_of(ancestor) else { break };
            ancestor = parent;
        }
        let mut reference = id;
        while reference != ancestor {
            let Some(previous) = self.previous(reference) else { break };
            reference = previous;
            if self.is_block(reference) || self.is_html(reference, &["br"]) {
                return true;
            }
            if (self.is_text(reference) && !self.is_whitespace(reference)) || self.is_html(reference, &["img"]) {
                break;
            }
        }
        // (…forward as far as the node after the block, which is looked at too: the draft's own loop)
        let stop = self.next_after(ancestor);
        let mut reference = id;
        loop {
            let Some(next) = self.next(reference) else { return false };
            if self.is_block(next) || self.is_html(next, &["br"]) {
                return true;
            }
            if (self.is_text(next) && !self.is_whitespace(next)) || self.is_html(next, &["img"]) || Some(next) == stop {
                return false;
            }
            reference = next;
        }
    }
    // Whether `id` or an ancestor of it is an Element whose `display` is "none".
    // (…kept per node, an ancestor's answer its descendants' — each node of a deep chain asked once)
    fn undisplayed(&mut self, id: NodeId) -> bool {
        let mut chain = Vec::new();
        let mut hidden = false;
        let mut at = Some(id);
        while let Some(n) = at {
            if let Some(&known) = self.kept.hidden.get(&n) {
                hidden = known;
                break;
            }
            chain.push(n);
            at = self.arena.parent_of(n);
        }
        for n in chain.into_iter().rev() {
            hidden = hidden || (self.arena.is_element(n) && self.display(n) == "none");
            self.kept.hidden.insert(n, hidden);
        }
        hidden
    }
    // "An extraneous line break is a br that has no visual effect, in that removing it from the DOM would not change
    // layout, except that a br that is the sole child of an li is not extraneous": one that ends its block's last line
    // — nothing shown after it before the block ends or another begins — and that line holds something before it.
    fn is_extraneous_line_break(&mut self, br: NodeId) -> bool {
        if !self.is_html(br, &["br"]) {
            return false;
        }
        let Some(parent) = self.arena.parent_of(br) else { return false };
        if self.is_html(parent, &["li"]) && self.children(parent).len() == 1 {
            return false;
        }
        let mut block = parent;
        while !self.is_block(block) {
            let Some(up) = self.arena.parent_of(block) else { break };
            block = up;
        }
        let stop = self.next_after(block);
        let mut at = self.next_after(br);
        while let Some(n) = at.filter(|&n| Some(n) != stop) {
            if self.is_block(n) {
                break;
            }
            if self.is_html(n, &["br", "img"]) || (self.is_text(n) && !self.is_collapsed_whitespace(n)) {
                return false;
            }
            at = self.next(n);
        }
        let mut at = br;
        while let Some(n) = self.previous(at).filter(|&n| n != block) {
            if self.is_html(n, &["br"]) || (self.is_block(n) && !crate::ranges::contains(self.arena, n, br)) {
                return false;
            }
            if self.is_html(n, &["img"]) || (self.is_text(n) && !self.is_collapsed_whitespace(n)) {
                return true;
            }
            at = n;
        }
        false
    }
    // "Something is visible if it is a node that either is a block node, or a Text node that is not a collapsed
    // whitespace node, or an img, or a br that is not an extraneous line break, or any node with a visible descendant;
    // excluding any node with an inclusive ancestor Element whose "display" property has resolved value "none"."
    fn is_visible(&mut self, id: NodeId) -> bool {
        !self.undisplayed(id) && self.shows(id)
    }
    // (…`id` or a descendant of it, none looked at beneath what is not displayed — a walk, not a recursion: a tree
    // may be deeper than the stack)
    fn shows(&mut self, id: NodeId) -> bool {
        let stop = self.next_after(id);
        let mut at = Some(id);
        while let Some(n) = at.filter(|&n| Some(n) != stop) {
            if self.arena.is_element(n) && self.display(n) == "none" {
                at = self.next_after(n);
                continue;
            }
            if self.is_block(n) || (self.is_text(n) && !self.is_collapsed_whitespace(n)) || self.is_html(n, &["img"]) {
                return true;
            }
            if self.is_html(n, &["br"]) && !self.is_extraneous_line_break(n) {
                return true;
            }
            at = self.next(n);
        }
        false
    }
    // "A formattable node is an editable visible node that is either a Text node, an img, or a br."
    fn is_formattable(&mut self, id: NodeId) -> bool {
        (self.is_text(id) || self.is_html(id, &["img", "br"])) && self.is_editable(id) && self.is_visible(id)
    }

    // "A node node is contained in a live range range if node's root is range's root, and (node, 0) is after range's
    // start, and (node, node's length) is before range's end."
    fn is_contained(&self, id: NodeId, (start, end): Range) -> bool {
        use std::cmp::Ordering::{Greater, Less};
        crate::ranges::compare_points(self.arena, (id, 0), start) == Some(Greater) && crate::ranges::compare_points(self.arena, (id, self.length(id)), end) == Some(Less)
    }
    // "A node is effectively contained in a range if the range is not collapsed, and at least one of the following
    // holds: …" — contained; the start's or the end's Text node where the range takes some of it; or a node all of whose
    // children are, the range cutting no Text of it short.
    fn is_effectively_contained(&self, id: NodeId, range: Range) -> bool {
        let (start, end) = range;
        if start == end {
            return false;
        }
        if self.is_contained(id, range) {
            return true;
        }
        if id == start.0 && self.is_text(id) && self.length(id) != start.1 {
            return true;
        }
        if id == end.0 && self.is_text(id) && end.1 != 0 {
            return true;
        }
        let inside = |node: NodeId| node != id && crate::ranges::contains(self.arena, id, node);
        !self.children(id).is_empty()
            && self.children(id).iter().all(|&c| self.is_effectively_contained(c, range))
            && (!inside(start.0) || !self.is_text(start.0) || start.1 == 0)
            && (!inside(end.0) || !self.is_text(end.0) || end.1 == self.length(end.0))
    }
    // The first node at or after the range's start that it may contain — the child at an element's offset, a Text
    // start itself — and the first after its end: none before the one or from the other on is contained, effectively
    // or not, so a walk between the two looks at the range's own nodes and not at its containers' other children.
    fn span(&self, (start, end): Range) -> (Option<NodeId>, Option<NodeId>) {
        let from = |(node, offset): Point| self.children(node).get(offset as usize).copied().or_else(|| self.next_after(node));
        let first = if self.is_text(start.0) { Some(start.0) } else { from(start) };
        let stop = if self.is_text(end.0) { self.next_after(end.0) } else { from(end) };
        (first, stop)
    }
    // The formattable nodes effectively contained in the range, in tree order (a formattable node has no children, so
    // none is a container of the range's).
    fn formattable_in(&mut self, range: Range) -> Vec<NodeId> {
        if range.0 == range.1 {
            return Vec::new();
        }
        if let Some(found) = &self.kept.formattable {
            return found.clone();
        }
        let (first, stop) = self.span(range);
        let mut found = Vec::new();
        let mut at = first;
        while let Some(n) = at.filter(|&n| Some(n) != stop) {
            if self.is_effectively_contained(n, range) && self.is_formattable(n) {
                found.push(n);
            }
            at = self.next(n);
        }
        self.kept.formattable = Some(found.clone());
        found
    }

    // The "effective command value" of a node for a command, the command given by what its answers read
    // (`Reads::Activated`'s or `Value`'s property; the scripts and the decorations by name).
    fn effective_value(&mut self, node: NodeId, property: &str) -> Option<String> {
        let mut node = if self.arena.is_element(node) { node } else { self.arena.parent_of(node).filter(|&p| self.arena.is_element(p))? };
        let parent_element = |q: &Self, n: NodeId| q.arena.parent_of(n).filter(|&p| q.arena.is_element(p));
        match property {
            // "While the resolved value of "background-color" on node is any fully transparent value, and node's parent
            // is an Element, set node to its parent."
            "background-color" => {
                loop {
                    let color = self.css(node, property);
                    let transparent = matches!(color.as_str(), "" | "transparent" | "rgba(0, 0, 0, 0)");
                    match parent_element(self, node).filter(|_| transparent) {
                        Some(parent) => node = parent,
                        None => return Some(color),
                    }
                }
            }
            // "…affected by subscript / superscript: While node is an inline node: if node is a sub / a sup, …"
            "subscript" | "superscript" => {
                let (mut sub, mut sup) = (false, false);
                let mut at = Some(node);
                while let Some(n) = at.filter(|&n| !self.is_block(n)) {
                    sub |= self.is_html(n, &["sub"]);
                    sup |= self.is_html(n, &["sup"]);
                    at = self.arena.parent_of(n);
                }
                match (sub, sup) {
                    (true, true) => Some("mixed".to_owned()),
                    (true, false) => Some("subscript".to_owned()),
                    (false, true) => Some("superscript".to_owned()),
                    _ => None,
                }
            }
            // "If the "text-decoration" property of node or any of its ancestors has resolved value containing …"
            "line-through" | "underline" => {
                let mut at = Some(node);
                while let Some(n) = at {
                    if self.css(n, "text-decoration-line").split(' ').any(|line| line == property) {
                        return Some(property.to_owned());
                    }
                    at = parent_element(self, n);
                }
                None
            }
            _ => Some(self.css(node, property)),
        }
    }

    // "The alignment value of a node": its nearest inclusive ancestor Element that is not inline or undisplayed, and
    // that one's `text-align` — "start" and "end" by its direction.
    fn alignment(&mut self, node: NodeId) -> &'static str {
        let mut at = Some(node);
        while let Some(n) = at.filter(|&n| !self.arena.is_element(n) || matches!(self.display(n).as_str(), "inline" | "none")) {
            at = self.arena.parent_of(n);
        }
        let Some(el) = at.filter(|&n| self.arena.is_element(n)) else { return "left" };
        let ltr = self.css(el, "direction") != "rtl";
        match self.css(el, "text-align").trim_start_matches("-moz-").trim_start_matches("-webkit-") {
            "start" | "auto" => if ltr { "left" } else { "right" },
            "end" => if ltr { "right" } else { "left" },
            "center" => "center",
            "justify" => "justify",
            "right" => "right",
            _ => "left",
        }
    }

    // "A boundary point (node, offset) is a block start point if either node's parent is null and offset is zero; or
    // node has a child with index offset − 1, and that child is either a visible block node or a visible br" — and a
    // block end point likewise of the child after it, a visible block node.
    fn block_start(&mut self, (node, offset): Point) -> bool {
        if self.arena.parent_of(node).is_none() && offset == 0 {
            return true;
        }
        let Some(&child) = offset.checked_sub(1).and_then(|i| self.children(node).get(i as usize)) else { return false };
        self.is_visible(child) && (self.is_block(child) || self.is_html(child, &["br"]))
    }
    fn block_end(&mut self, (node, offset): Point) -> bool {
        if self.arena.parent_of(node).is_none() && offset == self.length(node) {
            return true;
        }
        let Some(&child) = self.children(node).get(offset as usize) else { return false };
        self.is_visible(child) && self.is_block(child)
    }
    // "Block-extend a range": out to the block boundary points round it — an `li` holding an end taken whole.
    fn block_extend(&mut self, (start, end): Range) -> Range {
        let li_of = |q: &Self, node: NodeId| std::iter::successors(Some(node), |&n| q.arena.parent_of(n)).filter(|&n| q.is_html(n, &["li"])).last();
        let before = |q: &Self, node: NodeId| q.arena.parent_of(node).map(|p| (p, q.arena.child_index(node) as u32));
        let mut s = li_of(self, start.0).and_then(|li| before(self, li)).unwrap_or(start);
        if !self.block_start(s) {
            loop {
                s = match s {
                    (node, 0) => match before(self, node) {
                        Some(p) => p,
                        None => break,
                    },
                    (node, offset) => (node, offset - 1),
                };
                if self.block_start(s) || self.block_end(s) {
                    break;
                }
            }
        }
        while let Some(p) = before(self, s.0).filter(|_| s.1 == 0) {
            s = p;
        }
        let after = |q: &Self, node: NodeId| before(q, node).map(|(p, i)| (p, i + 1));
        let mut e = li_of(self, end.0).and_then(|li| after(self, li)).unwrap_or(end);
        if !self.block_end(e) {
            loop {
                e = if e.1 == self.length(e.0) {
                    match after(self, e.0) {
                        Some(p) => p,
                        None => break,
                    }
                } else {
                    (e.0, e.1 + 1)
                };
                if self.block_start(e) || self.block_end(e) {
                    break;
                }
            }
        }
        while let Some(p) = after(self, e.0).filter(|_| e.1 == self.length(e.0)) {
            e = p;
        }
        (s, e)
    }
    // The nodes contained in the range that `keep` keeps — `outermost`: none of them a descendant of one before it.
    fn contained_in(&mut self, range: Range, mut keep: impl FnMut(&mut Self, NodeId) -> bool, outermost: bool) -> Vec<NodeId> {
        let (first, stop) = self.span(range);
        let mut found = Vec::new();
        let mut at = first;
        while let Some(n) = at.filter(|&n| Some(n) != stop) {
            if self.is_contained(n, range) && keep(self, n) {
                found.push(n);
                if outermost {
                    at = self.next_after(n);
                    continue;
                }
            }
            at = self.next(n);
        }
        found
    }

    // The visible editable nodes with no children that the block-extended range contains: what an alignment is read of.
    fn aligned(&mut self, range: Range) -> Vec<NodeId> {
        let extended = self.block_extend(range);
        self.contained_in(extended, |q, n| q.children(n).is_empty() && q.is_editable(n) && q.is_visible(n), false)
    }

    // `formatBlock`'s reading of a node: "While node's parent is editable and in the same editing host as node, and node
    // is not an HTML element whose local name is a formattable block name, set node to its parent. If node is an
    // editable HTML element whose local name is a formattable block name, and node is not the ancestor of a prohibited
    // paragraph child, return node's local name" — else the empty string.
    fn block_name(&mut self, mut node: NodeId) -> &'static str {
        let names = &crate::editing_commands::FORMATTABLE_BLOCKS;
        while !self.is_html(node, names) {
            match self.arena.parent_of(node).filter(|&p| self.is_editable(p)) {
                Some(parent) => node = parent,
                None => return "",
            }
        }
        let name = names.iter().copied().find(|&b| self.is_html(node, &[b])).unwrap_or("");
        let end = self.next_after(node);
        let mut at = self.next(node);
        while let Some(n) = at.filter(|&n| Some(n) != end) {
            if self.is_html(n, &PROHIBITED_PARAGRAPH_CHILDREN) {
                return "";
            }
            at = self.next(n);
        }
        if self.is_editable(node) { name } else { "" }
    }
    // The nodes `formatBlock` is read of: "all visible editable nodes that are contained in new range and have no
    // children", the range block-extended.
    fn block_names(&mut self, range: Range) -> (Range, Vec<NodeId>) {
        let extended = self.block_extend(range);
        (extended, self.contained_in(extended, |q, n| q.children(n).is_empty() && q.is_editable(n) && q.is_visible(n), false))
    }

    // "The selection's list state": of the block-extended range, the editable nodes that are lists, children of
    // lists, or what a list item may hold — "ol" or "ul" where all are of the one kind, "mixed" where both kinds are
    // there, "mixed ol" / "mixed ul" where one is among what is no list's, "none" otherwise.
    fn list_state(&mut self, range: Range) -> &'static str {
        let extended = self.block_extend(range);
        let nodes = self.contained_in(
            extended,
            |q, n| q.is_editable(n) && !q.is_indentation(n) && (q.is_html(n, &["ol", "ul"]) || q.parent_is_html(n, &["ol", "ul"]) || q.allowed_in_li(n)),
            true,
        );
        if nodes.is_empty() {
            return "none";
        }
        let of = |q: &Self, n: NodeId, list: &str| {
            q.is_html(n, &[list]) || q.parent_is_html(n, &[list]) || (q.parent_is_html(n, &["li"]) && q.arena.parent_of(n).is_some_and(|li| q.parent_is_html(li, &[list])))
        };
        let holds = |q: &Self, n: NodeId, list: &str| {
            let stop = q.next_after(n);
            let mut at = q.next(n).filter(|&d| Some(d) != stop);
            while let Some(d) = at {
                if q.is_html(d, &[list]) {
                    return true;
                }
                at = q.next(d).filter(|&d| Some(d) != stop);
            }
            false
        };
        for (list, other) in [("ol", "ul"), ("ul", "ol")] {
            if nodes.iter().all(|&n| of(self, n, list)) && !nodes.iter().any(|&n| self.is_html(n, &[other]) || holds(self, n, other)) {
                return list;
            }
        }
        let has = |q: &Self, list: &str| nodes.iter().any(|&n| of(q, n, list) || holds(q, n, list));
        match (has(self, "ol"), has(self, "ul")) {
            (true, true) => "mixed",
            (true, false) => "mixed ol",
            (false, true) => "mixed ul",
            _ => "none",
        }
    }
    // "An indentation element is either a blockquote, or a div that has a style attribute that sets "margin" or some
    // subproperty of it."
    fn is_indentation(&self, id: NodeId) -> bool {
        self.is_html(id, &["blockquote"])
            || (self.is_html(id, &["div"]) && self.arena.get(id).and_then(|n| n.plain_attr("style")).is_some_and(|s| s.to_ascii_lowercase().contains("margin")))
    }
    // "An allowed child" of an `li` (the draft's table, for an `li` parent): a Text node; no other character data, no
    // document, fragment or doctype; an HTML element that is none a list item cannot hold.
    fn allowed_in_li(&self, id: NodeId) -> bool {
        const NEVER: [&str; 15] = ["body", "caption", "col", "colgroup", "frame", "frameset", "head", "html", "tbody", "td", "tfoot", "th", "thead", "tr", "li"];
        const OTHERS: [&str; 2] = ["dd", "dt"];
        match self.kind(id) {
            Some(NodeKind::Text) => true,
            Some(NodeKind::Element) => !self.is_html(id, &NEVER) && !self.is_html(id, &OTHERS),
            _ => false,
        }
    }
}

// "The legacy font size for an integer pixel size": the `<font size>` whose size it is nearest below — 1 to 7, of
// x-small … xxx-large (10, 13, 16, 18, 24, 32, 48 pixels), each taking sizes up to halfway to the next.
// "A prohibited paragraph child name" (execCommand draft).
const PROHIBITED_PARAGRAPH_CHILDREN: [&str; 46] = [
    "address", "article", "aside", "blockquote", "caption", "center", "col", "colgroup", "dd", "details", "dir", "div", "dl", "dt",
    "fieldset", "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hgroup", "hr", "li", "listing",
    "menu", "nav", "ol", "p", "plaintext", "pre", "section", "summary", "table", "tbody", "td", "tfoot", "th", "thead", "tr", "ul"
];
fn legacy_font_size(pixels: f64) -> u32 {
    const SIZES: [f64; 7] = [10.0, 13.0, 16.0, 18.0, 24.0, 32.0, 48.0];
    (1..7).find(|&size| pixels < (SIZES[size - 1] + SIZES[size]) / 2.0).unwrap_or(7) as u32
}

// What a query answers: a boolean (indeterminate, state) or a value.
#[derive(Clone, Debug, PartialEq)]
enum Answer {
    Flag(bool),
    Text(String),
}

fn query(q: &mut Query<'_>, reads: Reads, what: u32, range: Range) -> Answer {
    match reads {
        Reads::Activated(property, values) => {
            let on = |q: &mut Query<'_>, n: NodeId| q.effective_value(n, property).is_some_and(|v| values.contains(&v.as_str()));
            let nodes = q.formattable_in(range);
            let states: Vec<bool> = nodes.iter().map(|&n| on(q, n)).collect();
            // (…a script's is indeterminate too where a node is under both a `sub` and a `sup`: "mixed")
            let mixed = matches!(property, "subscript" | "superscript") && nodes.iter().any(|&n| q.effective_value(n, property).as_deref() == Some("mixed"));
            match what {
                INDETERM => Answer::Flag(mixed || (states.contains(&true) && states.contains(&false))),
                // ("…or if there is no such node, the effective command value of the active range's start node is one of
                // the given values": a selection outside every editing host holds no formattable node, so one in a `<b>`
                // there is bold — the draft's words; Chrome and Firefox answer false where nothing is editable)
                STATE => Answer::Flag(if states.is_empty() { on(q, range.0 .0) } else { !states.contains(&false) }),
                _ => Answer::Text(String::new()),
            }
        }
        Reads::Value(_) | Reads::FontSize if what != STATE => {
            let property = match reads {
                Reads::Value(property) => property,
                _ => "font-size",
            };
            let nodes = q.formattable_in(range);
            // ("If a command is a standard inline value command, it is indeterminate if among formattable nodes that are
            // effectively contained in the active range, there are two that have distinct effective command values" —
            // `backColor`'s, a node's own background or the nearest ancestor's that has one, among them; Chrome and
            // Firefox call no `backColor` indeterminate, Firefox a `fontSize`)
            if what == INDETERM {
                let values: Vec<Option<String>> = nodes.iter().map(|&n| q.effective_value(n, property)).collect();
                return Answer::Flag(values.windows(2).any(|pair| pair[0] != pair[1]));
            }
            let value = q.effective_value(nodes.first().copied().unwrap_or(range.0 .0), property).unwrap_or_default();
            if reads == Reads::FontSize {
                let pixels = value.trim_end_matches("px").parse::<f64>().map(f64::trunc);
                return Answer::Text(pixels.map_or_else(|_| String::new(), |p| legacy_font_size(p).to_string()));
            }
            Answer::Text(value)
        }
        Reads::Value(_) | Reads::FontSize => Answer::Flag(false),
        Reads::Align(alignment) => {
            let nodes = q.aligned(range);
            let values: Vec<&str> = nodes.iter().map(|&n| q.alignment(n)).collect();
            match what {
                INDETERM => Answer::Flag(values.contains(&alignment) && values.iter().any(|&v| v != alignment)),
                // ("Return true if there is at least one visible editable node that is contained in the result and has no
                // children, and all such nodes have alignment value "left"": false, then, where nothing is editable —
                // Chrome and Firefox answer `justifyLeft` true there)
                STATE => Answer::Flag(!values.is_empty() && values.iter().all(|&v| v == alignment)),
                _ => Answer::Text(values.first().copied().unwrap_or("left").to_owned()),
            }
        }
        Reads::Block => {
            let (extended, nodes) = q.block_names(range);
            match what {
                // ("If type is null, set type to current type. Otherwise, if type does not equal current type, return true.")
                INDETERM => {
                    let names: Vec<&str> = nodes.iter().map(|&n| q.block_name(n)).collect();
                    Answer::Flag(names.windows(2).any(|pair| pair[0] != pair[1]))
                }
                STATE => Answer::Flag(false),
                // ("Let node be the first visible editable node that is contained in new range and has no children. If
                // there is no such node, return the empty string." — the range's own start node where the range holds
                // none, a caret in an empty block: Chrome's and Firefox's "p" there)
                _ => Answer::Text(q.block_name(nodes.first().copied().unwrap_or(extended.0 .0)).to_owned()),
            }
        }
        Reads::List(list) => {
            let state = q.list_state(range);
            match what {
                INDETERM => Answer::Flag(state == "mixed" || (state.starts_with("mixed ") && state.ends_with(list))),
                STATE => Answer::Flag(state == list),
                _ => Answer::Text(String::new()),
            }
        }
    }
}
// __dom.commandQuery(what, command, selection | null, focused | -1) -> `queryCommandIndeterm` (INDETERM), `queryCommandState` (STATE)
// or `queryCommandValue` (VALUE) of `command`, by the document's selection: a boolean, or the value — false and the empty
// string for a command with none, and with no active range.
fn command_query_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let what = args.get(0).uint32_value(scope).unwrap_or(STATE);
    let none = |scope: &mut v8::PinScope<'_, '_>, rv: &mut v8::ReturnValue<'_, v8::Value>| {
        if what == VALUE {
            rv.set(v8::String::empty(scope).into());
        } else {
            rv.set_bool(false);
        }
    };
    let command = args.get(1).to_rust_string_lossy(scope);
    let cid = crate::dom::realm_id(scope, &args);
    let range = crate::selection::caret_points(scope, cid, args.get(2)).1.map(|[start, end]| (start, end));
    // (…none while a text control is focused: the document's selection is not what a command there acts on — its own
    // is, which is no range of nodes; Firefox answers so, Chrome reads the control's own style)
    let in_control = crate::dom::nid_arg(scope, &args, 3).is_some_and(|focused| {
        let arena = crate::dom::realm(scope, cid);
        arena.get(focused).is_some_and(|n| n.is_html_named("textarea") || (n.is_html_named("input") && arena.selection_applies(n, false)))
    });
    let (Some(reads), Some(range), false) = (reads(&command), range, in_control) else { return none(scope, &mut rv) };
    let mut kept = Kept::take(crate::dom::realm(scope, cid), range);
    let answer = match kept.answers.get(&(reads, what)) {
        Some(answer) => Some(answer.clone()),
        None => crate::rendered::with_engine(scope, &args, |engine, arena, now| {
            let mut q = Query { engine, arena, now, kept: std::mem::take(&mut kept) };
            let answer = query(&mut q, reads, what, range);
            kept = q.kept;
            kept.answers.insert((reads, what), answer.clone());
            answer
        }),
    };
    crate::dom::realm(scope, cid).command_reads = kept;
    match answer {
        Some(Answer::Flag(flag)) => rv.set_bool(flag),
        Some(Answer::Text(text)) => rv.set(v8::String::new(scope, &text).map_or_else(|| v8::String::empty(scope).into(), Into::into)),
        None => none(scope, &mut rv),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_font_sizes_take_up_to_halfway_to_the_next() {
        assert_eq!([9.0, 10.0, 11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 17.0, 20.0, 21.0, 27.0, 28.0, 39.0, 40.0, 48.0, 100.0].map(legacy_font_size), [
            1, 1, 1, 2, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 7
        ]);
    }

    #[test]
    fn commands_with_no_state_read_nothing() {
        assert!(reads("insertText").is_none() && reads("delete").is_none());
        assert!(reads("BOLD") == Some(Reads::Activated("font-weight", &["bold", "600", "700", "800", "900"])));
        assert!(reads("fontSize") == Some(Reads::FontSize) && reads("FormatBlock") == Some(Reads::Block));
        assert!(reads("styleWithCSS").is_none() && crate::editing_commands::command_support("styleWithCSS").is_none());
    }
}

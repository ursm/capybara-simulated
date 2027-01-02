// The caret of an editing host as the driver's keys and clicks move it (form-fields.js): a step over one character or
// a word — across the host's text leaves where it crosses a node's edge, never out of the host — the host's first and
// last caret positions, and a double click's word, which runs on across inline leaves of one block. A caret stops at a
// text leaf or at a void element (an image, a `<br>`): the atoms a browser places it beside. (Where the LAID-OUT text
// says — a line's edges, the line above — is text_geometry.rs's.)

use crate::dom::{nid_arg, NodeData, NodeId, NodeKind, RealmArena};
use crate::style::StyleEngine;

pub(crate) const CARET_VOID_TAGS: [&str; 11] = ["audio", "br", "canvas", "embed", "hr", "iframe", "img", "input", "object", "svg", "video"];

// Whether an element is one of them: an `<object>` that shows its fallback is its content instead (`<object>abc</object>`,
// taken back from after it, is `<object>ab</object>`: Chrome, Firefox).
pub(crate) fn caret_void(arena: &RealmArena, n: &NodeData) -> bool {
    CARET_VOID_TAGS.contains(&&*n.local_name) && !(n.is_html_named("object") && shows_fallback_content(arena, n))
}
// …any element, or text that is not CSS white space (an NBSP or an em space is content): one of nothing a caret goes beside.
fn shows_fallback_content(arena: &RealmArena, object: &NodeData) -> bool {
    crate::rendered::object_shows_fallback(object)
        && object.children.iter().filter_map(|&c| arena.get(c)).any(|c| {
            c.kind == NodeKind::Element || (c.kind == NodeKind::Text && c.data.iter().any(|&u| !matches!(u, 0x20 | 0x09 | 0x0A | 0x0D | 0x0C)))
        })
}

// Whether a caret goes beside it, never in it: one of them, or a control.
pub(crate) fn caret_atom(arena: &RealmArena, n: &NodeData) -> bool {
    caret_void(arena, n) || holds_value(n)
}
// …a control whose value's lines are its own, none of the content it is in.
pub(crate) fn holds_value(n: &NodeData) -> bool {
    matches!(&*n.local_name, "input" | "select" | "textarea")
}

// Those that the user agent's sheet gives no box, in a page the engine does not style.
const UNRENDERED_TAGS: [&str; 6] = ["head", "script", "style", "template", "noscript", "title"];
// A replaced element or a control, whose content is no text of the page's.
fn is_widget_tag(tag: &str) -> bool {
    CARET_VOID_TAGS.contains(&tag) || matches!(tag, "select" | "textarea" | "meter" | "progress")
}
fn is_widget(arena: &RealmArena, n: &NodeData) -> bool {
    is_widget_tag(&n.local_name) && (caret_void(arena, n) || !n.is_html_named("object"))
}
fn is_text(n: &NodeData) -> bool {
    n.kind == NodeKind::Text
}

impl RealmArena {
    // The text leaf before (after, with `forward`) `leaf` that its word can run on into: the next one in tree order in
    // its editing host, none past what ends a word — the edge of a box that is not inline-level (a block, a table's
    // cell), a line break, a replaced element or a control, a button's edge from inside it (Firefox; Chrome runs into
    // one backwards alone) — nor in what renders nothing.
    fn text_beside(&self, leaf: NodeId, forward: bool) -> Option<NodeId> {
        let host = self.get(leaf)?.parent.and_then(|e| self.editing_host(e));
        let mut at = leaf;
        loop {
            // (…out of the elements it is the last thing in, to the next sibling)
            let mut next = loop {
                let parent = self.get(at)?.parent?;
                let i = self.child_index(at);
                let siblings = &self.get(parent)?.children;
                match if forward { siblings.get(i + 1) } else { i.checked_sub(1).and_then(|i| siblings.get(i)) } {
                    Some(&sibling) => break sibling,
                    None if Some(parent) == host || self.ends_word(parent) || (self.get(parent).is_some_and(|p| p.is_html_named("button")) && !self.is_boxless(parent)) => return None,
                    None => at = parent,
                }
            };
            // (…and into it, from the side it is come to)
            loop {
                let n = self.get(next)?;
                if is_text(n) {
                    return Some(next);
                }
                at = next;
                let hidden = || crate::style::primary_style(self, next).is_some_and(|s| s.get_box().clone_display().is_none());
                // (…a `display: contents` widget renders nothing: CSS Display 3 §2.5, Chrome, Firefox)
                if n.kind != NodeKind::Element || hidden() || (is_widget_tag(&n.local_name) && self.is_boxless(next)) {
                    break;
                }
                if self.ends_word(next) {
                    return None;
                }
                match if forward { n.children.first() } else { n.children.last() } {
                    Some(&child) => next = child,
                    None => break,
                }
            }
        }
    }
    fn is_boxless(&self, id: NodeId) -> bool {
        crate::style::primary_style(self, id).is_some_and(|s| s.get_box().clone_display().is_contents())
    }
    // …by its `display` where it is styled (`<span style="display:block">` a block, `<div style="display:inline">` none),
    // by its tag where it is not.
    fn ends_word(&self, id: NodeId) -> bool {
        let Some(n) = self.get(id).filter(|n| n.kind == NodeKind::Element) else { return false };
        let widget = match &*n.local_name {
            "br" => false,
            // (…one showing its fallback is its content, of which a `<param>` is none)
            "object" => {
                !crate::rendered::object_shows_fallback(n)
                    || n.children.iter().filter_map(|&c| self.get(c)).all(|c| c.is_html_named("param") || (is_text(c) && c.data.iter().all(|&u| matches!(u, 0x20 | 0x09..=0x0D))))
            }
            "button" => n.children.is_empty(),
            "math" => true,
            tag => is_widget_tag(tag),
        };
        match crate::style::primary_style(self, id) {
            Some(_) if self.is_boxless(id) => false,
            _ if widget => true,
            Some(_) if n.is_html_named("br") => crate::rendered::is_line_break(self, id),
            Some(_) => crate::rendered::is_inline_level(self, id) == Some(false),
            None => n.is_html_named("br") || crate::rendered::is_block_tag(&n.local_name),
        }
    }

    // What a caret passes stepping from (`node`, `offset`) on (back, without `forward`), in its editing host — the
    // document, outside one (`Walk`) — as the style engine has the page at `now`.
    fn walk<'a>(&'a self, engine: &'a mut StyleEngine, now: f64, node: NodeId, offset: u32, forward: bool) -> Option<Walk<'a>> {
        engine.flush(self, now);
        let n = self.get(node)?;
        let element = if n.kind == NodeKind::Element { Some(node) } else { n.parent };
        let host = element.and_then(|e| self.editing_host(e));
        let (at, index, text) = if is_text(n) { (node, 0, Some((node, offset))) } else { (node, offset as usize, None) };
        // (…a page the engine styles — one it does not, a DOMParser's, taken by its tags)
        let styled = element.is_some_and(|e| crate::style::primary_style(self, e).is_some());
        let mut walk = Walk { arena: self, engine, now, styled, host, forward, at, index, text, space_seen: false, ahead: None, into_atom: false, out: false, left_host: false, step: Step::Delete, entered: None, leaving: false };
        walk.entered = walk.beside();
        // (…a space just passed where the place is in white space: what comes of it collapses)
        let behind = is_text(n).then(|| if forward { offset.checked_sub(1) } else { Some(offset) }).flatten();
        walk.space_seen = behind.and_then(|i| n.data.get(i as usize)).is_some_and(|&u| crate::rendered::is_collapsible_ws(u)) && walk.collapses(n.parent);
        Some(walk)
    }

    // ArrowLeft / ArrowRight, and `Selection.modify` by a character: the caret one character back (on, with `forward`)
    // — within its text, else at the next caret stop, as Chrome steps: across an inline edge it takes that stop's first
    // character too (`ab|<b>cd</b>` → `<b>c|d</b>`: the two places either side of the edge are one place on the line, an
    // empty leaf none at all), across a line's end it stops at the stop's edge; an atom (an image) is a stop it passes,
    // and an empty line — a `<br>` ending a line with nothing on it — one it stops on, before that `<br>`: on, the line
    // passed ended just before it; back, the next thing back ends one too (or there is none).
    // (…an inline non-editable island in the host one stop, as a caret moves; stepped into, as a deletion takes it —
    // editing_delete.rs, which deletes it whole or not at all — a character one code point of what a user sees)
    pub(crate) fn caret_step(&self, engine: &mut StyleEngine, now: f64, node: NodeId, offset: u32, forward: bool, step: Step) -> Option<(NodeId, u32)> {
        let mut walk = self.walk(engine, now, node, offset, forward)?;
        walk.step = step;
        self.step_of(walk)
    }
    // …where a deletion steps from a line in a box on another line (an `inline-block`), over the space beside the box: to what
    // is past it.
    pub(crate) fn caret_step_out(&self, engine: &mut StyleEngine, now: f64, node: NodeId, offset: u32, forward: bool) -> Option<(NodeId, u32)> {
        let mut walk = self.walk(engine, now, node, offset, forward)?;
        walk.out = true;
        self.step_of(walk)
    }
    fn step_of(&self, walk: Walk<'_>) -> Option<(NodeId, u32)> {
        let (forward, islands) = (walk.forward, walk.step != Step::Delete);
        let mut line_end = false;
        let mut walk = walk.peekable();
        while let Some(pass) = walk.next() {
            match pass {
                // (…an editing host met from outside one is gone over: a block, its edges lines' ends — Chrome)
                Pass::LineEnd | Pass::Editable => line_end = true,
                Pass::Br { parent, from, .. } if forward && line_end => return Some((parent, from)),
                Pass::Br { parent, to, .. } if !forward && walk.peek().is_none_or(Pass::ends_line) => return Some((parent, to)),
                Pass::Br { .. } => line_end = true,
                Pass::Char { leaf, from, .. } if line_end => return Some((leaf, from)),
                Pass::Char { leaf, from, to, .. } if islands => return Some((leaf, self.cluster_step(leaf, from, to))),
                Pass::Char { leaf, to, .. } => return Some((leaf, to)),
                Pass::Atom { parent, from, to, island } => return Some(self.atom_stop(parent, if line_end { from } else { to }, island && !line_end)),
                Pass::Out { parent, at } => return Some(self.atom_stop(parent, at, true)),
            }
        }
        None
    }
    // Where a step of one character in the text `leaf`, from `from` to `to`, goes to as a caret moves: over all a user sees as
    // the character, the marks on it too (`|é`, an `e` and its accent, is `é|`: Chrome, Firefox).
    fn cluster_step(&self, leaf: NodeId, from: u32, to: u32) -> u32 {
        let data = self.get(leaf).map_or(&[][..], |n| &n.data[..]);
        let marked = data.get(from.min(to) as usize..(from.max(to) as usize + 1).min(data.len())).is_some_and(|near| near.iter().any(|&u| u >= 0x300));
        match (marked, from < to) {
            (false, _) => to,
            (true, true) => crate::text_selection::cluster_after(data, from as usize) as u32,
            (true, false) => crate::text_selection::cluster_before(data, from as usize) as u32,
        }
    }
    // Where a caret at `offset` of the element `node` is drawn, where that is between blocks: the start of the line after it,
    // or the end of the last — what an arrow moves it from (`<p>ab</p>{}<p>xy</p>` to the right is `x|y`: Chrome, Firefox).
    pub(crate) fn between_blocks(&self, engine: &mut StyleEngine, now: f64, node: NodeId, offset: u32) -> Option<(NodeId, u32)> {
        let kids = self.get(node).filter(|n| n.kind == NodeKind::Element).map(|n| &n.children[..])?;
        let block = |k: Option<usize>| k.and_then(|k| kids.get(k)).is_some_and(|&c| crate::rendered::is_inline_level(self, c) == Some(false));
        if !block(Some(offset as usize)) && !block((offset as usize).checked_sub(1)) {
            return None;
        }
        // (…in a list item that shows nothing, which its marker holds open)
        let last = offset as usize >= kids.len();
        let into = |&n: &NodeId| self.get(n).and_then(|d| if last { d.children.last() } else { d.children.first() }.copied()).filter(|&c| self.is_element(c));
        let beside = std::iter::successors(if last { kids.last() } else { kids.get(offset as usize) }.copied(), into).last()?;
        let item = |id| crate::style::primary_style(self, id).is_some_and(|style| crate::walk::is_list_item(self, id, &style));
        if item(beside) && self.get(beside).is_some_and(|n| n.children.iter().all(|&c| crate::editing::blank(self, c))) {
            return Some((beside, 0));
        }
        let mut near = |forward: bool| {
            let mut walk = self.walk(engine, now, node, offset, forward)?.peekable();
            if walk.peek().is_some_and(|pass| !matches!(pass, Pass::LineEnd)) {
                return Some(Err(()));
            }
            walk.find_map(|pass| match pass {
                Pass::Char { leaf, from, .. } => Some((leaf, from)),
                Pass::Br { parent, from, .. } | Pass::Atom { parent, from, .. } => Some((parent, from)),
                Pass::LineEnd | Pass::Editable | Pass::Out { .. } => None,
            }).map(Ok)
        };
        match (near(true), near(false)) {
            (Some(Err(())), _) | (_, Some(Err(()))) => None,
            (after, before) => after.or(before)?.ok(),
        }
    }
    // The stop beside an atom at `parent`'s child index `at` — past a non-editable island (`past_island`), the place in
    // the text that goes on beside it where one does (Chrome and Firefox: past `<span contenteditable=false>abc</span>`
    // into `def`, the caret is at `def`'s start).
    fn atom_stop(&self, parent: NodeId, at: u32, past_island: bool) -> (NodeId, u32) {
        let kids = self.get(parent).map(|n| &n.children[..]).unwrap_or_default();
        let after = kids.get(at as usize).copied().filter(|&c| self.get(c).is_some_and(is_text));
        let before = (at as usize).checked_sub(1).and_then(|i| kids.get(i)).copied().filter(|&c| self.get(c).is_some_and(is_text));
        match (past_island, after, before) {
            (true, Some(text), _) => (text, 0),
            (true, None, Some(text)) => (text, self.get(text).map_or(0, |n| n.data.len() as u32)),
            _ => (parent, at),
        }
    }

    // The first caret position in `root` (the last, with `end`): where focusing an editing host with no selection in it
    // puts the caret (Chrome), and where WebDriver's keys sent to a contenteditable element that does not have focus
    // start, "after any child content". The first character it renders (the last's end) — white space a line starts
    // (ends) with collapsed away — or the place before its first `<br>` (its last), beside its first atom (its last), or
    // `root`'s start (end) where it has none: `<div contenteditable>  <b>x</b>` at `x`'s start, `<p><br></p>` at the
    // `<p>`'s either way.
    pub(crate) fn caret_edge(&self, engine: &mut StyleEngine, now: f64, root: NodeId, end: bool) -> (NodeId, u32) {
        let edge = if end { self.get(root).map_or(0, |n| if is_text(n) { n.data.len() } else { n.children.len() }) as u32 } else { 0 };
        let Some(mut walk) = self.walk(engine, now, root, edge, !end) else { return (root, edge) };
        // (…never out of `root`)
        walk.host = Some(root);
        walk.space_seen = true;
        // (…past a float, which is on no line, where anything else is)
        let mut float = None;
        for pass in walk {
            match pass {
                Pass::Char { leaf, from, .. } => return (leaf, from),
                Pass::Br { parent, from, to } => return (parent, if end { to } else { from }),
                Pass::Atom { parent, from, to, .. } => {
                    let atom = self.get(parent).and_then(|n| n.children.get(from.min(to) as usize));
                    if !atom.is_some_and(|&n| crate::rendered::leaves_flow(self, n)) {
                        return (parent, from);
                    }
                    float.get_or_insert((parent, from));
                }
                Pass::LineEnd | Pass::Editable | Pass::Out { .. } => {}
            }
        }
        float.unwrap_or((root, edge))
    }

    // `Selection.modify` by a word, as Chrome moves: past the white space, then to the end (the start, back) of the word
    // or the punctuation there (`word_length`); an atom is one. Across a line's end before any, to the edge of what is
    // past it: the next paragraph's start (the last's end, back) — not past an editing host, from outside one. Atoms one
    // after the other are one stop (`ab|<img><img>`); back, in the text before them, and a line that is empty is one, before
    // its `<br>` — but the `<br>` that ends the line the place is on is none, the place past it (`ab<br>|` to `|ab<br>`):
    // Chrome, Firefox.
    pub(crate) fn caret_word_step(&self, engine: &mut StyleEngine, now: f64, node: NodeId, offset: u32, forward: bool, step: Step) -> Option<(NodeId, u32)> {
        let mut walk = self.walk(engine, now, node, offset, forward)?;
        walk.step = step;
        let (mut line_end, mut starts, mut emptied, mut behind) = (false, true, None, false);
        let first = loop {
            let Some(pass) = walk.next() else { return emptied };
            let from_start = std::mem::take(&mut starts);
            match pass {
                Pass::Char { ch, .. } if is_space(ch) => {}
                Pass::LineEnd => line_end = true,
                Pass::Out { .. } => {}
                Pass::Br { parent, from, to } => {
                    let br = self.get(parent).and_then(|n| n.children.get(from.min(to) as usize).copied());
                    let own = !forward && from_start && br.is_some_and(|br| crate::editing::line_edge(self, br, true) == crate::editing::Edge::Block);
                    line_end |= !own;
                    // (…the nearest: the line's own only where no other is)
                    if !forward && !behind {
                        emptied = Some((parent, to));
                    }
                    behind |= !own;
                }
                // (…and nothing past an editing host met from outside one: the focus stays — Chrome)
                Pass::Editable => return None,
                Pass::Char { leaf, from, .. } if line_end => return Some((leaf, from)),
                Pass::Atom { parent, from, to, island } if line_end || island => {
                    return Some(self.atom_stop(parent, if line_end { from } else { to }, island && !line_end));
                }
                Pass::Atom { parent, mut to, .. } => {
                    let mut holder = parent;
                    while let Some(Pass::Atom { parent, to: past, island: false, .. }) = walk.next() {
                        (holder, to) = (parent, past);
                    }
                    let text = |c: &NodeId| self.get(*c).filter(|n| is_text(n) && !n.data.is_empty()).map(|n| (*c, n.data.len() as u32));
                    let before = (to as usize).checked_sub(1).filter(|_| !forward).and_then(|k| text(self.get(holder)?.children.get(k)?));
                    return Some(before.unwrap_or((holder, to)));
                }
                Pass::Char { leaf, to, ch, .. } => break (leaf, to, ch),
            }
        };
        // (…the characters from there to the next white space or line's end, in the walk's order)
        let mut run = vec![first];
        for pass in walk {
            match pass {
                Pass::Char { leaf, to, ch, .. } if !is_space(ch) => run.push((leaf, to, ch)),
                _ => break,
            }
        }
        // (…the text of a script written without spaces behind the place too, which the dictionary reads it in)
        let behind = || {
            let mut chars = Vec::new();
            for pass in self.walk(engine, now, node, offset, !forward).into_iter().flatten() {
                match pass {
                    Pass::Char { ch, .. } if is_word(ch) && crate::unicode::segmented_by_dictionary(ch) && chars.len() < CONTEXT => chars.push(ch),
                    _ => break,
                }
            }
            chars
        };
        let chars: Vec<u32> = run.iter().map(|&(.., c)| c).collect();
        let (leaf, to, _) = run[word_length(&chars, forward, behind) - 1];
        Some((leaf, to))
    }

    // A double click's word: from (`node`, `offset`) — or, where `node` is no text, its first non-empty text leaf's
    // start — the run of word characters (letters, numbers, `_`) either side, running on across the inline text leaves
    // of the one line (`<code>code</code><b>bold</b>` is one word, an empty leaf no boundary: `text_beside`). None for
    // no word there.
    pub(crate) fn caret_word(&self, node: NodeId, offset: u32) -> Option<(NodeId, u32, NodeId, u32)> {
        let (text, offset) = if self.get(node).is_some_and(is_text) { (node, offset) } else { (self.first_nonempty_text(node)?, 0) };
        let data = &self.get(text)?.data;
        let (start, end) = word_at(data, offset as usize);
        let (mut from, mut to) = ((text, start as u32), (text, end as u32));
        if start == 0 {
            from = self.extend_word(text, false);
        }
        if end == data.len() {
            to = self.extend_word(text, true);
        }
        (from != to).then_some((from.0, from.1, to.0, to.1))
    }
    // …the word's edge past `leaf`'s, back (on, with `forward`): leaf by leaf while the next one starts
    // (ends) with a word character, to where its word ends.
    fn extend_word(&self, leaf: NodeId, forward: bool) -> (NodeId, u32) {
        let mut edge = (leaf, if forward { self.get(leaf).map_or(0, |n| n.data.len() as u32) } else { 0 });
        let mut cur = self.text_beside(leaf, forward);
        while let Some(c) = cur {
            let Some(d) = self.get(c).map(|n| &n.data) else { break };
            if d.is_empty() {
                cur = self.text_beside(c, forward);
                continue;
            }
            if !word_unit(if forward { d[0] } else { d[d.len() - 1] }) {
                break;
            }
            if forward {
                let off = d.iter().position(|&u| !word_unit(u)).unwrap_or(d.len());
                edge = (c, off as u32);
                if off < d.len() {
                    break;
                }
            } else {
                let off = d.iter().rposition(|&u| !word_unit(u)).map_or(0, |i| i + 1);
                edge = (c, off as u32);
                if off > 0 {
                    break;
                }
            }
            cur = self.text_beside(c, forward);
        }
        edge
    }
    // The first text leaf under `root` with any text, in tree order.
    fn first_nonempty_text(&self, root: NodeId) -> Option<NodeId> {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let n = self.get(id)?;
            if is_text(n) && !n.data.is_empty() {
                return Some(id);
            }
            stack.extend(n.children.iter().rev());
        }
        None
    }
}

// What a caret passes stepping through its editing host (the document, outside one) in tree order — back, without
// `forward` — never out of the host, nor into what renders nothing (`display: none`, a `<script>`, a closed
// `<details>`'s content, text `visibility` hides): a character of a text leaf, from one place to the next (a surrogate
// pair one character, a run of collapsible white space one space, none at a line's either end); a line's end — a
// block-level box's edge, an atom's laid out as one too — or a `<br>` that breaks a line, from the place before it to the place after; an atom, a
// replaced element (an image, an `<svg>`), likewise; an editing host, met from outside one, whole. A page the engine
// does not style is taken by its tags.
enum Pass {
    Char { leaf: NodeId, from: u32, to: u32, ch: u32 },
    LineEnd,
    Br { parent: NodeId, from: u32, to: u32 },
    // (…an element no caret goes into: an atom, or a non-editable `island`)
    Atom { parent: NodeId, from: u32, to: u32, island: bool },
    // (…the edge of an inline island of `parent`'s, left from an editing host in it: a caret's stop, and no word's)
    Out { parent: NodeId, at: u32 },
    // …and, outside any editing host, one met: a caret outside goes over it, not into it.
    Editable,
}
// What a step is for: a deletion, which goes into the non-editable islands in the host (it deletes one whole, or not at all:
// editing_delete.rs); or a caret, which passes them, extending a selection or moving.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Step {
    Delete,
    Extend,
    Move,
}
struct Walk<'a> {
    arena: &'a RealmArena,
    engine: &'a mut StyleEngine,
    now: f64,
    styled: bool,
    host: Option<NodeId>,
    forward: bool,
    // The place between `at`'s children it has come to, before its `index`th — or in the text leaf `text`, at its offset.
    at: NodeId,
    index: usize,
    text: Option<(NodeId, u32)>,
    // Whether what it passed last was a space or a line's end, after which collapsible white space renders nothing; and
    // what it found looking past a space, to be passed next.
    space_seen: bool,
    ahead: Option<Pass>,
    // Whether it has gone into an atomic inline since it last passed a space: a line's end in there is none of the line the
    // space is on, which the box is on too.
    into_atom: bool,
    // Whether the space after a box it leaves is none it passes (`caret_step_out`).
    out: bool,
    // Whether it has left the editing host it set out in, and is in the island that is in.
    left_host: bool,
    step: Step,
    // The atom laid out as a block whose near edge it has passed, or that the place it starts from is right beside; and
    // whether one's far edge is next.
    entered: Option<NodeId>,
    leaving: bool,
}

impl Iterator for Walk<'_> {
    type Item = Pass;
    // (…a run of collapsible white space passed as its first space, where something other than a line's end follows)
    fn next(&mut self) -> Option<Pass> {
        if let Some(pass) = self.ahead.take() {
            self.space_seen = pass.ends_line();
            return Some(pass);
        }
        loop {
            let (pass, collapsible) = self.pass()?;
            if !collapsible {
                self.space_seen = pass.ends_line();
                return Some(pass);
            }
            if self.space_seen {
                continue;
            }
            self.into_atom = false;
            loop {
                match self.pass()? {
                    (_, true) => {}
                    (end, _) if end.ends_line() && !self.into_atom => {
                        self.space_seen = true;
                        return Some(end);
                    }
                    (next, _) => {
                        self.ahead = Some(next);
                        self.space_seen = true;
                        return Some(pass);
                    }
                }
            }
        }
    }
}

impl Pass {
    fn ends_line(&self) -> bool {
        matches!(self, Pass::LineEnd | Pass::Br { .. })
    }
}

impl Walk<'_> {
    // What it asks of the page: whether an element renders — its text, its children — whether its edges end a line,
    // whether a `<br>` breaks a line, whether a text child of `parent` is hidden by its `visibility`, and whether one
    // collapses its white space; by the style engine's values, or by the tags of a page it does not style.
    fn renders(&mut self, id: NodeId, n: &NodeData) -> bool {
        if self.styled && (n.is_frame() || n.is_plugin() || is_widget_tag(&n.local_name)) {
            crate::rendered::generates_frame_box(self.engine, self.arena, id, self.now)
        } else if self.styled {
            crate::rendered::generates_text_box(self.engine, self.arena, id, n, self.now)
        } else {
            !UNRENDERED_TAGS.contains(&&*n.local_name)
        }
    }
    fn block(&self, id: NodeId) -> bool {
        if self.styled {
            crate::rendered::is_line_apart(self.arena, id)
        } else {
            self.arena.get(id).is_some_and(|n| n.kind == NodeKind::Element && crate::rendered::is_block_tag(&n.local_name))
        }
    }
    fn atomic(&self, id: NodeId) -> bool {
        self.styled && crate::rendered::is_atomic_inline(self.arena, id)
    }
    fn breaks(&self, br: NodeId) -> bool {
        !self.styled || crate::rendered::is_line_break(self.arena, br)
    }
    fn hidden(&self, parent: NodeId) -> bool {
        self.styled && self.arena.is_element(parent) && crate::rendered::hides_by_visibility(self.arena, parent, false)
    }
    fn collapses(&self, parent: Option<NodeId>) -> bool {
        !self.styled || crate::rendered::collapses_white_space(self.arena, parent)
    }

    // The editing host that the one it is in is in an island of, as a caret moves: an element's `contenteditable`
    // (a document in design mode has no host that takes the focus as the caret goes there).
    fn host_round(&self) -> Option<NodeId> {
        let round = std::iter::successors(self.arena.parent_of(self.at), |&n| self.arena.parent_of(n));
        let editable = |&n: &NodeId| self.arena.get(n).is_some_and(|d| d.contenteditable_state() == Some(true));
        round.filter(|_| self.step == Step::Move).find(editable).and_then(|n| self.arena.editing_host(n))
    }
    // Whether it is in a non-editable island of the host's, whose own content a caret passes.
    fn in_island(&self) -> bool {
        self.step != Step::Delete && self.host.is_some() && !self.arena.is_editable(self.at)
    }
    // The child right on from its place, where that is one between children.
    fn beside(&self) -> Option<NodeId> {
        let kids = &self.arena.get(self.at).filter(|_| self.text.is_none())?.children;
        if self.forward { kids.get(self.index).copied() } else { kids.get(self.index.checked_sub(1)?).copied() }
    }
    // The next thing passed, and whether it is collapsible white space.
    fn pass(&mut self) -> Option<(Pass, bool)> {
        let arena = self.arena;
        let forward = self.forward;
        if std::mem::take(&mut self.leaving) {
            return Some((Pass::LineEnd, false));
        }
        loop {
            if let Some((leaf, offset)) = self.text {
                let n = arena.get(leaf)?;
                let data = &n.data;
                let at = offset as usize;
                let unit = if forward { data.get(at) } else { at.checked_sub(1).and_then(|i| data.get(i)) };
                if let Some(&unit) = unit {
                    // (…a pair's two halves one character)
                    let pair = if forward {
                        data.get(at + 1).filter(|&&low| (0xD800..0xDC00).contains(&unit) && (0xDC00..0xE000).contains(&low)).map(|&low| (unit, low))
                    } else {
                        at.checked_sub(2).map(|i| data[i]).filter(|&high| (0xD800..0xDC00).contains(&high) && (0xDC00..0xE000).contains(&unit)).map(|high| (high, unit))
                    };
                    let (ch, width) = match pair {
                        Some((high, low)) => (0x10000 + ((u32::from(high) - 0xD800) << 10) + (u32::from(low) - 0xDC00), 2),
                        None => (u32::from(unit), 1),
                    };
                    let to = if forward { offset + width } else { offset - width };
                    self.text = Some((leaf, to));
                    let collapsible = crate::rendered::is_collapsible_ws(unit) && self.collapses(n.parent);
                    return Some((Pass::Char { leaf, from: offset, to, ch }, collapsible));
                }
                self.text = None;
                self.at = arena.parent_of(leaf)?;
                self.index = arena.child_index(leaf) + usize::from(forward);
                continue;
            }
            let container = arena.get(self.at)?;
            let Some(child) = self.beside() else {
                // (…out of the container, to the place after (before) it in its parent — out of the host too, as a caret
                // moves, where that is in an island of another: to what goes on in that one, Chrome, where Firefox stays;
                // both stay as one extends a selection)
                if Some(self.at) == self.host {
                    self.host = Some(self.host_round()?);
                    self.left_host = true;
                }
                let left = self.at;
                self.at = container.parent?;
                self.index = arena.child_index(left) + usize::from(forward);
                let apart = self.left_host && arena.is_editable(self.at);
                self.left_host &= !apart;
                if self.block(left) {
                    return Some((Pass::LineEnd, false));
                }
                if apart {
                    return Some((Pass::Out { parent: self.at, at: self.index as u32 }, false));
                }
                // (…back on the line the box is on, the space after it shown)
                if !self.out && self.atomic(left) {
                    self.space_seen = false;
                }
                continue;
            };
            let c = arena.get(child)?;
            let past = if forward { self.index + 1 } else { self.index - 1 };
            let (before, after) = (self.index.min(past) as u32, self.index.max(past) as u32);
            let (from, to) = if forward { (before, after) } else { (after, before) };
            let island = self.in_island();
            match c.kind {
                // (…what is in a block island, or a table's non-editable cell, gone over, but for an editing host in it: to
                // the line after it, as `Selection.modify` goes in both and an arrow in Chrome, where Firefox stays. A
                // deletion joins lines across one: editing_delete.rs)
                NodeKind::Text if island => {}
                NodeKind::Element if island && (is_widget(arena, c) || c.is_html_named("br")) => {}
                NodeKind::Text if !self.hidden(self.at) => {
                    self.text = Some((child, if forward { 0 } else { c.data.len() as u32 }));
                    continue;
                }
                NodeKind::Element if !self.renders(child, c) => {}
                NodeKind::Element if self.host.is_none() && c.contenteditable_state() == Some(true) => {
                    self.index = past;
                    return Some((Pass::Editable, false));
                }
                NodeKind::Element if c.is_html_named("br") => {
                    let parent = self.at;
                    self.index = past;
                    if self.breaks(child) {
                        return Some((Pass::Br { parent, from, to }, false));
                    }
                    continue;
                }
                // (…an element no caret goes into — an atom, or an inline non-editable island in the editing host the walk
                // is in: a `contenteditable=false` span — a stop the caret passes whole, before it or after it; Chrome
                // and Firefox, WPT selection/caret/move-around-contenteditable-false. An atom laid out as a block is a line of
                // its own, that both step to the near side of from the line before it)
                NodeKind::Element if is_widget(arena, c) || (!island && self.step != Step::Delete && self.host.is_some() && !arena.is_editable(child) && !self.block(child)) => {
                    let block = self.block(child);
                    if block && self.entered != Some(child) {
                        self.entered = Some(child);
                        return Some((Pass::LineEnd, false));
                    }
                    let parent = self.at;
                    self.index = past;
                    self.leaving = block;
                    let island = !is_widget(arena, c);
                    return Some((Pass::Atom { parent, from, to, island }, false));
                }
                NodeKind::Element => {
                    self.at = child;
                    self.index = if forward { 0 } else { c.children.len() };
                    // (…an editing host in the island, started as a line is)
                    if self.block(child) || (island && c.contenteditable_state() == Some(true)) {
                        return Some((Pass::LineEnd, false));
                    }
                    self.into_atom |= self.atomic(child);
                    continue;
                }
                _ => {}
            }
            self.index = past;
        }
    }
}

// How many of `run`'s characters (code points, in the walk's order, from where a word step starts) the step passes: a run of
// punctuation (`~>>>>>` one stop), or a word — word characters of one script, joined by an apostrophe between letters,
// or a full stop, comma or semicolon between digits (Chrome: `don't` and `3.14` are one word each, `a.b` and `a:b`
// three) — or, of scripts written without spaces, as far as ICU's dictionary has its first word in the run of them
// (`東京|都庁`, `食べる|人`: kanji and kana are one text to it).
pub(crate) fn word_length(run: &[u32], forward: bool, behind: impl FnOnce() -> Vec<u32>) -> usize {
    let ch = |i: usize| run[i];
    // (…a mark is of the word its base is of, or the punctuation: UAX #29's WB4)
    let mark = |i: usize| crate::unicode::is_combining_mark(run[i]);
    let in_word = |i: usize| match (mark(i), forward) {
        (false, _) => is_word(ch(i)),
        (true, true) => (0..i).rev().find(|&k| !mark(k)).is_none_or(|k| is_word(ch(k))),
        (true, false) => (i..run.len()).find(|&k| !mark(k)).is_some_and(|k| is_word(ch(k))),
    };
    if !in_word(0) {
        return (0..run.len()).take_while(|&i| !in_word(i)).count();
    }
    let joins = |before: u32, mid: u32, after: u32| {
        (matches!(mid, 0x27 | 0x2019) && crate::unicode::is_letter(before) && crate::unicode::is_letter(after))
            || (matches!(mid, 0x2C | 0x2E | 0x3B) && crate::unicode::is_number(before) && crate::unicode::is_number(after))
    };
    // (…a change of script a word's edge — but among scripts written without spaces, the dictionary's to say)
    let dictionary = crate::unicode::segmented_by_dictionary(ch(0));
    let mut script = crate::unicode::script(ch(0));
    let mut n = 1;
    while n < run.len() {
        let c = ch(n);
        if !in_word(n) {
            if n + 1 < run.len() && joins(ch(n - 1), c, ch(n + 1)) {
                n += 1;
                continue;
            }
            break;
        }
        let own = crate::unicode::script(c);
        let other = own.is_some() && if dictionary { !crate::unicode::segmented_by_dictionary(c) } else { script.is_some() && own != script };
        if other {
            break;
        }
        script = script.or(own);
        n += 1;
    }
    if !dictionary {
        return n;
    }
    // (…the dictionary's first word past the place: its boundaries in the text as it reads, the run and what is behind
    // the place — in the walk's order both, the other way round where it went back)
    let mut ahead: Vec<u32> = run[..n].to_vec();
    let mut behind = behind();
    let (text, at) = if forward {
        behind.reverse();
        let at = behind.len();
        (behind.into_iter().chain(ahead).collect::<Vec<u32>>(), at)
    } else {
        ahead.reverse();
        (ahead.into_iter().chain(behind).collect::<Vec<u32>>(), n)
    };
    let mut units = Vec::with_capacity(text.len() * 2);
    let mut ends = Vec::with_capacity(text.len());
    for &c in &text {
        let mut pair = [0u16; 2];
        units.extend_from_slice(char::from_u32(c).unwrap_or('\u{FFFD}').encode_utf16(&mut pair));
        ends.push(units.len());
    }
    let chars_to = |unit: usize| ends.iter().take_while(|&&e| e <= unit).count();
    let boundaries: Vec<usize> = word_segmenter().segment_utf16(&units).map(chars_to).collect();
    let passed = if forward {
        boundaries.iter().find(|&&b| b > at).map(|&b| b - at)
    } else {
        boundaries.iter().rev().find(|&&b| b < at).map(|&b| at - b)
    };
    passed.map_or(n, |p| p.clamp(1, n))
}
// How much of the text behind a place a word step reads its dictionary script's words in.
pub(crate) const CONTEXT: usize = 64;

// ICU4X's word segmenter (its dictionaries, and its models for the scripts it has none of), made once.
fn word_segmenter() -> icu_segmenter::WordSegmenterBorrowed<'static> {
    static SEGMENTER: std::sync::OnceLock<icu_segmenter::WordSegmenterBorrowed<'static>> = std::sync::OnceLock::new();
    *SEGMENTER.get_or_init(|| icu_segmenter::WordSegmenter::new_auto(icu_segmenter::options::WordBreakInvariantOptions::default()))
}

// White space, and a word character (`word_unit`'s, of a code point), to a caret moving by words.
pub(crate) fn is_space(ch: u32) -> bool {
    char::from_u32(ch).is_some_and(char::is_whitespace)
}
pub(crate) fn is_word(ch: u32) -> bool {
    ch == u32::from(b'_') || crate::unicode::is_letter(ch) || crate::unicode::is_number(ch) || crate::unicode::is_combining_mark(ch)
}

// A word character, as a UTF-16 unit is one (`/[\p{L}\p{N}\p{M}_]/u` tests the string's units): a letter, a number, a mark on
// one or `_`; a surrogate half none.
fn word_unit(u: u16) -> bool {
    !(0xD800..=0xDFFF).contains(&u) && is_word(u32::from(u))
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "caretWord", caret_word);
    crate::dom::register(scope, ns, "caretEdge", caret_edge);
}

// The word characters either side of `offset` in `text`: where they start and end.
pub(crate) fn word_at(text: &[u16], offset: usize) -> (usize, usize) {
    let (before, after) = text.split_at(offset.min(text.len()));
    let back = before.iter().rev().take_while(|&&u| word_unit(u)).count();
    let on = after.iter().take_while(|&&u| word_unit(u)).count();
    (before.len() - back, before.len() + on)
}

// Whether the element is in an atom a caret is placed beside, never in (`CARET_VOID_TAGS`: it, or an element holding it —
// a press on an `<svg>`'s `<rect>` is one on the `<svg>`): what a press on it sets no caret inside (pointer.rs).
pub(crate) fn in_caret_atom(arena: &RealmArena, id: NodeId) -> bool {
    std::iter::successors(arena.get(id), |n| n.parent.and_then(|p| arena.get(p)))
        .take_while(|n| n.kind == NodeKind::Element)
        .any(|n| CARET_VOID_TAGS.contains(&&*n.local_name))
}

// [nodes, offsets…] for points of `nodes` — the nodes as `nodes_value` answers them.
fn points<'s>(scope: &mut v8::PinScope<'s, '_>, cid: i32, nodes: &[NodeId], offsets: &[u32]) -> v8::Local<'s, v8::Value> {
    let mut values = vec![crate::dom::nodes_value(scope, cid, nodes)];
    values.extend(offsets.iter().map(|&o| -> v8::Local<'_, v8::Value> { v8::Integer::new_from_unsigned(scope, o).into() }));
    v8::Array::new_with_elements(scope, &values).into()
}

// __dom.caretWord(nid, offset) -> [[startNode, endNode], startOffset, endOffset] (`caret_word`), or undefined.
fn caret_word(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(node) = nid_arg(scope, &args, 0) else { return };
    let offset = args.get(1).uint32_value(scope).unwrap_or(0);
    let cid = crate::dom::realm_id(scope);
    if let Some((s, so, e, eo)) = crate::dom::realm(scope, cid).caret_word(node, offset) {
        rv.set(points(scope, cid, &[s, e], &[so, eo]));
    }
}

// __dom.caretEdge(nid, end) -> [[node], offset] (`caret_edge`), or undefined where the realm has no style engine.
fn caret_edge(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(root) = nid_arg(scope, &args, 0) else { return };
    let end = args.get(1).is_true();
    let cid = crate::dom::realm_id(scope);
    if let Some((to, at)) = crate::rendered::with_engine_in(scope, cid, |engine, arena, now| arena.caret_edge(engine, now, root, end)) {
        rv.set(points(scope, cid, &[to], &[at]));
    }
}

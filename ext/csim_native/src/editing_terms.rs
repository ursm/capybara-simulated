// The execCommand draft's terms (w3c.github.io/editing/docs/execCommand), asked of a tree and the styles it has: what a
// node is — a block node, editable, a collapsed whitespace node, visible, formattable, an indentation element, an allowed
// child — and what a range contains; the values the inline commands read and write (`Style`), a node's effective one and
// an element's specified one; and where a line begins and ends. What `queryCommandState` and its two like it answer by
// (command_state.rs), and what the draft's algorithms go by as they edit (editing_draft.rs).

use std::collections::HashSet;

use rustc_hash::FxHashMap;

use crate::cssom_decl::Key;
use crate::deep_stack::on_deep_stack;
use crate::dom::{NodeId, NodeKind, RealmArena};
use crate::editing_insert::{allowed_child, tag_in, Child, PROHIBITED_PARAGRAPH_CHILDREN};
use crate::style::StyleEngine;

pub(crate) type Point = (NodeId, u32);
pub(crate) type Range = (Point, Point);

// What an inline formatting command formats: `createLink` and `unlink` a link's `href`, `backColor` and `hiliteColor` the
// one background.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Style {
    Bold,
    Italic,
    Strike,
    Underline,
    Sub,
    Super,
    Color,
    Background,
    Font,
    Size,
    Link,
}
// The order the draft records, restores and clears them in (`subscript` for both scripts).
pub(crate) const RECORDED: [Style; 9] =
    [Style::Sub, Style::Bold, Style::Font, Style::Size, Style::Color, Style::Background, Style::Italic, Style::Strike, Style::Underline];
impl Style {
    // "The relevant CSS property" of the command — none for the scripts, the decorations and links.
    pub(crate) fn property(self) -> Option<&'static str> {
        match self {
            Style::Bold => Some("font-weight"),
            Style::Italic => Some("font-style"),
            Style::Color => Some("color"),
            Style::Background => Some("background-color"),
            Style::Font => Some("font-family"),
            Style::Size => Some("font-size"),
            _ => None,
        }
    }
    // "Inline command activated values": the values that are the command's state — none for one with a value.
    pub(crate) fn activated(self) -> &'static [&'static str] {
        match self {
            Style::Bold => &["bold", "600", "700", "800", "900"],
            Style::Italic => &["italic", "oblique"],
            Style::Strike => &["line-through"],
            Style::Underline => &["underline"],
            Style::Sub => &["subscript"],
            Style::Super => &["superscript"],
            _ => &[],
        }
    }
}

// The legacy font sizes, 1 to 7: the keywords `<font size>` maps to, and their pixels.
pub(crate) const FONT_SIZES: [(&str, u32); 7] = [("x-small", 10), ("small", 13), ("medium", 16), ("large", 18), ("x-large", 24), ("xx-large", 32), ("xxx-large", 48)];
// …and what those keywords are where the font family is `monospace` alone.
const MONOSPACE_SIZES: [&str; 7] = ["10px", "12px", "13px", "16px", "20px", "26px", "39px"];

// What a document's commands go by beside its tree (the draft's "CSS styling flag", "default single-line container name",
// "state override" and "value override"), its own.
#[derive(Clone, Default)]
pub(crate) struct Settings {
    pub(crate) css: bool,
    pub(crate) paragraphs: bool,
    pub(crate) overrides: Overrides,
}
impl Settings {
    // (…"div" until a page asks for "p": the draft, Chrome and Firefox)
    pub(crate) fn separator(&self) -> &'static str {
        if self.paragraphs { "p" } else { "div" }
    }
}
// The states and values the selection has whatever its nodes say, which a command given nothing to format left for what is
// typed there — "unset … whenever … the active range's boundary points change": those of the range they were set at.
#[derive(Clone, Default)]
pub(crate) struct Overrides {
    at: Option<Range>,
    states: Vec<(Style, bool)>,
    values: Vec<(Style, String)>,
    // Whether they are those of the last of a style's text taken back, with text of another after it: the next deletion's no
    // more (Chrome, Firefox; the draft keeps them through any number).
    pub(crate) fleeting: bool,
    // The element the caret is at an edge of that what goes in there goes outside: one its line starts with, or a link it
    // came into from outside.
    pub(crate) ahead: Option<NodeId>,
}
#[derive(Clone, PartialEq)]
pub(crate) enum Override {
    State(bool),
    Value(String),
}
impl Overrides {
    // The overrides of the selection `range`, none where they are of another.
    pub(crate) fn of(&mut self, range: Range) -> &mut Overrides {
        if self.at != Some(range) {
            *self = Overrides { at: Some(range), ..Overrides::default() };
        }
        self
    }
    // …`kept` as this selection's, one a command moved.
    pub(crate) fn keep(&mut self, kept: Overrides) {
        *self = Overrides { at: self.at, ..kept };
    }
    // The selection put at `range`, or nowhere.
    pub(crate) fn moved(&mut self, range: Option<Range>) {
        if self.at != range {
            *self = Overrides::default();
        }
    }
    // Whether the selection `range` has any.
    pub(crate) fn any_of(&self, range: Range) -> bool {
        self.at == Some(range) && !self.is_empty()
    }
    pub(crate) fn ahead_of(&self, range: Range) -> Option<NodeId> {
        self.ahead.filter(|_| self.at == Some(range))
    }
    // …those of the selection `range` its caret's at `place`, which is where they are for (editing_insert.rs
    // `typing_place`).
    pub(crate) fn follow(&mut self, range: Range, place: Point) {
        if self.at == Some(range) {
            self.at = Some((place, place));
        }
    }
    // …at the caret `at`, whatever selection they were of, once more than text went in there.
    pub(crate) fn at(self, at: Point) -> Overrides {
        Overrides { at: Some((at, at)), ..self.unlinked() }
    }
    // …but a link, which is of what is typed where it was made alone: Chrome, Firefox.
    pub(crate) fn unlinked(mut self) -> Overrides {
        self.values.retain(|(style, _)| *style != Style::Link);
        self
    }
    // `over`'s added to these, or over them, where they are the selection `range`'s.
    pub(crate) fn add(&mut self, over: &Overrides, range: Range) {
        for (style, value) in over.any_of(range).then(|| over.all()).into_iter().flatten() {
            match value {
                Override::State(state) => self.set_state(style, state),
                Override::Value(value) => self.set_value(style, &value),
            }
        }
    }
    // Every one, as what a command is told to make of its style: a link first, round all else, its own colour known to a
    // colour (the draft); then a font's, the element it makes round the others' (`<font color><b>`: Chrome, Firefox and the
    // draft's tests), but a background's last of them.
    pub(crate) fn all(&self) -> Vec<(Style, Override)> {
        let mut values: Vec<_> = self.values.iter().map(|(style, value)| (*style, Override::Value(value.clone()))).collect();
        values.sort_by_key(|(style, _)| match style {
            Style::Link => 0,
            Style::Background => 2,
            _ => 1,
        });
        values.extend(self.states.iter().map(|&(style, state)| (style, Override::State(state))));
        values
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.states.is_empty() && self.values.is_empty() && self.ahead.is_none()
    }
    pub(crate) fn state(&self, style: Style) -> Option<bool> {
        self.states.iter().find(|(s, _)| *s == style).map(|&(_, state)| state)
    }
    pub(crate) fn value(&self, style: Style) -> Option<&str> {
        self.values.iter().find(|(s, _)| *s == style).map(|(_, value)| value.as_str())
    }
    pub(crate) fn set_state(&mut self, style: Style, state: bool) {
        self.states.retain(|(s, _)| *s != style);
        self.states.push((style, state));
    }
    pub(crate) fn set_value(&mut self, style: Style, value: &str) {
        self.values.retain(|(s, _)| *s != style);
        self.values.push((style, value.to_owned()));
    }
    // "If there is no formattable node effectively contained in the active range: …"
    pub(crate) fn set(&mut self, style: Style, value: Option<&str>) {
        self.fleeting = false;
        if !style.activated().is_empty() {
            self.set_state(style, value.is_some_and(|v| style.activated().contains(&v)));
            let other = match style {
                Style::Sub => Style::Super,
                Style::Super => Style::Sub,
                _ => return,
            };
            return self.states.retain(|(s, _)| *s != other);
        }
        match value {
            Some(value) => self.set_value(style, value),
            None => self.values.retain(|(s, _)| *s != style),
        }
    }
}

// The tree the answers are read from, and the styles — a node's `display` kept, asked for again and again.
pub(crate) struct Terms<'a> {
    pub(crate) engine: &'a mut StyleEngine,
    pub(crate) arena: &'a RealmArena,
    pub(crate) now: f64,
    pub(crate) kept: Kept,
}
// What the queries of one selection found, kept for as long as nothing they read can have moved — the realm's
// generations (rendered.rs `Answered`'s) and the range asked of: each node's `display` and whether it is displayed at
// all, the formattable nodes the range effectively contains, and every answer given. A toolbar asks a dozen commands
// of the one selection, and asks them again at each `selectionchange`: over a document selected whole, each would walk
// it all.
#[derive(Default)]
pub(crate) struct Kept {
    key: Option<([u32; 5], Range)>,
    displays: FxHashMap<NodeId, String>,
    hidden: FxHashMap<NodeId, bool>,
    formattable: Option<(Range, Vec<NodeId>)>,
    pub(crate) answers: std::collections::HashMap<(crate::command_state::Reads, u32), crate::command_state::Answer>,
}
impl Kept {
    // …taken from the realm's arena for a query of `range`, emptied where the generations or the range moved, and
    // given back after it (`command_query_op`).
    pub(crate) fn take(arena: &mut RealmArena, range: Range) -> Kept {
        let g = &arena.generations;
        let key = ([crate::dom::GEN_SETTLE, crate::dom::GEN_CASCADE, crate::dom::GEN_STYLE_STATE, crate::dom::GEN_TREE, crate::dom::GEN_DIRTY].map(|w| g.get(w)), range);
        let kept = std::mem::take(&mut arena.command_reads);
        if kept.key == Some(key) { kept } else { Kept { key: Some(key), ..Kept::default() } }
    }
}

// (…the states held for its questions, let go whatever they come to)
impl Drop for Terms<'_> {
    fn drop(&mut self) {
        self.engine.states_held = false;
    }
}

impl Terms<'_> {
    pub(crate) fn css(&mut self, id: NodeId, property: &str) -> String {
        match crate::resolved::resolved_value(self.engine, self.arena, id, None, property, true, self.now) {
            crate::resolved::Resolved::Value(v) => v,
            _ => String::new(),
        }
    }
    pub(crate) fn display(&mut self, id: NodeId) -> String {
        if let Some(d) = self.kept.displays.get(&id) {
            return d.clone();
        }
        let d = self.css(id, "display");
        self.kept.displays.insert(id, d.clone());
        d
    }
    pub(crate) fn kind(&self, id: NodeId) -> Option<NodeKind> {
        self.arena.get(id).map(|n| n.kind)
    }
    pub(crate) fn is_text(&self, id: NodeId) -> bool {
        self.kind(id) == Some(NodeKind::Text)
    }
    pub(crate) fn is_html(&self, id: NodeId, names: &[&str]) -> bool {
        self.arena.get(id).is_some_and(|n| n.kind == NodeKind::Element && n.is_html() && names.contains(&&*n.local_name))
    }
    pub(crate) fn parent_is_html(&self, id: NodeId, names: &[&str]) -> bool {
        self.arena.parent_of(id).is_some_and(|p| self.is_html(p, names))
    }
    pub(crate) fn children(&self, id: NodeId) -> &[NodeId] {
        self.arena.get(id).map_or(&[], |n| &n.children[..])
    }
    pub(crate) fn length(&self, id: NodeId) -> u32 {
        crate::range_contents::node_length(self.arena, id)
    }
    // The next node in tree order; the next that is not a descendant; the one before.
    pub(crate) fn next(&self, id: NodeId) -> Option<NodeId> {
        self.children(id).first().copied().or_else(|| self.next_after(id))
    }
    pub(crate) fn next_after(&self, id: NodeId) -> Option<NodeId> {
        std::iter::successors(Some(id), |&n| self.arena.parent_of(n)).find_map(|n| {
            let parent = self.arena.parent_of(n)?;
            self.children(parent).get(self.arena.child_index(n) + 1).copied()
        })
    }
    pub(crate) fn previous(&self, id: NodeId) -> Option<NodeId> {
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
    pub(crate) fn is_block(&mut self, id: NodeId) -> bool {
        match self.kind(id) {
            Some(NodeKind::Element) => !matches!(self.display(id).as_str(), "inline" | "inline-block" | "inline-table" | "none"),
            Some(NodeKind::Document | NodeKind::Fragment) => true,
            _ => false,
        }
    }
    // "Something is editable if it is a node; it is not an editing host; it does not have a contenteditable attribute
    // set to the false state; its parent is an editing host or editable; and …" — in an editing host, and not one.
    pub(crate) fn is_editable(&self, id: NodeId) -> bool {
        self.host_of(id).is_some_and(|host| host != id)
    }
    // "The editing host of a node" — a design-mode document's its body, the head and what is beside it in no host.
    pub(crate) fn host_of(&self, id: NodeId) -> Option<NodeId> {
        let element = if self.arena.is_element(id) { id } else { self.arena.parent_of(id)? };
        let host = self.arena.design_mode_body(self.arena.editing_host(element)?, element);
        self.arena.is_inclusive_ancestor(host, element).then_some(host)
    }
    // …in the editing host `host`, not one in it.
    pub(crate) fn is_editable_in(&self, id: NodeId, host: NodeId) -> bool {
        id != host && self.host_of(id) == Some(host)
    }
    // …or an inline element of its content that is not editable, which a block command moves with the line it is on (Chrome,
    // Firefox and the draft's tests: "non-editable nodes should be movable too").
    pub(crate) fn is_movable_in(&mut self, id: NodeId, host: NodeId) -> bool {
        let island = |q: &Self| q.arena.is_element(id) && q.arena.editing_host(id).is_none() && q.arena.parent_of(id).is_some_and(|p| q.host_of(p) == Some(host));
        self.is_editable_in(id, host) || (island(self) && self.is_inline(id))
    }
    pub(crate) fn in_same_host(&self, a: NodeId, b: NodeId) -> bool {
        self.host_of(a).is_some_and(|host| self.host_of(b) == Some(host))
    }
    // The siblings of `id` on the side `step`, up to the first that is no blank text.
    pub(crate) fn past_blanks(&self, id: NodeId, step: isize) -> Vec<NodeId> {
        std::iter::successors(self.arena.sibling(id, step), |&n| self.arena.sibling(n, step).filter(|_| self.is_text(n) && self.is_blank(n))).collect()
    }
    // Whether `id` is white space with a block or nothing at all past it on the side `step`: between blocks, in no line.
    pub(crate) fn is_space_by_block(&mut self, id: NodeId, step: isize) -> bool {
        let past = std::iter::successors(Some(id), |&n| self.arena.sibling(n, step)).find(|&n| !(self.is_text(n) && self.is_blank(n)));
        past != Some(id) && past.is_none_or(|n| self.is_block(n)) && self.is_whitespace(id)
    }
    // Whether `id` shows nothing of a text of white space put in it beside a block, a line feed of it either.
    pub(crate) fn hides_blanks(&mut self, id: NodeId) -> bool {
        matches!(self.css(id, "white-space").as_str(), "normal" | "nowrap")
    }
    // "A whitespace node is either a Text node whose data is the empty string; or a Text node whose data consists only
    // of one or more tabs, line feeds, carriage returns, and/or spaces, and whose parent is an Element whose resolved
    // value for "white-space" is "normal" or "nowrap"; or … (no line feed) … "pre-line"."
    pub(crate) fn is_whitespace(&mut self, id: NodeId) -> bool {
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
    pub(crate) fn is_collapsed_whitespace(&mut self, id: NodeId) -> bool {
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
            // (…a block it is not in too, whose end the draft's own loop does not see)
            let before: Vec<NodeId> = std::iter::successors(Some(reference), |&n| self.arena.parent_of(n)).take_while(|&n| !crate::editing::within(self.arena, n, id)).collect();
            if before.into_iter().any(|n| self.is_block(n)) || self.is_block(reference) || self.is_html(reference, &["br"]) {
                return true;
            }
            if (self.is_text(reference) && !self.is_whitespace(reference)) || self.is_image(reference) {
                break;
            }
        }
        // (…forward to the block's end, which ends the line: the draft's own loop sees none but where a block follows)
        let stop = self.next_after(ancestor);
        let mut reference = id;
        loop {
            let Some(next) = self.next(reference).filter(|&n| Some(n) != stop) else { return true };
            if self.is_block(next) || self.is_html(next, &["br"]) {
                return true;
            }
            if (self.is_text(next) && !self.is_whitespace(next)) || self.is_image(next) {
                return false;
            }
            reference = next;
        }
    }
    // Whether `id` or an ancestor of it is an Element whose `display` is "none" — short of its editing host, whose content
    // is edited as any other's where the page shows none of it (Firefox; Chrome carries out no command there).
    // (…kept per node, an ancestor's answer its descendants' — each node of a deep chain asked once)
    pub(crate) fn undisplayed(&mut self, id: NodeId) -> bool {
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
            hidden = self.arena.editing_host(n) != Some(n) && (hidden || (self.arena.is_element(n) && self.display(n) == "none"));
            self.kept.hidden.insert(n, hidden);
        }
        hidden
    }
    // "A collapsed line break is a br that begins a line box which has nothing else in it, and therefore has zero height":
    // one its line ends at — nothing shown after it before the block ends or another begins.
    pub(crate) fn is_collapsed_line_break(&mut self, br: NodeId) -> bool {
        if !self.is_html(br, &["br"]) {
            return false;
        }
        let Some(block) = self.block_around(br) else { return false };
        let stop = self.next_after(block);
        let mut at = self.next_after(br);
        while let Some(n) = at.filter(|&n| Some(n) != stop) {
            if self.is_block(n) {
                break;
            }
            if self.is_html(n, &["br"]) || self.is_shown_leaf(n) {
                return false;
            }
            at = self.next(n);
        }
        true
    }
    // "An extraneous line break is a br that has no visual effect, in that removing it from the DOM would not change
    // layout, except that a br that is the sole child of an li is not extraneous": one that ends its block's last line,
    // where that line holds something before it.
    pub(crate) fn is_extraneous_line_break(&mut self, br: NodeId) -> bool {
        let lone = self.parent_is_html(br, &["li"]) && self.arena.parent_of(br).is_some_and(|p| self.children(p).len() == 1);
        if lone || !self.is_collapsed_line_break(br) {
            return false;
        }
        let Some(block) = self.block_around(br) else { return false };
        let mut at = br;
        while let Some(n) = self.previous(at).filter(|&n| n != block) {
            if self.is_html(n, &["br"]) || self.is_block(n) || self.block_around(n) != Some(block) {
                return false;
            }
            if self.is_shown_leaf(n) {
                return true;
            }
            at = n;
        }
        false
    }
    // The nearest ancestor of `id` that is a block node, or its root.
    fn block_around(&mut self, id: NodeId) -> Option<NodeId> {
        let mut block = self.arena.parent_of(id)?;
        while !self.is_block(block) {
            let Some(up) = self.arena.parent_of(block) else { break };
            block = up;
        }
        Some(block)
    }
    // Text that shows, or an image — or anything else drawn as one (a video, a control, a frame), which the draft, naming
    // `img` alone, would take for nothing.
    fn is_shown_leaf(&mut self, id: NodeId) -> bool {
        self.is_image(id) || (self.is_text(id) && !self.is_collapsed_whitespace(id))
    }
    pub(crate) fn is_image(&self, id: NodeId) -> bool {
        const DRAWN: [&str; 15] =
            ["img", "audio", "button", "canvas", "embed", "iframe", "input", "meter", "object", "progress", "select", "svg", "math", "textarea", "video"];
        self.arena.get(id).is_some_and(|n| n.kind == NodeKind::Element && DRAWN.contains(&&*n.local_name))
    }
    // "A collapsed block prop is either a collapsed line break that is not an extraneous line break, or an Element that is
    // an inline node and whose children are all either invisible or collapsed block props and that has at least one child
    // that is a collapsed block prop."
    pub(crate) fn is_collapsed_block_prop(&mut self, id: NodeId) -> bool {
        if self.is_html(id, &["br"]) {
            return self.is_collapsed_line_break(id) && !self.is_extraneous_line_break(id);
        }
        if !self.arena.is_element(id) || self.is_block(id) {
            return false;
        }
        let arena = self.arena;
        let mut found = false;
        for &c in arena.get(id).map_or(&[][..], |n| &n.children[..]) {
            let prop = on_deep_stack(|| self.is_collapsed_block_prop(c));
            if !prop && self.is_visible(c) {
                return false;
            }
            found |= prop;
        }
        found
    }
    // "Something is visible if it is a node that either is a block node, or a Text node that is not a collapsed
    // whitespace node, or an img, or a br that is not an extraneous line break, or any node with a visible descendant;
    // excluding any node with an inclusive ancestor Element whose "display" property has resolved value "none"."
    pub(crate) fn is_visible(&mut self, id: NodeId) -> bool {
        !self.undisplayed(id) && self.shows(id)
    }
    // (…`id` or a descendant of it, none looked at beneath what is not displayed — a walk, not a recursion: a tree
    // may be deeper than the stack)
    pub(crate) fn shows(&mut self, id: NodeId) -> bool {
        let stop = self.next_after(id);
        let mut at = Some(id);
        while let Some(n) = at.filter(|&n| Some(n) != stop) {
            if self.arena.is_element(n) && self.display(n) == "none" {
                at = self.next_after(n);
                continue;
            }
            if self.is_block(n) || self.is_shown_leaf(n) {
                return true;
            }
            if self.is_html(n, &["br"]) && !self.is_extraneous_line_break(n) {
                return true;
            }
            at = self.next(n);
        }
        false
    }
    // "A formattable node is an editable visible node that is either a Text node, an img, or a br." — and a `<textarea>`, none
    // of whose text is (Chrome, Firefox).
    pub(crate) fn is_formattable(&mut self, id: NodeId) -> bool {
        let shown = self.is_text(id) && !self.parent_is_html(id, &["textarea"]);
        (shown || self.is_html(id, &["img", "br", "textarea"])) && self.is_editable(id) && self.is_visible(id)
    }

    // "A node node is contained in a live range range if node's root is range's root, and (node, 0) is after range's
    // start, and (node, node's length) is before range's end."
    pub(crate) fn is_contained(&self, id: NodeId, (start, end): Range) -> bool {
        use std::cmp::Ordering::{Greater, Less};
        crate::ranges::compare_points(self.arena, (id, 0), start) == Some(Greater) && crate::ranges::compare_points(self.arena, (id, self.length(id)), end) == Some(Less)
    }
    // "A node is effectively contained in a range if the range is not collapsed, and at least one of the following
    // holds: …" — contained; the start's or the end's Text node where the range takes some of it; or a node all of whose
    // children are, the range cutting no Text of it short.
    pub(crate) fn is_effectively_contained(&self, id: NodeId, range: Range) -> bool {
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
        let inside = |node: NodeId| node != id && self.arena.is_inclusive_ancestor(id, node);
        !self.children(id).is_empty()
            && self.children(id).iter().all(|&c| on_deep_stack(|| self.is_effectively_contained(c, range)))
            && (!inside(start.0) || !self.is_text(start.0) || start.1 == 0)
            && (!inside(end.0) || !self.is_text(end.0) || end.1 == self.length(end.0))
    }
    // The first node at or after the range's start that it may contain — the child at an element's offset, a Text
    // start itself — and the first after its end: none before the one or from the other on is contained, effectively
    // or not, so a walk between the two looks at the range's own nodes and not at its containers' other children.
    pub(crate) fn span(&self, (start, end): Range) -> (Option<NodeId>, Option<NodeId>) {
        let from = |(node, offset): Point| self.children(node).get(offset as usize).copied().or_else(|| self.next_after(node));
        let first = if self.is_text(start.0) { Some(start.0) } else { from(start) };
        let stop = if self.is_text(end.0) { self.next_after(end.0) } else { from(end) };
        (first, stop)
    }
    // The formattable nodes effectively contained in the range, in tree order (a formattable node has no children, so
    // none is a container of the range's).
    pub(crate) fn formattable_in(&mut self, range: Range) -> Vec<NodeId> {
        if range.0 == range.1 {
            return Vec::new();
        }
        if let Some((_, found)) = self.kept.formattable.as_ref().filter(|(of, _)| *of == range) {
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
        self.kept.formattable = Some((range, found.clone()));
        found
    }

    // The "effective command value" of a node for a command.
    pub(crate) fn effective_value(&mut self, node: NodeId, style: Style) -> Option<String> {
        let mut node = if self.arena.is_element(node) { node } else { self.arena.parent_of(node).filter(|&p| self.arena.is_element(p))? };
        let parent_element = |q: &Self, n: NodeId| q.arena.parent_of(n).filter(|&p| q.arena.is_element(p));
        match style {
            // "While the resolved value of "background-color" on node is any fully transparent value, and node's parent
            // is an Element, set node to its parent."
            Style::Background => {
                loop {
                    let color = self.css(node, "background-color");
                    let transparent = matches!(color.as_str(), "" | "transparent" | "rgba(0, 0, 0, 0)");
                    match parent_element(self, node).filter(|_| transparent) {
                        Some(parent) => node = parent,
                        None => return Some(color),
                    }
                }
            }
            // "…affected by subscript / superscript: While node is an inline node: if node is a sub / a sup, …"
            Style::Sub | Style::Super => {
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
            Style::Strike | Style::Underline => {
                let line = if style == Style::Strike { "line-through" } else { "underline" };
                let mut at = Some(node);
                while let Some(n) = at {
                    if self.css(n, "text-decoration-line").split(' ').any(|l| l == line) {
                        return Some(line.to_owned());
                    }
                    at = parent_element(self, n);
                }
                None
            }
            // "…let node be its nearest inclusive ancestor that is an a element with an href attribute": that attribute
            Style::Link => {
                let mut at = Some(node);
                while let Some(n) = at.filter(|&n| self.href(n).is_none()) {
                    at = self.arena.parent_of(n);
                }
                at.and_then(|n| self.href(n))
            }
            // (…a keyword's of a `monospace` font, whose medium is 13 pixels, not 16, by that keyword: Chrome)
            Style::Size => {
                let size = self.css(node, "font-size");
                let keyword = MONOSPACE_SIZES.iter().position(|&s| s == size).filter(|_| self.css(node, "font-family") == "monospace");
                Some(keyword.map_or(size, |k| format!("{}px", FONT_SIZES[k].1)))
            }
            _ => style.property().map(|property| self.css(node, property)),
        }
    }

    // "The alignment value of a node": its nearest inclusive ancestor Element that is not inline or undisplayed, and
    // that one's `text-align` — "start" and "end" by its direction.
    pub(crate) fn alignment(&mut self, node: NodeId) -> &'static str {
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
    pub(crate) fn block_start(&mut self, (node, offset): Point) -> bool {
        if self.arena.parent_of(node).is_none() && offset == 0 {
            return true;
        }
        let Some(&child) = offset.checked_sub(1).and_then(|i| self.children(node).get(i as usize)) else { return false };
        self.is_visible(child) && (self.is_block(child) || self.is_html(child, &["br"]))
    }
    pub(crate) fn block_end(&mut self, (node, offset): Point) -> bool {
        if self.arena.parent_of(node).is_none() && offset == self.length(node) {
            return true;
        }
        let Some(&child) = self.children(node).get(offset as usize) else { return false };
        self.is_visible(child) && self.is_block(child)
    }
    // The line a caret before the first of an element's blocks, or after the last, is on: that block's (Chrome — where the
    // caret shows; the draft has it on none, a command doing nothing there, as it does between two, and Firefox makes a new
    // block).
    pub(crate) fn on_line(&mut self, (mut node, mut offset): Point) -> Point {
        while self.arena.is_element(node) {
            let beside = |q: &Self, step: Option<u32>| step.and_then(|i| q.children(node).get(i as usize).copied());
            let (before, after) = (beside(self, offset.checked_sub(1)), beside(self, Some(offset)));
            let mut block = |n: Option<NodeId>| n.filter(|&n| self.is_block(n) && self.is_editable(n) && self.is_visible(n));
            let (above, below) = (block(before), block(after));
            // (…a `<br>` alone on its line, before nothing else that line has: Chrome, Firefox)
            let alone = before.filter(|&n| self.is_html(n, &["br"]) && self.block_start((node, offset - 1)) | (offset == 1)).is_some();
            (node, offset) = match (above, below) {
                _ if alone && (after.is_none() || below.is_some()) => return (node, offset - 1),
                (_, Some(below)) if before.is_none() => (below, 0),
                (Some(above), None) if after.is_none() => (above, self.length(above)),
                _ => break,
            };
        }
        (node, offset)
    }
    // Where the line before the one `end` starts ends, short of `start`: what a selection reaches that takes nothing of the
    // line it ends at (none: it takes some, or no line starts there).
    fn line_before(&mut self, start: Point, end: Point) -> Option<Point> {
        if self.arena.is_element(end.0) && self.child(end).is_none() {
            return None;
        }
        if !crate::editing::line_starts_at(self.arena, end) && !crate::editing::at_line_edge(self.arena, end, false) {
            return None;
        }
        let host = self.host_of(start.0);
        let mut at = if self.is_text(end.0) { (end.0, 0) } else { end };
        loop {
            at = match self.child_before(at) {
                None if Some(at.0) == host => return None,
                None => self.before(at.0)?,
                Some(child) if self.is_html(child, &["br"]) || self.is_visible(child) => break,
                Some(_) => (at.0, at.1 - 1),
            };
        }
        (crate::ranges::compare_points(self.arena, start, at) == Some(std::cmp::Ordering::Less)).then_some(at)
    }
    // A selection without the line it ends at the start of.
    pub(crate) fn without_line_start(&mut self, (start, end): Range) -> Range {
        let last = if start == end { None } else { self.line_before(start, end) };
        (start, last.unwrap_or(end))
    }
    // The list item `node` is, or is in.
    pub(crate) fn item_round(&self, node: NodeId) -> Option<NodeId> {
        std::iter::once(node).chain(self.ancestors(node)).find(|&n| self.is_html(n, &["li"]))
    }
    // A selection within an item that ends at the start of one of its lines, ending with the item: what a list, or an
    // indentation, takes of it (Chrome, Firefox).
    pub(crate) fn with_item(&mut self, range: Range) -> Range {
        let (start, end) = range;
        let last = self.without_line_start(range).1;
        match self.item_round(end.0) {
            Some(li) if last != end && [start, last].iter().all(|at| self.item_round(at.0) == Some(li)) => (start, (li, self.length(li))),
            _ => range,
        }
    }
    // "Block-extend a range": out to the block boundary points round it — the `li` holding an end taken whole — short of its
    // editing host's edges, which end its lines whatever holds it. (…the innermost, where the draft, which has moved every
    // sublist out of its item, takes the outermost; the line it ends at the start of none of it: Chrome,
    // Firefox and web-platform-tests' insertunorderedlist, where the draft takes that too; and no list whose items have
    // white space beside them, where the draft goes on past it: Chrome, Firefox)
    pub(crate) fn block_extend(&mut self, range: Range) -> Range {
        self.extend(range, true)
    }
    // …to the edges of its lines, in an item or not.
    pub(crate) fn line_extend(&mut self, range: Range) -> Range {
        self.extend(range, false)
    }
    fn extend(&mut self, (start, end): Range, items: bool) -> Range {
        let host = self.host_of(start.0);
        let last = if start == end { None } else { self.line_before(start, end) };
        let (start, end) = if start == end { (self.on_line(start), self.on_line(end)) } else { (start, end) };
        let li_of = |q: &Self, node: NodeId| std::iter::successors(Some(node), |&n| q.arena.parent_of(n)).take_while(|&n| items && Some(n) != host).find(|&n| q.is_html(n, &["li"]));
        let before = |q: &Self, node: NodeId| q.arena.parent_of(node).filter(|_| Some(node) != host).map(|p| (p, q.arena.child_index(node) as u32));
        let item = li_of(self, start.0).and_then(|li| before(self, li));
        let mut s = item.unwrap_or(start);
        if item.is_none() && !self.block_start(s) {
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
        let whole = last.or_else(|| li_of(self, end.0).and_then(|li| after(self, li)));
        let mut e = whole.unwrap_or(end);
        if whole.is_none() && !self.block_end(e) {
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
    // A block-extended range, out to take whole each list of the kind `tag` that it leaves no item of.
    pub(crate) fn with_whole_lists(&self, (start, end): Range, tag: &str) -> Range {
        let out = |(list, offset): Point, step: isize| {
            let (before, after) = self.children(list).split_at_checked(offset as usize)?;
            let left = if step < 0 { before } else { after };
            let is_whole = self.is_html(list, &[tag]) && left.iter().all(|&n| self.is_between_items(n));
            self.arena.parent_of(list).filter(|_| is_whole).map(|parent| (parent, self.arena.child_index(list) as u32 + u32::from(step > 0)))
        };
        let (opens, closes) = (out(start, -1), out(end, 1));
        // (…one the other end is in too only with that)
        let moves = |at: Point, other: Point, goes: bool| !crate::editing::within(self.arena, at.0, other.0) || at.0 == other.0 && goes;
        (opens.filter(|_| moves(start, end, closes.is_some())).unwrap_or(start), closes.filter(|_| moves(end, start, opens.is_some())).unwrap_or(end))
    }
    // The nodes contained in the range that `keep` keeps — `outermost`: none of them a descendant of one before it.
    pub(crate) fn contained_in(&mut self, range: Range, mut keep: impl FnMut(&mut Self, NodeId) -> bool, outermost: bool) -> Vec<NodeId> {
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
    pub(crate) fn aligned(&mut self, range: Range) -> Vec<NodeId> {
        let (extended, host) = (self.block_extend(range), self.host_of(range.0.0));
        self.contained_in(extended, |q, n| q.children(n).is_empty() && host.is_some_and(|h| q.is_editable_in(n, h)) && q.is_visible(n), false)
    }

    // "The selection's list state": of the block-extended range, the editable nodes that are lists, children of
    // lists, or what a list item may hold — "ol" or "ul" where all are of the one kind, "mixed" where both kinds are
    // there, "mixed ol" / "mixed ul" where one is among what is no list's, "none" otherwise.
    pub(crate) fn list_state(&mut self, range: Range) -> &'static str {
        let (extended, host) = (self.block_extend(range), self.host_of(range.0.0));
        let nodes = self.contained_in(
            extended,
            |q, n| host.is_some_and(|h| q.is_listed_in(n, h)),
            true,
        );
        // (…a list of lists alone the lists it holds: what a command makes of it, Chrome's and Firefox's answer)
        let nodes: Vec<NodeId> = nodes.into_iter().flat_map(|n| self.lists_of(n)).collect();
        if nodes.is_empty() {
            return "none";
        }
        let of = |q: &Self, n: NodeId, list: &str| {
            q.is_html(n, &[list]) || q.parent_is_html(n, &[list]) || (q.parent_is_html(n, &["li"]) && q.arena.parent_of(n).is_some_and(|li| q.parent_is_html(li, &[list])))
        };
        // (…a sublist the selection starts right after, at the end of its item, among what it takes)
        let (start, end) = self.without_line_start(range);
        let selected = (self.end_of_last_item(start).filter(|_| start != end).unwrap_or(start), end);
        let holds = |q: &Self, n: NodeId, list: &str| {
            let stop = q.next_after(n);
            std::iter::successors(q.next(n), |&d| q.next(d)).take_while(|&d| Some(d) != stop).any(|d| q.is_html(d, &[list]) && q.reaches_into(selected, d))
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
    // The list state a page is told of: none of items of one kind of list with one of the other in them, which the draft has
    // mixed (Chrome, Firefox).
    pub(crate) fn reported_list_state(&mut self, range: Range) -> &'static str {
        let (extended, host) = (self.block_extend(range), self.host_of(range.0.0));
        let nodes = self.contained_in(extended, |q, n| host.is_some_and(|h| q.is_listed_in(n, h)), true);
        let is_mixed = [("ol", "ul"), ("ul", "ol")].into_iter().any(|(list, other)| {
            nodes.iter().all(|&n| self.is_html(n, &["li"]) && self.parent_is_html(n, &[list])) && nodes.iter().any(|&n| self.has_descendant(n, |q, d| q.is_html(d, &[other])))
        });
        if is_mixed {
            return "none";
        }
        let state = self.list_state(range);
        // (…nor where it ends in no list, right at the start of a block the commands leave out of it: Chrome, Firefox)
        let past = matches!(state, "ol" | "ul") && self.without_line_start(range).1 != range.1 && self.list_state((range.1, range.1)) == "none";
        match state {
            "ol" if past => "mixed ol",
            "ul" if past => "mixed ul",
            _ => state,
        }
    }
    // `id`, or the lists it holds where it is a list of nothing else.
    fn lists_of(&self, id: NodeId) -> Vec<NodeId> {
        let of_lists = |n: NodeId| {
            let mut elements = self.children(n).iter().filter(|&&c| self.arena.is_element(c)).peekable();
            self.is_html(n, &["ol", "ul"]) && elements.peek().is_some() && elements.all(|&c| self.is_html(c, &["ol", "ul"]))
        };
        let mut lists = vec![id];
        while lists.iter().any(|&n| of_lists(n)) {
            lists = lists.into_iter().flat_map(|n| if of_lists(n) { self.children(n).iter().copied().filter(|&c| self.arena.is_element(c)).collect() } else { vec![n] }).collect();
        }
        lists
    }
    // Whether a list takes `id`, of the editing host `host`, whole — a list, a list's child, or what a list item may hold —
    // or what it holds: an indentation element, and a block round others, which stays where it is (Chrome, Firefox).
    pub(crate) fn is_listed_in(&mut self, id: NodeId, host: NodeId) -> bool {
        let holds_blocks = |q: &Self| q.is_html(id, &crate::editing_blocks::FORMATTABLE_BLOCKS) && q.has_descendant(id, |q, d| q.is_prohibited(d));
        self.is_movable_in(id, host)
            && (self.is_html(id, &["ol", "ul"]) || self.parent_is_html(id, &["ol", "ul"]) || (self.allowed_in_li(id) && !self.is_indentation(id) && !holds_blocks(self)))
    }
    // "An indentation element": a `blockquote`. (…where the draft has a `div` with a margin one too, and one with other
    // attributes, or a style of more, no simple one: Chrome, Firefox)
    pub(crate) fn is_indentation(&self, id: NodeId) -> bool {
        self.is_html(id, &["blockquote"])
    }
    pub(crate) fn allowed(&self, child: NodeId, parent: NodeId) -> bool {
        allowed_child(self.arena, Child::Node(child), parent)
    }
    // …of an element of the name `child`, or as a child of an element of the name `parent` that is in no tree.
    pub(crate) fn allows(&self, parent: NodeId, child: &str) -> bool {
        allowed_child(self.arena, Child::Name(child), parent)
    }
    pub(crate) fn allowed_in(&self, id: NodeId, parent: &str) -> bool {
        match self.kind(id) {
            Some(NodeKind::Element) if parent == "li" => self.allowed_in_li(id),
            // (…a `div`, which holds what an `li` does and an `li` nothing but that)
            Some(NodeKind::Element) if parent == "div" => self.allowed_in_li(id),
            Some(NodeKind::Element) if parent == "p" => self.allowed_in_li(id) && !self.is_prohibited(id),
            Some(NodeKind::Element) if parent == "ol" => self.is_html(id, &["dir", "li", "ol", "ul"]) || !self.arena.get(id).is_some_and(|n| n.is_html()),
            // (a `span`: inline content)
            Some(NodeKind::Element) => self.allowed_in_li(id) && !self.is_prohibited(id),
            Some(NodeKind::Document | NodeKind::Fragment) | None => false,
            Some(NodeKind::Other) => false,
            Some(_) => true,
        }
    }
    // "A prohibited paragraph child": an HTML element a paragraph can't hold.
    pub(crate) fn is_prohibited(&self, id: NodeId) -> bool {
        tag_in(self.arena, id, &PROHIBITED_PARAGRAPH_CHILDREN)
    }
    // "An allowed child" of an `li` (the draft's table, for an `li` parent): a Text node; no other character data, no
    // document, fragment or doctype; an HTML element that is none a list item cannot hold.
    pub(crate) fn allowed_in_li(&self, id: NodeId) -> bool {
        const NEVER: [&str; 15] = ["body", "caption", "col", "colgroup", "frame", "frameset", "head", "html", "tbody", "td", "tfoot", "th", "thead", "tr", "li"];
        const OTHERS: [&str; 2] = ["dd", "dt"];
        match self.kind(id) {
            Some(NodeKind::Text) => true,
            Some(NodeKind::Element) => !self.is_html(id, &NEVER) && !self.is_html(id, &OTHERS),
            _ => false,
        }
    }

    // Whether `id` is an inline element with something of `covered`, the nodes a value is put on, right beside it.
    pub(crate) fn is_amid(&mut self, id: NodeId, covered: &HashSet<NodeId>) -> bool {
        self.arena.is_element(id) && self.is_inline(id) && [-1, 1].into_iter().any(|step| {
            let beside = std::iter::successors(self.arena.sibling(id, step), |&n| self.arena.sibling(n, step)).find(|&n| self.is_visible(n));
            beside.is_some_and(|n| covered.contains(&n))
        })
    }

    pub(crate) fn is_inline(&mut self, id: NodeId) -> bool {
        self.arena.get(id).is_some() && !self.is_block(id)
    }
    // Whether what a style says of `style` is put on the element `id`, all of whose content it is of: one that is alone in
    // its block and holds more than one element, or, where the selection is `inside`, a `span` or `font` with attributes.
    pub(crate) fn takes_style(&mut self, id: NodeId, style: Style, inside: bool) -> bool {
        if self.children(id).is_empty() {
            return false;
        }
        // (…a decoration by a `<u>` or a `<strike>` on none of its own; one of a `span`'s style with it there)
        let decorates = style.property().is_none() && [Style::Underline, Style::Strike].into_iter().any(|s| self.specified_value(id, s).is_some());
        if decorates {
            return inside && self.is_html(id, &["span"]) && self.is_modifiable(id);
        }
        if inside && self.is_html(id, &["font", "span"]) && self.arena.get(id).is_some_and(|n| !n.attributes.is_empty()) {
            return true;
        }
        let Some(block) = self.arena.parent_of(id).filter(|&p| self.is_block(p)) else { return false };
        let alone = self.children(block).to_vec().into_iter().all(|c| c == id || !self.is_visible(c));
        alone && !matches!(self.children(id), &[only] if self.arena.is_element(only))
    }
    // "A non-list single-line container …", and "a single-line container": one of those, an `li`, a `dt` or a `dd`. (…no
    // `xmp`, which Chrome and Firefox put a block round)
    pub(crate) fn is_non_list_single_line_container(&self, id: NodeId) -> bool {
        self.is_html(id, &["address", "div", "h1", "h2", "h3", "h4", "h5", "h6", "listing", "p", "pre"])
    }
    pub(crate) fn is_single_line_container(&self, id: NodeId) -> bool {
        self.is_non_list_single_line_container(id) || self.is_html(id, &["li", "dt", "dd"])
    }
    // The ancestors of `id`, nearest first; whether a descendant of it is what `pick` takes; its child at an index.
    pub(crate) fn ancestors(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.arena.parent_of(id), |&n| self.arena.parent_of(n))
    }
    // Whether a node shows something in itself, empty as it may be: text — white space alone where that is kept —, a `<br>`, a
    // control, another void element or atom, what is not to be edited.
    pub(crate) fn shows_something(&self, id: NodeId) -> bool {
        let Some(n) = self.arena.get(id) else { return false };
        match n.kind {
            NodeKind::Text => !n.data.is_empty() && (!crate::editing::blank(self.arena, id) || !crate::rendered::collapses_white_space(self.arena, n.parent)),
            NodeKind::Element => {
                self.is_html(id, &["br", "textarea", "select", "button", "meter", "progress"])
                    || crate::caret::caret_void(self.arena, n)
                    || crate::rendered::is_atomic_inline(self.arena, id)
                    || !self.is_editable(id)
            }
            _ => false,
        }
    }
    pub(crate) fn has_descendant(&self, id: NodeId, pick: impl Fn(&Self, NodeId) -> bool) -> bool {
        let stop = self.next_after(id);
        let mut at = self.next(id);
        while let Some(n) = at.filter(|&n| Some(n) != stop) {
            if pick(self, n) {
                return true;
            }
            at = self.next(n);
        }
        false
    }
    pub(crate) fn child(&self, (node, offset): Point) -> Option<NodeId> {
        self.children(node).get(offset as usize).copied()
    }
    pub(crate) fn child_before(&self, (node, offset): Point) -> Option<NodeId> {
        self.children(node).get((offset as usize).checked_sub(1)?).copied()
    }
    pub(crate) fn before(&self, id: NodeId) -> Option<Point> {
        Some((self.arena.parent_of(id)?, self.arena.child_index(id) as u32))
    }
    pub(crate) fn after(&self, id: NodeId) -> Option<Point> {
        self.before(id).map(|(parent, index)| (parent, index + 1))
    }

    // The nodes effectively contained in the range that `keep` keeps, in tree order.
    pub(crate) fn effectively_in(&mut self, range: Range, mut keep: impl FnMut(&mut Self, NodeId) -> bool) -> Vec<NodeId> {
        let (start, end) = range;
        if start == end {
            return Vec::new();
        }
        let mut first = start.0;
        while let Some(parent) = self.arena.parent_of(first).filter(|&p| self.is_effectively_contained(p, range)) {
            first = parent;
        }
        let stop = self.next_after(end.0);
        let mut found = Vec::new();
        let mut at = Some(first);
        // (…all of what a node the range contains holds)
        let (mut contained, mut past) = (false, None);
        while let Some(n) = at.filter(|&n| Some(n) != stop) {
            contained &= Some(n) != past;
            if !contained && self.is_contained(n, range) {
                (contained, past) = (true, self.next_after(n));
            }
            if (contained || self.is_effectively_contained(n, range)) && keep(self, n) {
                found.push(n);
            }
            at = self.next(n);
        }
        found
    }

    // An element's inline style: the block its `style` attribute declares, one property of it ('' for none), and the
    // properties it sets — a text decoration's longhands the one property they are set as.
    pub(crate) fn inline_style(&self, id: NodeId) -> Option<Key> {
        let text = self.arena.get(id)?.style_declarations().filter(|t| !t.is_empty())?;
        let quirks = self.arena.document_mode(Some(self.arena.shadow_including_root(id))).0;
        Some(Key::new(text, crate::cssom_decl::Kind::Style, quirks, "about:blank"))
    }
    pub(crate) fn inline_value(&self, id: NodeId, property: &str) -> String {
        self.inline_style(id).map_or_else(String::new, |key| crate::cssom_decl::value(&key, None, property))
    }
    pub(crate) fn inline_names(&self, id: NodeId) -> Vec<String> {
        let mut names = self.inline_style(id).map_or_else(Vec::new, |key| crate::cssom_decl::names(&key, None));
        for name in &mut names {
            if name.starts_with("text-decoration-") {
                name.truncate("text-decoration".len());
            }
        }
        names.dedup();
        names
    }
    pub(crate) fn is_link(&self, id: NodeId) -> bool {
        self.href(id).is_some()
    }
    fn href(&self, id: NodeId) -> Option<String> {
        self.arena.get(id).filter(|n| n.is_html_named("a")).and_then(|n| n.plain_attr("href")).map(str::to_owned)
    }

    // "The specified command value" of an element for a command: what the element itself says of it.
    pub(crate) fn specified_value(&mut self, id: NodeId, style: Style) -> Option<String> {
        if !self.arena.is_element(id) {
            return None;
        }
        match style {
            Style::Background if self.display(id) != "inline" => return None,
            Style::Link => return self.href(id),
            Style::Sub | Style::Super => {
                if let Some((_, value)) = [("sup", "superscript"), ("sub", "subscript")].into_iter().find(|(tag, _)| self.is_html(id, &[tag])) {
                    return Some(value.to_owned());
                }
                // (…or a `vertical-align` of its own, which a script takes the place of: Chrome, Firefox and the draft's
                // tests)
                let aligned = self.inline_value(id, "vertical-align");
                return (!aligned.is_empty() && self.display(id) == "inline").then_some(aligned);
            }
            // (…not a `del`'s or an `ins`'s, an edit it marks and no style: Chrome, Firefox and the draft's tests, where it
            // has them so)
            Style::Strike | Style::Underline => {
                let (line, tags): (&str, &[&str]) = if style == Style::Strike { ("line-through", &["s", "strike"]) } else { ("underline", &["u"]) };
                let lines = self.inline_value(id, "text-decoration-line");
                let says = if lines.is_empty() { self.is_html(id, tags) } else { lines.split(' ').any(|l| l == line) };
                return says.then(|| line.to_owned());
            }
            _ => {}
        }
        let property = style.property()?;
        let inline = self.inline_value(id, property);
        if !inline.is_empty() {
            return Some(inline);
        }
        let n = self.arena.get(id)?;
        let attribute = |name| n.plain_attr(name).map(str::to_owned);
        match style {
            Style::Color if n.is_html_named("font") => attribute("color"),
            Style::Font if n.is_html_named("font") => attribute("face"),
            Style::Size if n.is_html_named("font") => {
                let size = crate::editing_commands::legacy_font_size(n.plain_attr("size")?)?;
                Some(FONT_SIZES[size as usize - 1].0.to_owned())
            }
            Style::Bold if self.is_html(id, &["b", "strong"]) => Some("bold".to_owned()),
            Style::Italic if self.is_html(id, &["i", "em"]) => Some("italic".to_owned()),
            _ => None,
        }
    }
    // …of the nearest inclusive ancestor of a node that says something, and which that is.
    pub(crate) fn nearest_specified(&mut self, node: NodeId, style: Style) -> Option<(NodeId, String)> {
        let mut at = if self.arena.is_element(node) { Some(node) } else { self.arena.parent_of(node) };
        while let Some(element) = at.filter(|&n| self.arena.is_element(n)) {
            if let Some(value) = self.specified_value(element, style) {
                return Some((element, value));
            }
            at = self.arena.parent_of(element);
        }
        None
    }
    // "Two quantities are equivalent values for a command if either both are null, or both are strings and they're equal
    // and the command does not define any equivalent values, or …": a weight by name or number, a colour however written —
    // and a font family list however quoted.
    pub(crate) fn equivalent(&self, style: Style, a: Option<&str>, b: Option<&str>) -> bool {
        let (Some(a), Some(b)) = (a, b) else { return a.is_none() && b.is_none() };
        if a == b {
            return true;
        }
        match style {
            Style::Bold => {
                let number = |v: &str| match v {
                    "bold" => "700".to_owned(),
                    "normal" => "400".to_owned(),
                    _ => v.to_owned(),
                };
                number(a) == number(b)
            }
            Style::Color | Style::Background => self.color(a) == self.color(b),
            Style::Font => family(a) == family(b),
            _ => false,
        }
    }
    // "…loosely equivalent values for a command if either they are equivalent values for the command, or if the command is
    // the fontSize command; one of the quantities is one of "x-small", …, or "xxx-large"; and the other quantity is the
    // resolved value of "font-size" on a font element whose size attribute has the corresponding value set."
    pub(crate) fn loosely_equivalent(&self, style: Style, a: Option<&str>, b: Option<&str>) -> bool {
        let sized = |keyword: Option<&str>, pixels: Option<&str>| {
            let size = FONT_SIZES.iter().find(|(k, _)| Some(*k) == keyword);
            size.is_some_and(|(_, px)| pixels.and_then(|p| p.strip_suffix("px")) == Some(&px.to_string()))
        };
        self.equivalent(style, a, b) || (style == Style::Size && (sized(a, b) || sized(b, a)))
    }
    // A colour as CSS serializes it, none for `currentcolor` and what is no colour.
    pub(crate) fn color(&self, value: &str) -> Option<String> {
        if value.eq_ignore_ascii_case("currentcolor") {
            return None;
        }
        crate::style::parse_color(Some(self.engine), self.arena, value, "").map(|c| style_traits::ToCss::to_css_string(&c))
    }
    // …and as a hex triplet, where it is opaque.
    pub(crate) fn simple_color(&self, value: &str) -> Option<String> {
        let color = self.color(value)?;
        let channels: Vec<u8> = color.strip_prefix("rgb(")?.strip_suffix(')')?.split(", ").map(str::parse).collect::<Result<_, _>>().ok()?;
        Some(format!("#{}", channels.iter().map(|c| format!("{c:02x}")).collect::<String>()))
    }

    // "A modifiable element is a b, em, i, s, span, strike, strong, sub, sup, or u element with no attributes except
    // possibly style; or a font element with no attributes except possibly style, color, face, and/or size; or an a element
    // with no attributes except possibly style and/or href."
    pub(crate) fn is_modifiable(&self, id: NodeId) -> bool {
        let Some(n) = self.arena.get(id).filter(|n| n.kind == NodeKind::Element && n.is_html()) else { return false };
        let of: &[&str] = match &*n.local_name {
            "b" | "em" | "i" | "s" | "span" | "strike" | "strong" | "sub" | "sup" | "u" => &["style"],
            "font" => &["style", "color", "face", "size"],
            "a" => &["style", "href"],
            _ => return false,
        };
        n.attributes.iter().all(|(k, _)| of.contains(&k.as_str()))
    }
    // A `font` with no attributes but those that say a font's.
    pub(crate) fn is_plain_font(&self, id: NodeId) -> bool {
        self.is_html(id, &["font"]) && self.is_modifiable(id) && self.arena.get(id).is_some_and(|n| n.plain_attr("style").is_none())
    }
    // Whether an element that says more than a command's value is split round what the command takes of it, the rest left as
    // the page wrote it: one with no attributes but those of a style (`<span style="color: red; font-size: 9px">`) — of a link or a
    // script, any element (Chrome, Firefox, where the draft puts the new value in it).
    pub(crate) fn is_split_round(&self, id: NodeId, style: Style) -> bool {
        matches!(style, Style::Link | Style::Sub | Style::Super) || self.is_plain_font(id) || (self.is_html(id, &["span"]) && self.is_modifiable(id))
    }
    // "A simple modifiable element is an HTML element for which at least one of the following holds: …" — a modifiable one
    // with no attribute, or one that says one thing alone.
    pub(crate) fn is_simple_modifiable(&self, id: NodeId) -> bool {
        if !self.is_modifiable(id) {
            return false;
        }
        let Some(n) = self.arena.get(id) else { return false };
        let [(only, _)] = &n.attributes[..] else { return n.attributes.is_empty() };
        if only != "style" {
            return true;
        }
        let names = self.inline_names(id);
        match (&names[..], &*n.local_name) {
            ([], _) => true,
            ([name], "b" | "strong") => name == "font-weight",
            ([name], "i" | "em") => name == "font-style",
            ([name], "a" | "font" | "span" | "s" | "strike" | "u") if name == "text-decoration" => {
                matches!(self.inline_value(id, "text-decoration").as_str(), "line-through" | "underline" | "overline" | "none")
            }
            ([_], "a" | "font" | "span") => true,
            _ => false,
        }
    }

    // "A node … follows a line break if …" — nothing visible of its line before it — and "precedes a line break".
    pub(crate) fn follows_line_break(&mut self, node: NodeId) -> bool {
        let mut at = (node, 0);
        while !self.block_start(at) && !self.block_end(at) {
            if self.child_before(at).is_some_and(|c| self.is_visible(c)) {
                return false;
            }
            at = match self.child_before(at) {
                Some(c) => (c, self.length(c)),
                None => match self.before(at.0) {
                    Some(place) => place,
                    None => return true,
                },
            };
        }
        true
    }
    pub(crate) fn precedes_line_break(&mut self, node: NodeId) -> bool {
        let mut at = (node, self.length(node));
        while !self.block_start(at) && !self.block_end(at) {
            if self.child(at).is_some_and(|c| self.is_visible(c)) {
                return false;
            }
            at = match self.child(at) {
                Some(c) => (c, 0),
                None => match self.after(at.0) {
                    Some(place) => place,
                    None => return true,
                },
            };
        }
        true
    }
}
// A font family list as CSS serializes it.
fn family(value: &str) -> String {
    let key = Key::new("", crate::cssom_decl::Kind::Style, false, "about:blank");
    match crate::cssom_decl::set(&key, None, "font-family", value, false) {
        Some(written) => crate::cssom_decl::value(&Key::new(&written.text, crate::cssom_decl::Kind::Style, false, "about:blank"), None, "font-family"),
        None => value.to_owned(),
    }
}

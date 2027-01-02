// Deleting in an editing host — what Backspace and Delete do, by a character or (with Control) a word — the engine's:
// the range the selection is, or, where it is collapsed, the one from the caret to the place a step takes it (caret.rs
// `caret_step`, `caret_word_step`: past an atom, a `<br>`, across a block's edge); its contents deleted (range_contents.rs
// `delete`); a range across blocks joining them (`join`), one across a table's cells emptying them; the inline elements
// a deletion emptied removed, and a block it emptied — the host too — held open by a `<br>` (Chrome). Every change of
// children the engine's change; the bindings finish them as the op returns and put the caret where it says.

use crate::caret::Step;
use crate::dom::{realm, NodeData, NodeId, NodeKind, RealmArena};
use crate::editing::{edge, inline_level, selection_host, blank, block_of, cell_of, inline_content, island_of, line_edge, line_starts_at, table_part, within, Edge};
use crate::editing_draft::{Draft, Values};
use crate::editing_insert::{tag_in, Edit, Inserted};
use crate::editing_terms::{Range, Style};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "editDelete", edit_delete);
    crate::dom::register(scope, ns, "deletionRange", deletion_range_op);
}

// Whether an island holds an editing host of its own — what no step deletes (Chrome).
fn holds_host(arena: &RealmArena, island: NodeId) -> bool {
    crate::focus::descendants(arena, island).into_iter().any(|c| arena.get(c).is_some_and(|d| d.contenteditable_state() == Some(true)))
}
// Whether `id` is a void element laid out as a block (`<hr>`, a block `<img>`): one a step takes it takes whole, and joins
// nothing (Chrome).
pub(crate) fn block_atom(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| n.kind == NodeKind::Element && !n.is_html_named("br") && crate::caret::caret_void(arena, n))
        && inline_level(arena, id) == Some(false)
}
// What a step from the line beside a block atom does with it (Chrome, which Firefox joins in but where it says).
enum Beside {
    // Takes it whole: an `<hr>`, and a control on from the line before it (Firefox joins the lines round them).
    Taken,
    // …and goes on to the line past it, the two joined: a media element or a canvas (Firefox on, not back).
    Crossed,
    // Stops at its near side: an image, say, which the line after it is joined beside, back.
    Kept,
}
fn beside_atom(arena: &RealmArena, atom: NodeId, forward: bool) -> Beside {
    match arena.get(atom).map(|n| &*n.local_name) {
        Some("hr") => Beside::Taken,
        Some("input") if forward => Beside::Taken,
        _ if media(arena, atom) => Beside::Crossed,
        _ => Beside::Kept,
    }
}
// The empty line a place right after a block atom that stays is on, its `<br>`: a step back takes it, not the atom (Chrome,
// Firefox).
fn line_after_atom(arena: &RealmArena, place: (NodeId, u32)) -> Option<Range> {
    let br = beside(arena, place, true).filter(|&n| crate::rendered::is_line_break(arena, n))?;
    let atom = nearest(arena, place.0, place.1, false).filter(|&n| block_atom(arena, n))?;
    matches!(beside_atom(arena, atom, false), Beside::Kept).then(|| (place, (place.0, arena.child_index(br) as u32 + 1)))
}
// Whether `id` is a block a join can move content into or out of: an editable one that holds content — no void element,
// no table's part.
fn joinable(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| n.kind == NodeKind::Element && !crate::caret::caret_void(arena, n))
        && inline_level(arena, id) == Some(false)
        && !table_part(arena, id)
        && arena.editing_host(id).is_some()
}
// The child of `parent` nearest the place before its `at`th child on one side — the one at it (forward) or before it —
// past text of white space alone.
pub(crate) fn nearest(arena: &RealmArena, parent: NodeId, at: u32, forward: bool) -> Option<NodeId> {
    let kids = &arena.get(parent)?.children;
    let mut k = (at as usize).min(kids.len());
    loop {
        let n = if forward { *kids.get(k)? } else { *kids.get(k.checked_sub(1)?)? };
        if !blank(arena, n) {
            return Some(n);
        }
        k = if forward { k + 1 } else { k - 1 };
    }
}
// The nearest line past a block island whose place in `parent` is `at`, further on (`forward`) or back: the place at its
// near edge, past the end of the blocks the island's place is the edge of, short of `host` and of a table's cell
// (`<ul><li>a</li><li contenteditable=false>x</li></ul><p>b</p>`: the `<p>`'s), and past every other island before it, an
// inline one its line starts with too — none where a table, a void block or an island that holds a host is, nor, on past a
// non-editable table, where the line holds islands alone. From the caret's place `from`, on a line or between blocks: from
// that a line that starts with text alone, and back no island past the first; back from a line right in `parent`, no further
// than a non-editable table past others, which stays (Chrome, Firefox).
fn line_past(arena: &RealmArena, (parent, at): (NodeId, u32), host: NodeId, forward: bool, from: (NodeId, u32)) -> Option<(NodeId, u32)> {
    let limit = cell_of(arena, parent, host);
    let on_line = !between_blocks(arena, from);
    let stops = !forward && on_line && block_of(arena, from.0, host) == block_of(arena, parent, host);
    let table = |n: NodeId| arena.get(n).is_some_and(|d| d.is_html_named("table"));
    let mut tabled = nearest(arena, parent, at, !forward).is_some_and(table);
    let past = |n: NodeId| arena.child_index(n) as u32 + forward as u32;
    let island = |n: NodeId| arena.is_element(n) && arena.editing_host(n).is_none() && !holds_host(arena, n);
    let (mut up, mut at) = (parent, at);
    let (mut entered, mut inline) = (false, false);
    loop {
        let Some(n) = nearest(arena, up, at, forward) else {
            if up == limit || inline {
                return None;
            }
            (up, at) = (arena.parent_of(up)?, past(up));
            continue;
        };
        let d = arena.get(n)?;
        let on = d.is_html_named("br") || inline_content(arena, n);
        if d.kind == NodeKind::Text {
            return Some((n, if forward { 0 } else { d.data.len() as u32 }));
        } else if on && forward && on_line && !entered && island(n) {
            (at, inline) = (past(n), true);
        } else if on && tabled && forward && islands_alone(arena, n) {
            return None;
        } else if on {
            if !on_line && crate::editing_insert::line_start(arena, n).is_none() {
                return None;
            }
            // (…back, before the `<br>` that ends it)
            return Some((up, arena.child_index(n) as u32 + (!forward && !d.is_html_named("br")) as u32));
        } else if inline {
            return None;
        } else if d.kind == NodeKind::Element && joinable(arena, n) {
            let length = d.children.len() as u32;
            if nearest(arena, n, if forward { 0 } else { length }, forward).is_none() {
                return on_line.then_some((n, 0));
            }
            (up, at, entered) = (n, if forward { 0 } else { length }, true);
        } else if stops && table(n) && island(n) {
            return Some((up, at));
        } else if d.kind != NodeKind::Element || (island(n) && (on_line || forward)) {
            tabled |= table(n);
            at = past(n);
        } else {
            return None;
        }
    }
}
// Whether the line that goes on from the child `first` of its parent shows non-editable islands alone.
fn islands_alone(arena: &RealmArena, first: NodeId) -> bool {
    let next = |&n: &NodeId| arena.sibling(n, 1).filter(|&n| inline_content(arena, n));
    std::iter::successors(Some(first), next).all(|n| {
        blank(arena, n) || arena.get(n).is_some_and(|d| d.kind == NodeKind::Element && (arena.editing_host(n).is_none() || d.children.first().is_some_and(|&c| inline_content(arena, c) && islands_alone(arena, c))))
    })
}
// Whether a place is between blocks, on no line.
fn between_blocks(arena: &RealmArena, (node, offset): (NodeId, u32)) -> bool {
    blocks_alone(arena, |forward| nearest(arena, node, offset, forward))
}
// …whatever comments are there too.
fn between_blocks_and_comments(arena: &RealmArena, (node, offset): (NodeId, u32)) -> bool {
    blocks_alone(arena, |forward| {
        let mut at = offset;
        loop {
            let n = nearest(arena, node, at, forward)?;
            if arena.get(n)?.kind != NodeKind::Comment {
                return Some(n);
            }
            at = arena.child_index(n) as u32 + u32::from(forward);
        }
    })
}
fn blocks_alone(arena: &RealmArena, side: impl Fn(bool) -> Option<NodeId>) -> bool {
    let mut sides = [false, true].into_iter().filter_map(side).peekable();
    sides.peek().is_some() && sides.all(|n| inline_level(arena, n) == Some(false))
}
// The child a place between children has on the side a step goes: the one after it (forward) or before it.
fn beside(arena: &RealmArena, (node, offset): (NodeId, u32), forward: bool) -> Option<NodeId> {
    let n = arena.get(node).filter(|n| n.kind == NodeKind::Element)?;
    if forward { n.children.get(offset as usize).copied() } else { (offset as usize).checked_sub(1).and_then(|k| n.children.get(k).copied()) }
}

// The range of `host` a deletion of the selection's takes, by where its start is (Chrome, Firefox): at the end of the text
// before it in an inline element (`<b>x{</b><p>a]</p>`, typed over, is `<b>xq</b>`); in the first block of a list or an
// item, right before it, where the end is outside that list or takes the last of its own block, which what is typed next
// goes in (`entered`); else that of `of_items`.
pub(crate) fn taken(arena: &RealmArena, host: NodeId, (start, end): Range) -> Range {
    let text = beside(arena, start, false).filter(|&n| inline_level(arena, start.0) == Some(true) && arena.get(n).is_some_and(|d| d.kind == NodeKind::Text));
    if let Some(text) = text.filter(|_| start != end) {
        return ((text, crate::range_contents::node_length(arena, text)), end);
    }
    let whole = of_items(arena, (start, end));
    if whole != (start, end) || start == end {
        return whole;
    }
    let end_block = block_of(arena, end.0, host);
    // (…not an end after a block that shows nothing, a list of an empty item, which goes whole)
    let before = nearest(arena, end.0, end.1, false).filter(|&n| arena.is_element(end.0) && joinable(arena, n));
    let last = crate::editing::has_content(arena, before.unwrap_or(end_block)) && ends(arena, end_block, end);
    if within(arena, start.0, end.0) && !last {
        return whole;
    }
    // (…the white space its line ends with going too, where it would show after what is typed)
    let place = entered(arena, start);
    let text = arena.get(end.0).filter(|n| last && place != start && n.kind == NodeKind::Text);
    (place, text.map_or(end, |n| (end.0, n.data.len() as u32)))
}
// A place in a list, or at the start of an item, right before a block, in that one, and in the first in it: not in a void
// element or a table.
fn entered(arena: &RealmArena, start: (NodeId, u32)) -> (NodeId, u32) {
    let item = tag_in(arena, start.0, &["li", "dt", "dd"]) && nearest(arena, start.0, start.1, false).is_none();
    if !item && !tag_in(arena, start.0, &["ol", "ul", "dl"]) {
        return start;
    }
    let step = |&(n, offset): &(NodeId, u32)| nearest(arena, n, offset, true).filter(|&c| joinable(arena, c)).map(|c| (c, 0));
    std::iter::successors(Some(start), step).last().unwrap_or(start)
}
// Whether a place is at the end of `block`: nothing after it, up to it, but white space that collapses.
pub(crate) fn ends(arena: &RealmArena, block: NodeId, (node, offset): (NodeId, u32)) -> bool {
    let rest = arena.get(node).is_none_or(|n| match n.kind {
        NodeKind::Text => {
            let after = &n.data[(offset as usize).min(n.data.len())..];
            after.is_empty() || crate::rendered::collapses_white_space(arena, n.parent) && after.iter().all(|&u| crate::rendered::is_collapsible_ws(u))
        }
        _ => nearest(arena, node, offset, true).is_none(),
    });
    let last = |n: NodeId| arena.parent_of(n).is_some_and(|p| nearest(arena, p, arena.child_index(n) as u32 + 1, true).is_none());
    rest && std::iter::successors(Some(node), |&n| arena.parent_of(n)).take_while(|&n| n != block).all(last)
}
// A range round a list, or all its items: from the start of the first of them to the end of the last, whose deletion leaves
// an item for what is typed next — but one that shows nothing, which goes (Chrome, Firefox).
fn of_items(arena: &RealmArena, (start, end): Range) -> Range {
    let is_list = |&n: &NodeId| tag_in(arena, n, &["ol", "ul"]);
    let beside = |(node, offset): (NodeId, u32), forward: bool| nearest(arena, node, offset, forward);
    let round = beside(start, true).filter(|&first| Some(first) == beside(end, false)).filter(is_list);
    let inside = || Some(start.0).filter(|&n| n == end.0 && beside(start, false).is_none() && beside(end, true).is_none()).filter(is_list);
    if start == end || !round.or_else(inside).is_some_and(|list| crate::editing::has_content(arena, list)) {
        return (start, end);
    }
    let into = |place: (NodeId, u32), forward: bool| {
        let step = |&(n, offset): &(NodeId, u32)| {
            let child = nearest(arena, n, offset, forward).filter(|&c| tag_in(arena, c, &["ol", "ul", "li"]))?;
            Some((child, if forward { 0 } else { arena.get(child)?.children.len() as u32 }))
        };
        std::iter::successors(Some(place), step).last().unwrap_or(place)
    };
    (into(start, true), into(end, false))
}

// What a collapsed step took besides what it crossed: a block atom, which joins nothing.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Took {
    Step,
    Atom,
}

// __dom.editDelete(anchorNode, anchorOffset, focusNode, focusOffset, forward, word, steps) -> what `editCommand` answers
// (editing_commands.rs), or undefined where nothing is deleted: the deletion in the editing host the selection from
// the anchor to the focus edits (editing.rs `selection_host`: its anchor's, the focus kept to it and out of its
// non-editable islands) — of the selection's range, or, collapsed, of a step back (forward) from it, a character's
// or a word's — the place the caret goes, and the changes of children it made (mutation.rs `changes_value`). A step
// into a non-editable island takes the island whole — none that holds an editing host; a step past a block atom takes
// it whole; one out of a table cell — or into one — deletes nothing (Chrome); a range across cells deletes what it
// holds of them but joins none.
fn edit_delete(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(sc), Some(ec)) = (crate::dom::nid_arg(scope, &args, 0), crate::dom::nid_arg(scope, &args, 2)) else { return };
    let (so, eo) = (args.get(1).uint32_value(scope).unwrap_or(0), args.get(3).uint32_value(scope).unwrap_or(0));
    let (forward, word) = (args.get(4).is_true(), args.get(5).is_true());
    let Ok(steps) = v8::Local::<v8::Array>::try_from(args.get(6)) else { return };
    let steps = v8::Local::new(scope, steps);
    crate::edit_history::recorded(scope, ((sc, so), (ec, eo)), crate::edit_history::Part::Deletion, |scope| {
        if let Some(made) = deletion(scope, steps, (sc, so), (ec, eo), forward, word) {
            let fire = crate::dom::dom(scope).arena.histories.has_recorded();
            crate::editing_commands::answer_made(scope, &mut rv, fire, None, made);
        }
    });
}

// The deletion `editDelete` answers — none where nothing is deleted — what it deleted's styles, where the place it leaves
// has others, its overrides for what is typed there next (the Editing draft's "record current states and values", which its
// deletion restores).
pub(crate) fn deletion<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    steps: v8::Local<'s, v8::Array>,
    (sc, so): (NodeId, u32),
    (ec, eo): (NodeId, u32),
    forward: bool,
    word: bool,
) -> Option<Inserted> {
    let collapsed = sc == ec && so == eo;
    let (host, _) = selection_host(&crate::dom::dom(scope).arena, (sc, so), (ec, eo))?;
    let (from, to) = ((sc, so), (ec, eo));
    let (sc, so) = if collapsed { on_line(&crate::dom::dom(scope).arena, from, forward)?.0 } else { from };
    let cid = crate::dom::dom(scope).arena.get(host).map(|n| n.realm)?;
    // (…what its steps ask of the styles, the page's as they are now)
    crate::dom::flush_style(scope, cid).ok()?;
    let caller = crate::dom::realm_id(scope);
    let doc = crate::dom::node_document(scope, host)?;
    let (mut changes, mut copies, mut written, mut held) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut edit = Edit { cid, caller, steps, host, changes: &mut changes, copies: &mut copies, written: &mut written, held: &mut held };
    if collapsed {
        if let Some(caret) = leave_empty_block(scope, &mut edit, sc, forward)? {
            crate::dom::dom(scope).arena.document_states.set_overrides(doc, Default::default());
            return Some(Inserted { cid, caret: Some(caret), written, changes, copies, held });
        }
    }
    let (host, range, took) = deletion_range(scope, from, to, forward, word)?;
    edit.host = host;
    let settings = crate::dom::dom(scope).arena.document_states.editing(doc).cloned().unwrap_or_default();
    let mut draft = Draft::new(edit, range, &settings);
    let out = Some(()).filter(|_| collapsed && !forward && !word).and_then(|_| way_out(realm(scope, cid), host, range));
    if let Some(out) = out {
        draft.collapse(range.1);
        match out {
            WayOut::List(item) => draft.out_of_list(scope, item)?,
            WayOut::Quotation(line) => draft.out_of_quotation(scope, line)?,
        }
        let caret = draft.range().0;
        crate::dom::dom(scope).arena.document_states.set_overrides(doc, Default::default());
        return Some(Inserted { cid, caret: Some(caret), written, changes, copies, held });
    }
    let mut recorded = draft.record_overrides(scope, false);
    if collapsed && !settings.overrides.fleeting {
        recorded.add(&settings.overrides, ((sc, so), (sc, so)));
    }
    let (joined, first_apart) = draft.joined_values(scope, range);
    // (…a text that starts it in the styles it is joined to is one with the text there, whatever follows it)
    let leave = Leave { joined_apart: first_apart, ..Leave::default() };
    let arena = realm(scope, cid);
    let (start_block, end_block) = (block_of(arena, range.0.0, host), block_of(arena, range.1.0, host));
    let arena = realm(scope, cid);
    let replaced = arena.parent_of(range.0.0).filter(|_| collapsed && !forward && start_block == end_block && takes_text(arena, range.0));
    let unlinked = collapsed && forward && crate::editing_insert::link_of(arena, range.0.0).is_none();
    // (…a selection from a text that holds nothing left at its start, where the next step goes on from — Firefox; Chrome
    // takes that step too — but one with an end in a non-editable island, which stays, both, or out of the host)
    let arena = realm(scope, cid);
    let starts_in_text = arena.get(range.0.0).is_some_and(|n| n.kind == NodeKind::Text);
    let collapses = !collapsed && starts_in_text && [from, to].iter().all(|&(node, _)| within(arena, host, node) && island_of(arena, node, host).is_none());
    let emptied = collapses.then_some(range.0);
    let caret = delete(scope, &mut draft.edit, range, took, collapsed.then_some(forward), leave)?.or(emptied)?;
    draft.moved_to(caret);
    draft.restore_joined(scope, joined)?;
    draft.restore_overrides(scope, &recorded)?;
    let mut caret = draft.range().0;
    // (…out of a link the step came back to the end of, where its line goes on: what is typed next is in none of its styles —
    // but a block's join has them: Chrome, Firefox)
    let arena = realm(scope, cid);
    let link = crate::editing_insert::link_of(arena, caret.0).filter(|&link| collapsed && start_block == end_block && !within(arena, link, range.1.0));
    let out = link.and_then(|link| crate::editing_insert::out_of_link(arena, caret).filter(|&place| beside(arena, place, false) == Some(link)));
    if let Some(place) = out.filter(|&place| crate::editing::line_space(arena, place, true).1 == Edge::Content) {
        caret = crate::ranges::text_point_of(arena, place);
        draft.moved_to(caret);
    }
    let mut overrides = std::mem::take(draft.overrides());
    // (…what is typed for the text a step back took from before the elements its line starts with goes before them, where
    // the caret is in them: Chrome; Firefox types in them but after a `<br>` — and so out of a link a step on came into, at either end of it: both)
    let arena = realm(scope, cid);
    let starts = line_starts_at(arena, caret) && crate::editing::line_space(arena, caret, true).1 == Edge::Content;
    let link = crate::editing_insert::link_of(arena, caret.0).filter(|_| unlinked);
    let ahead = link.or_else(|| std::iter::successors(Some(caret.0), |&n| arena.parent_of(n)).find(|&n| arena.is_element(n) && replaced.is_some() && arena.parent_of(n) == replaced));
    if ahead.is_some_and(|ahead| (starts || link.is_some()) && replaced != Some(caret.0) && crate::editing_insert::out_of_edges(arena, caret, |n| n == ahead).is_some()) {
        overrides.of((caret, caret)).ahead = ahead;
    }
    // (…and out of the link a line break was made in, that taken back: both)
    let broken = settings.overrides.ahead_of((from, from)).filter(|&link| !forward && crate::editing_insert::link_of(arena, caret.0) == Some(link));
    if collapsed && broken.is_some() {
        overrides.of((caret, caret)).ahead = broken;
    }
    overrides.fleeting = collapsed && !forward && !overrides.is_empty() && draft.ask(scope, |t| t.precedes_plain_text(caret, &overrides));
    crate::dom::dom(scope).arena.document_states.set_overrides(doc, overrides);
    Some(Inserted { cid, caret: Some(caret), written, changes, copies, held })
}

impl Draft<'_, '_> {
    // What a deletion of `range` joins to the start's block keeps the styles its own gave it: "record the values" of it — one
    // its own did not, though, the start's block gives it, as Chrome and Firefox have it, where the draft takes it from the
    // block; nor is a link given a colour (neither engine colours one). None where they are those it is joined to, where
    // that is right in a list's item (neither engine keeps them there), and in a `plaintext-only` host, which holds no
    // elements of a style (both); and whether its first node has another.
    pub(crate) fn joined_values(&mut self, scope: &mut v8::PinScope<'_, '_>, range: Range) -> (Values, bool) {
        let (cid, host) = (self.edit.cid, self.edit.host);
        let arena = realm(scope, cid);
        let (start_block, end_block) = (block_of(arena, range.0.0, host), block_of(arena, range.1.0, host));
        if start_block == end_block || tag_in(arena, start_block, &["li"]) || in_plaintext(arena, host) {
            return (Values::new(), false);
        }
        let joining: Vec<NodeId> = arena.get(end_block).map_or(&[][..], |n| &n.children).iter().copied().filter(|&n| inline_content(arena, n)).collect();
        if joining.is_empty() {
            return (Values::new(), false);
        }
        let mut values = self.record_values(scope, &joining);
        self.ask(scope, |t| values.retain(|&(node, style, ref value)| value.is_some() && !(style == Style::Color && t.is_link(node))));
        let place = self.record_values(scope, &[range.0.0]);
        let apart = |(_, style, value): &(NodeId, _, _)| !place.iter().any(|(_, s, v)| s == style && v == value);
        if !values.iter().any(apart) {
            return (Values::new(), false);
        }
        let first = values.iter().any(|value| joining.first() == Some(&value.0) && apart(value));
        (values, first)
    }
    // …given back to what is left of it.
    pub(crate) fn restore_joined(&mut self, scope: &mut v8::PinScope<'_, '_>, mut values: Values) -> Option<()> {
        let arena = realm(scope, self.edit.cid);
        values.retain(|&(n, _, _)| within(arena, self.edit.host, n));
        self.restore_values(scope, &values)
    }
}

// Where a step back from the start of a block takes its line out of what it is in rather than join it to the line before —
// the draft and Firefox, where Chrome joins it: the first item of a list that is right in another list; and a line alone in
// a quotation or a list beside text of the block that is in (`foo<blockquote><p>[]bar</p></blockquote>` is
// `foo<p>bar</p>`), but for one with the line right in it, which both engines join, as they do a line in other blocks
// (`foo<div><p>[]bar</p></div>`: Chrome, where Firefox takes it out too). Where more of what it is in follows the line, or
// the line before is in a block of its own, both join them too.
enum WayOut {
    List(NodeId),
    Quotation(NodeId),
}
fn way_out(arena: &RealmArena, host: NodeId, (from, to): Range) -> Option<WayOut> {
    let (before, block) = (block_of(arena, from.0, host), block_of(arena, to.0, host));
    let apart = before == block || within(arena, block, before) || cell_of(arena, before, host) != cell_of(arena, block, host);
    if apart || !starts(arena, block, to) || holds_nothing(arena, block) || only_line(arena, block) {
        return None;
    }
    let is_list = |n: NodeId| tag_in(arena, n, &["ol", "ul"]);
    let list = arena.parent_of(block).filter(|&list| list != host && tag_in(arena, block, &["li"]) && is_list(list));
    if let Some((list, holder)) = list.and_then(|list| Some((list, arena.parent_of(list).filter(|&p| is_list(p))?))) {
        let first = nearest(arena, list, arena.child_index(block) as u32, false).is_none();
        if first && within(arena, holder, before) && (before == holder || tag_in(arena, before, &["li"])) {
            return Some(WayOut::List(block));
        }
    }
    let alone = |n: &NodeId| {
        let holder = arena.parent_of(*n).filter(|&p| p != before)?;
        arena.get(holder)?.children.iter().all(|&c| c == *n || holds_nothing(arena, c)).then_some(holder)
    };
    let first = arena.get(block)?.children.first().copied()?;
    if !within(arena, before, block) || first_line(arena, first, block).goes_on {
        return None;
    }
    let round: Vec<NodeId> = std::iter::successors(Some(block), alone).collect();
    let &top = round.last().filter(|&&top| arena.parent_of(top) == Some(before))?;
    if round.len() <= 1 + is_list(top) as usize {
        return None;
    }
    if list.is_some() {
        return Some(WayOut::List(block));
    }
    let quoted = round.iter().any(|&n| tag_in(arena, n, &["blockquote"]));
    quoted.then_some(WayOut::Quotation(if tag_in(arena, block, &["blockquote"]) { first } else { block }))
}

// A step from `node`, in an empty block that nothing of its host, or its table's cell, is before, which has nothing to delete
// but the block (`<h1><br></h1>`, taken back, is `<br>`: Firefox; Chrome leaves the host with nothing in it): the place the
// line it held open is then, none where there is no such block to take.
//   - a list's item, whatever follows it, goes one level out: into the item its list is in, before the list in the list
//     that is in, or on a line of its own (`<ul><li><br></li><li>b</li></ul>` is `<br><ul><li>b</li></ul>`, Firefox; Chrome
//     puts the line in a `<div>`);
//   - any other block, only where it is all there is — with what holds it and no more — and Delete an item too (Firefox, and
//     web-platform-tests editing/other/delete-in-last-list-item-when-parent-list-is-editing-host; Chrome does nothing).
fn leave_empty_block(scope: &mut v8::PinScope<'_, '_>, edit: &mut Edit<'_, '_>, node: NodeId, forward: bool) -> Option<Option<(NodeId, u32)>> {
    let arena = realm(scope, edit.cid);
    let limit = cell_of(arena, node, edit.host);
    let block = block_of(arena, node, edit.host);
    let alone = |n: NodeId, side: bool| {
        std::iter::successors(Some(n), |&n| arena.parent_of(n)).take_while(|&n| n != limit).all(|n| {
            arena.parent_of(n).is_some_and(|p| nearest(arena, p, arena.child_index(n) as u32 + side as u32, side).is_none())
        })
    };
    // (…a list that is the host itself keeps its last item, as a definition list does its term)
    let kept = tag_in(arena, block, &["li", "dt", "dd"]) && arena.parent_of(block) == Some(limit);
    let lines = || crate::focus::descendants(arena, block).into_iter().filter(|&n| arena.get(n).is_some_and(|d| d.is_html_named("br"))).take(2).count();
    if block == limit || kept || !joinable(arena, block) || crate::editing::has_content(arena, block) || lines() > 1 || !alone(block, false) {
        return Some(None);
    }
    let up = |n: NodeId| arena.parent_of(n).filter(|_| n != limit);
    let is_list = |n: NodeId| tag_in(arena, n, &["ol", "ul"]);
    let item = std::iter::successors(Some(block), |&n| up(n)).take_while(|&n| n != limit).find(|&n| tag_in(arena, n, &["li"]) && up(n).is_some_and(is_list));
    if let Some(item) = item {
        let list = up(item)?;
        if list == limit || crate::editing::has_content(arena, item) || (forward && !alone(item, true)) {
            return Some(None);
        }
        let holder = up(list)?;
        let last = nearest(arena, list, 0, true) == Some(item) && nearest(arena, list, arena.child_index(item) as u32 + 1, true).is_none();
        let to_item = is_list(holder);
        for child in if to_item { arena.get(item)?.children.to_vec() } else { Vec::new() } {
            edit.remove(scope, child)?;
        }
        edit.remove(scope, item)?;
        let before = if last { realm(scope, edit.cid).sibling(list, 1) } else { Some(list) };
        if last {
            edit.remove(scope, list)?;
        }
        return hold_line(scope, edit, holder, to_item.then_some(item), before).map(Some);
    }
    if !alone(block, true) {
        return Some(None);
    }
    let item = if is_list(limit) { Some(edit.element(scope, limit, "li")) } else { None };
    for child in realm(scope, edit.cid).get(limit)?.children.to_vec() {
        edit.remove(scope, child)?;
    }
    hold_line(scope, edit, limit, item, None).map(Some)
}
// An empty line put in `parent` before `before`, in `item` where there is one: its place.
fn hold_line(scope: &mut v8::PinScope<'_, '_>, edit: &mut Edit<'_, '_>, parent: NodeId, item: Option<NodeId>, before: Option<NodeId>) -> Option<(NodeId, u32)> {
    let br = edit.element(scope, parent, "br");
    if let Some(item) = item {
        edit.insert(scope, item, &[br], None)?;
        edit.insert(scope, parent, &[item], before)?;
        return Some((item, 0));
    }
    edit.insert(scope, parent, &[br], before)?;
    let arena = realm(scope, edit.cid);
    Some((parent, arena.child_index(br) as u32))
}

// The place on a line that a step from the caret `place` sets out from, and the end of what it takes from there: after the
// last block of what holds it, the end of what that one shows, and back all that shows nothing past it (`<p>a </p>|`:
// Chrome, Firefox); back from right after a block atom that stays, the start of the line after it (Chrome; Firefox deletes
// nothing) — none where another is there, or a table; and on from there none where a block that shows nothing is (both). After
// the `<br>` that ends a block's last line, no line's start, the place is that before it (Chrome, Firefox).
fn on_line(arena: &RealmArena, place: (NodeId, u32), forward: bool) -> Option<((NodeId, u32), (NodeId, u32))> {
    // (…from an empty text beside anything else, or that ends its block's line, from between those)
    let around = arena.get(place.0).filter(|n| n.kind == NodeKind::Text && n.data.is_empty()).and_then(|n| n.parent);
    let place = match around {
        Some(p) if arena.get(p)?.children.len() > 1 || crate::editing::line_space(arena, place, true).1 == Edge::Block => (p, arena.child_index(place.0) as u32),
        _ => place,
    };
    let place = crate::editing_insert::before_line_end(arena, place);
    let there = |place| Some((if forward { place } else { shown_end(arena, place) }, place));
    let Some(before) = nearest(arena, place.0, place.1, false) else { return there(place) };
    match nearest(arena, place.0, place.1, true) {
        None if joinable(arena, before) => {
            let end = crate::editing_insert::typing_place(arena, place);
            Some((if forward { end } else { shown_line_end(arena, end) }, end))
        }
        Some(after) if !forward && block_atom(arena, before) && matches!(beside_atom(arena, before, false), Beside::Kept) => {
            if inline_level(arena, after) == Some(false) && !joinable(arena, after) && !crate::rendered::is_line_break(arena, after) {
                return None;
            }
            let into = |&n: &NodeId| arena.get(n).filter(|_| joinable(arena, n) || crate::editing_insert::holds_caret(arena, n))?.children.first().copied();
            let first = std::iter::successors(Some(after), into).last()?;
            there(if arena.is_element(first) { (arena.parent_of(first)?, arena.child_index(first) as u32) } else { (first, 0) })
        }
        Some(after) if forward && block_atom(arena, before) && joinable(arena, after) && !crate::editing::has_content(arena, after) => None,
        _ => there(place),
    }
}
// The place back from `place` before the white space its line ends with, which shows nothing: `ab |`, taken back, is `a`
// (Chrome, Firefox).
fn shown_end(arena: &RealmArena, place: (NodeId, u32)) -> (NodeId, u32) {
    let (hidden, met) = crate::editing::line_space(arena, place, false);
    match hidden.last() {
        Some(&(text, from, _)) if met == Edge::Content && crate::editing::line_space(arena, place, true).1 != Edge::Content => (text, from as u32),
        _ => place,
    }
}
// …the end `place` of a line, before the white space there that collapses and the `<br>` that ends it.
fn shown_line_end(arena: &RealmArena, place: (NodeId, u32)) -> (NodeId, u32) {
    let (mut node, mut end) = place;
    loop {
        let Some(n) = arena.get(node) else { return place };
        let (parent, before) = if n.kind == NodeKind::Text {
            if !crate::rendered::collapses_white_space(arena, n.parent) {
                return (node, end);
            }
            let hung = n.data[..end as usize].iter().rev().take_while(|&&u| crate::rendered::is_collapsible_ws(u)).count() as u32;
            if hung < end {
                return (node, end - hung);
            }
            // (…nothing but that in it: at the end of what is before it on its line)
            let up = |&at: &NodeId| arena.parent_of(at).filter(|&p| inline_level(arena, p) == Some(true));
            let before = |at: NodeId| arena.parent_of(at).and_then(|p| Some((p, nearest(arena, p, arena.child_index(at) as u32, false)?)));
            match std::iter::successors(Some(node), up).find_map(before) {
                Some(before) => before,
                None => return place,
            }
        } else {
            match nearest(arena, node, end, false).filter(|&b| arena.get(b).is_some_and(|b| b.kind == NodeKind::Text)) {
                Some(text) => (node, text),
                None => return (node, end),
            }
        };
        let inside = if arena.is_element(before) && arena.editing_host(before).is_none() { None } else { crate::editing_insert::typing_end(arena, before) };
        (node, end) = match inside {
            Some(inside) => inside,
            None => return (parent, arena.child_index(before) as u32 + u32::from(!crate::rendered::is_line_break(arena, before))),
        };
    }
}

// What a deletion from the selection from `(sc, so)` to `(ec, eo)` removes: its editing host, the range — the
// selection's, or, collapsed, the caret's to where a step back (`forward`) takes it, a character's or a `word`'s — and
// what the step took besides; none past the host's edge.
pub(crate) fn deletion_range(
    scope: &mut v8::PinScope<'_, '_>,
    (sc, so): (NodeId, u32),
    (ec, eo): (NodeId, u32),
    forward: bool,
    word: bool,
) -> Option<(NodeId, ((NodeId, u32), (NodeId, u32)), Took)> {
    let collapsed = sc == ec && so == eo;
    let (host, ((sc, so), (ec, eo))) = selection_host(&crate::dom::dom(scope).arena, (sc, so), (ec, eo))?;
    let ((mut sc, mut so), end) = if collapsed { on_line(&crate::dom::dom(scope).arena, (sc, so), forward)? } else { ((sc, so), (ec, eo)) };
    // (…on from between blocks, from the start of the line after it, where the caret is drawn — but in an island:
    // `<ul>|<li>ab</li></ul>` is `<ul><li>|b</li></ul>`, Chrome and Firefox)
    if collapsed && forward {
        let drawn = crate::rendered::with_engine(scope, |engine, arena, now| {
            arena.between_blocks(engine, now, sc, so).filter(|&(node, _)| island_of(arena, node, host).is_none())
        });
        (sc, so) = drawn.flatten().unwrap_or((sc, so));
    }
    // (…the range: the selection's, or the caret's to where a step takes it — none past the host's edge)
    let arena = &crate::dom::dom(scope).arena;
    let range = if let Some(line) = Some((sc, so)).filter(|_| collapsed && !forward && !word).and_then(|p| line_after_atom(arena, p)) {
        Some((line, Took::Step))
    } else if collapsed {
        crate::rendered::with_engine(scope, |engine, arena, now| {
            let mut to = if word { arena.caret_word_step(engine, now, sc, so, forward, Step::Delete) } else { arena.caret_step(engine, now, sc, so, forward, Step::Delete) }?;
            // (…a block atom right beside the place gone whole, as one a step from the line beside it takes)
            let mut took = match nearest(arena, sc, so, forward).filter(|&n| block_atom(arena, n)) {
                Some(atom) if !matches!(beside_atom(arena, atom, forward), Beside::Crossed) => Took::Atom,
                _ => Took::Step,
            };
            if !word {
                to = past_box_space(arena, engine, now, host, (sc, so), to, forward);
                to = whole_step(arena, (sc, so), to, forward);
                if !forward {
                    to = space_before(arena, (sc, so), to);
                }
            }
            // (…a line feed that ends its block's last line no place a caret is after: past it, or before it)
            if after_last_feed(arena, to) {
                if forward {
                    to = arena.caret_step(engine, now, to.0, to.1, true, Step::Delete).unwrap_or(to);
                } else {
                    to.1 -= 1;
                }
            }
            // (…on past a media element or a canvas that nothing follows on its line, to what a step from there takes —
            // none, and it stays, at the host's end: Chrome and Firefox)
            while forward && !word && beside(arena, to, false).is_some_and(|n| media(arena, n) && !followed(arena, n)) {
                to = arena.caret_step(engine, now, to.0, to.1, true, Step::Delete)?;
            }
            // (…a step into an island, or to a block atom right beside the place, to its far edge: it whole — or across the
            // atom, or no further)
            let right_beside = crate::editing::line_space(arena, (sc, so), forward).1 != Edge::Content;
            let whole = match island_of(arena, to.0, host) {
                Some(island) if holds_host(arena, island) => return None,
                Some(island) => Some(island),
                None => match beside(arena, to, forward).filter(|&n| right_beside && block_atom(arena, n)) {
                    Some(atom) => match beside_atom(arena, atom, forward) {
                        Beside::Taken => Some(atom),
                        Beside::Crossed => {
                            to = arena.caret_step(engine, now, to.0, to.1, forward, Step::Delete)?;
                            if line_edge(arena, atom, forward) != Edge::Content {
                                to = arena.caret_step(engine, now, to.0, to.1, forward, Step::Delete)?;
                            }
                            None
                        }
                        // (…on to one from a line that shows something, nothing: Chrome)
                        Beside::Kept if forward && !line_starts_at(arena, (sc, so)) => return None,
                        Beside::Kept => None,
                    },
                    None => None,
                },
            };
            if let Some(mut whole) = whole {
                let island = whole;
                // (…a block one with the blocks that hold it and nothing else: `<ul><li contenteditable=false>x</li></ul>`)
                while !block_atom(arena, whole) && inline_level(arena, whole) == Some(false) {
                    let (up, at) = (arena.parent_of(whole)?, arena.child_index(whole) as u32);
                    if !joinable(arena, up) || up == host || nearest(arena, up, at, false).is_some() || nearest(arena, up, at + 1, true).is_some() {
                        break;
                    }
                    whole = up;
                }
                let (parent, at) = (arena.parent_of(whole)?, arena.child_index(whole) as u32);
                to = if forward { (parent, at + 1) } else { (parent, at) };
                took = if block_atom(arena, whole) {
                    Took::Atom
                } else if inline_level(arena, whole) == Some(false) {
                    // (…from between blocks, one right there alone, none in a block beside the place:
                    // `<blockquote><div contenteditable=false>x</div></blockquote>|`, Chrome, Firefox)
                    if between_blocks(arena, (sc, so)) && (whole != island || parent != sc) {
                        return None;
                    }
                    // (…nor is one before an inline island the caret is right before: Chrome)
                    if !forward && nearest(arena, sc, so, false) == Some(whole) && beside(arena, (sc, so), true).is_some_and(|n| arena.is_element(n) && arena.editing_host(n).is_none()) {
                        return None;
                    }
                    // (…a block island only where the line on its far side joins across it, and with it every other before
                    // that line: Chrome)
                    to = line_past(arena, to, host, forward, (sc, so))?;
                    Took::Step
                } else {
                    // (…an inline one that ends the line before, or starts the block after, the two joined beside it — but
                    // from between blocks, which is no line to join)
                    let joins = match crate::editing::line_space(arena, (sc, so), forward).1 {
                        Edge::Content => false,
                        _ if between_blocks_and_comments(arena, (sc, so)) => false,
                        _ if !arena.is_inclusive_ancestor(block_of(arena, whole, host), sc) => true,
                        met => met == Edge::Br && !forward,
                    };
                    if joins && !word {
                        to = if forward { (parent, at) } else { (parent, at + 1) };
                    }
                    Took::Step
                };
            }
            Some((if forward { ((sc, so), to) } else { (to, end) }, took))
        })
        .flatten()
    } else {
        Some((taken(&crate::dom::dom(scope).arena, host, ((sc, so), (ec, eo))), Took::Step))
    };
    let (range, took) = range?;
    Some((host, range, took))
}

fn media(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| n.is_html() && matches!(&*n.local_name, "audio" | "canvas" | "video"))
}
// …and whether anything but another follows one on its line.
fn followed(arena: &RealmArena, id: NodeId) -> bool {
    line_edge(arena, id, true) == Edge::Content && !arena.sibling(id, 1).is_some_and(|n| media(arena, n))
}
// Whether a place is after a line feed its text keeps…
pub(crate) fn after_feed(arena: &RealmArena, (node, offset): (NodeId, u32)) -> bool {
    arena.get(node).filter(|n| n.kind == NodeKind::Text && !crate::rendered::collapses_white_space(arena, n.parent)).is_some_and(|n| {
        (offset as usize).checked_sub(1).and_then(|before| n.data.get(before)) == Some(&0x0A)
    })
}
// …that ends its block's last line, which shows none after it.
pub(crate) fn after_last_feed(arena: &RealmArena, (node, offset): (NodeId, u32)) -> bool {
    after_feed(arena, (node, offset)) && arena.get(node).is_some_and(|n| offset as usize == n.data.len()) && line_edge(arena, node, true) == Edge::Block
}
// Where a step to `to`, out of a block in a box on a line (an `inline-block`), deletes to where a space is beside the box:
// back, past it too, and the line is joined to what is before it (`x <ib><p>|c</p></ib>` is `x|c`: Chrome, where Firefox
// stays); on, past it to a block in another such box, whose line is joined, where the box would be moved into the block.
fn past_box_space(arena: &RealmArena, engine: &mut crate::style::StyleEngine, now: f64, host: NodeId, from: (NodeId, u32), to: (NodeId, u32), forward: bool) -> (NodeId, u32) {
    let boxed = |node: NodeId| {
        let block = block_of(arena, node, host);
        let round = std::iter::successors(arena.parent_of(block), |&n| arena.parent_of(n)).take_while(|&n| block != host && n != host);
        round.into_iter().find(|&n| crate::rendered::is_atomic_inline(arena, n))
    };
    let Some(left) = boxed(from.0).filter(|&b| !within(arena, b, to.0)) else { return to };
    let over = arena.caret_step_out(engine, now, from.0, from.1, forward);
    over.filter(|&(node, _)| !forward || boxed(node).is_some_and(|b| b != left)).unwrap_or(to)
}
// Where a character's step from `from` to `to`, in a text, deletes to: on, the end of what a user sees as the character,
// the marks on it too (back, one mark goes at a time: Chrome, Firefox); and either way all of a run of white space that
// shows as the one space the step took — in `pre-line`, one line feed of it at most.
fn whole_step(arena: &RealmArena, from: (NodeId, u32), to: (NodeId, u32), forward: bool) -> (NodeId, u32) {
    let Some(n) = arena.get(to.0).filter(|n| n.kind == NodeKind::Text) else { return to };
    // (…into the text from outside it: from its edge)
    let from = if from.0 == to.0 { from } else { (to.0, if forward { 0 } else { n.data.len() as u32 }) };
    if from == to {
        return to;
    }
    let (data, at) = (&n.data, to.1 as usize);
    let taken = if forward { data.get(from.1 as usize..at) } else { data.get(at..from.1 as usize) }.unwrap_or_default();
    let space = |u: u16| crate::rendered::is_collapsible_ws(u);
    if !taken.is_empty() && taken.iter().all(|&u| space(u)) && crate::rendered::collapses_spaces(arena, n.parent) {
        let feeds_stay = !crate::rendered::collapses_white_space(arena, n.parent);
        let mut feeds = taken.iter().filter(|&&u| u == 0x0A).count();
        let mut more = |u: &&u16| {
            feeds += (**u == 0x0A) as usize;
            space(**u) && !(feeds_stay && feeds > 1)
        };
        let run = if forward { data[at..].iter().take_while(&mut more).count() } else { data[..at].iter().rev().take_while(&mut more).count() };
        return (to.0, if forward { at + run } else { at - run } as u32);
    }
    if !forward {
        return to;
    }
    let start = from.1 as usize;
    let cluster = icu_segmenter::GraphemeClusterSegmenter::new().segment_utf16(&data[start..]).nth(1).unwrap_or(0);
    (to.0, at.max(start + cluster) as u32)
}

// …and back from `to`, the start of the text the step took white space of, to where the run starts in the texts before it on
// the line: the space it shows as is the first's (`<b>a </b> []b` is `<b>a</b>b`, Chrome and Firefox).
fn space_before(arena: &RealmArena, from: (NodeId, u32), mut to: (NodeId, u32)) -> (NodeId, u32) {
    let collapses = |id: NodeId| crate::rendered::collapses_white_space(arena, arena.parent_of(id));
    let took = arena.get(from.0).filter(|n| n.kind == NodeKind::Text && to == (from.0, 0) && from.1 > 0).is_some_and(|n| n.data[..from.1 as usize].iter().all(|&u| crate::rendered::is_collapsible_ws(u)));
    if !took || !collapses(from.0) {
        return to;
    }
    let mut at = from.0;
    while let Some(text) = crate::editing::previous_leaf_text(arena, at).filter(|&t| collapses(t)) {
        let data = &arena.get(text).map_or(&[][..], |n| &n.data[..]);
        let run = data.iter().rev().take_while(|&&u| crate::rendered::is_collapsible_ws(u)).count();
        if run > 0 {
            to = (text, (data.len() - run) as u32);
        }
        if run < data.len() {
            break;
        }
        at = text;
    }
    to
}

// __dom.deletionRange(anchorNode, anchorOffset, focusNode, focusOffset, forward, word) -> [startNode, startOffset,
// endNode, endOffset], or undefined: the range a deletion from the selection would remove (`deletion_range`), its
// points at the Text node beside them (ranges.rs `text_point_of`) — the target range of its `beforeinput` (Input Events
// §4.4: "the range that will be affected"; Chrome, Firefox).
fn deletion_range_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(sc), Some(ec)) = (crate::dom::nid_arg(scope, &args, 0), crate::dom::nid_arg(scope, &args, 2)) else { return };
    let (so, eo) = (args.get(1).uint32_value(scope).unwrap_or(0), args.get(3).uint32_value(scope).unwrap_or(0));
    let (forward, word) = (args.get(4).is_true(), args.get(5).is_true());
    let Some((host, (start, end), _)) = deletion_range(scope, (sc, so), (ec, eo), forward, word) else { return };
    let Some(cid) = crate::dom::dom(scope).arena.get(host).map(|n| n.realm) else { return };
    let arena = realm(scope, cid);
    // (…to before the block after an empty line, which joins nothing)
    let blocks = [start, end].map(|p| block_of(arena, p.0, host));
    let before = blocks[0] != blocks[1] && within(arena, blocks[0], blocks[1]) && line_starts_at(arena, start) && starts(arena, blocks[1], end);
    let (start, end) = if before { empty_line(arena, start, blocks[1]) } else { (start, end) };
    // (…but the end of a selection, in no text after it: `<li>[a</li><li>}b</li>`'s before the item's, Chrome, and Firefox in
    // lists)
    let collapsed = sc == ec && so == eo;
    let points = [crate::ranges::text_point_of(arena, start), if collapsed { crate::ranges::text_point_of(arena, end) } else { crate::ranges::end_of_text_before(arena, end) }];
    let mut out = Vec::with_capacity(4);
    for (node, offset) in points {
        out.push(crate::dom::node_value(scope, Some(node)));
        out.push(v8::Integer::new_from_unsigned(scope, offset).into());
    }
    rv.set(v8::Array::new_with_elements(scope, &out).into());
}

// The range from `start`, on an empty line, to before `block`, the line's end — in the element before it that holds the
// start, or round that where the line is all of it (`<b>abc<br>[<br>]</b><p>def</p>`, `[<b><br></b>]<p>def</p>`: Firefox).
fn empty_line(arena: &RealmArena, start: (NodeId, u32), block: NodeId) -> ((NodeId, u32), (NodeId, u32)) {
    let mut top = block;
    while let Some(up) = arena.parent_of(top).filter(|&p| !within(arena, p, start.0)) {
        top = up;
    }
    let Some(parent) = arena.parent_of(top) else { return (start, start) };
    let holder = arena.sibling(top, -1).filter(|&n| arena.is_element(n) && within(arena, n, start.0));
    match holder {
        Some(n) if starts(arena, n, start) => ((parent, arena.child_index(n) as u32), (parent, arena.child_index(top) as u32)),
        Some(n) => (start, (n, arena.get(n).map_or(0, |d| d.children.len() as u32))),
        None => (start, (parent, arena.child_index(top) as u32)),
    }
}
// The list item `node` is in, in `host`.
fn item_of(arena: &RealmArena, node: NodeId, host: NodeId) -> Option<NodeId> {
    std::iter::successors(Some(node), |&n| arena.parent_of(n)).take_while(|&n| n != host).find(|&n| tag_in(arena, n, &["li"]))
}
// Whether a place is at the start of `block`: no child before it, up to it.
pub(crate) fn starts(arena: &RealmArena, block: NodeId, (node, offset): (NodeId, u32)) -> bool {
    offset == 0 && std::iter::successors(Some(node), |&n| arena.parent_of(n)).take_while(|&n| n != block).all(|n| arena.sibling(n, -1).is_none())
}

// What a deletion leaves as it was: the elements this node is in, which what is inserted there next goes in ("strip
// wrappers" false); and the text it joins to the end of another apart from it, for a style of its own.
#[derive(Clone, Copy, Default)]
pub(crate) struct Leave {
    pub(crate) wrappers: Option<NodeId>,
    pub(crate) joined_apart: bool,
}
// Which of the inline elements beside a place between children the caret a deletion leaves there goes in: those before it,
// that end where its line does, after a step from a caret, or a range from in one of them (Chrome, Firefox; after
// another Chrome alone); and those a line it is at the start of starts with, … And whether a step took white space alone, on
// (`space` true) or back, which that of the texts beside it was one with; and whether it was a step back.
#[derive(Clone, Copy)]
struct Draws {
    before: bool,
    after: After,
    space: Option<bool>,
    back: bool,
}
// …: none where the deletion took text that showed there, for which what is typed next stands; links too where it stepped
// back there, or the range ended in what the line starts with (Chrome, Firefox).
#[derive(Clone, Copy, PartialEq)]
enum After {
    None,
    Elements,
    Links,
}
// The deletion of the range from `start` to `end` in an edit's host — a step's, which `took` what it says, where the
// selection was collapsed, on (`stepped` true) or back; the selection's, any other — and what it tidied, short of what
// `leave` says: where the caret goes, or none where nothing was deleted.
pub(crate) fn delete(
    scope: &mut v8::PinScope<'_, '_>,
    edit: &mut Edit<'_, '_>,
    ((sc, so), (ec, eo)): ((NodeId, u32), (NodeId, u32)),
    took: Took,
    stepped: Option<bool>,
    leave: Leave,
) -> Option<Option<(NodeId, u32)>> {
    let collapsed = stepped.is_some();
    let host = edit.host;
    let arena = realm(scope, edit.cid);
    if !within(arena, host, sc) || !within(arena, host, ec) || (sc == ec && so == eo) {
        return Some(None);
    }
    let (start_block, end_block) = (block_of(arena, sc, host), block_of(arena, ec, host));
    let same_cell = cell_of(arena, sc, host) == cell_of(arena, ec, host);
    if collapsed && !same_cell {
        return Some(None);
    }
    // (…at the end of a line a `<br>` ends, on that line: `foo<br>[<p>]bar</p>` is `foobar`)
    let br = |n: NodeId| arena.get(n).is_some_and(|d| d.is_html_named("br"));
    let ended = beside(arena, (sc, so), false).filter(|&n| !collapsed && br(n) && line_edge(arena, n, true) == Edge::Block);
    let mut edges = Edges {
        start: crate::editing::at_line_edge(arena, (sc, so), true),
        end: crate::editing::at_line_edge(arena, (ec, eo), false),
        emptied: crate::editing::has_content(arena, end_block),
        merge: !leave.joined_apart,
        after_atom: nearest(arena, sc, so, false).is_some_and(|n| block_atom(arena, n)) && nearest(arena, sc, so, true).is_some_and(|n| within(arena, n, end_block)),
    };
    // (…the white space before a range that starts at its line's end shows nothing, nor where the range leaves it at one:
    // `<p>ab [</p><p>c]</p>` is `<p>ab</p>`, Chrome, Firefox)
    let hung = !collapsed && crate::editing::line_space(arena, (sc, so), true).1 != Edge::Content;
    // (…a line's content taken from between children: `{a}<p>b</p>` leaves the line, `<br><p>b</p>`)
    let line = !collapsed && beside(arena, (sc, so), true).is_some_and(|n| inline_content(arena, n) && !blank(arena, n));
    let after = match line_starts_at(arena, (sc, so)) {
        _ if stepped == Some(false) => After::Links,
        true if beside(arena, (sc, so), true).is_some_and(|n| arena.is_element(n) && within(arena, n, ec)) => After::Links,
        true if !takes_text(arena, (sc, so)) => After::Elements,
        _ => After::None,
    };
    let space = arena.get(sc).filter(|n| sc == ec && n.kind == NodeKind::Text && crate::rendered::collapses_spaces(arena, n.parent));
    let spaced = space.and_then(|n| n.data.get(so as usize..eo as usize)).is_some_and(|taken| taken.iter().all(|&u| crate::rendered::is_collapsible_ws(u)));
    let draws = Draws { before: collapsed || (arena.is_element(sc) && inline_level(arena, sc) == Some(true)), after, space: stepped.filter(|_| spaced), back: stepped == Some(false) };
    let taken_whole = leave.wrappers.is_none() && !within(arena, start_block, end_block) && starts(arena, start_block, (sc, so));
    let deleted = match (same_cell, cells_between(arena, (sc, ec), host)) {
        (false, Some(cells)) => delete_in_cells(scope, edit, ((sc, so), (ec, eo)), &cells)?,
        _ => edit.delete_contents(scope, ((sc, so), (ec, eo)))?,
    };
    // (…a range across blocks joins them — not across cells, not a table's own parts)
    let arena = realm(scope, edit.cid);
    let joins = took != Took::Atom
        && start_block != end_block
        && same_cell
        && !table_part(arena, start_block)
        && !table_part(arena, end_block)
        && within(arena, host, start_block)
        && within(arena, host, end_block);
    let mut start = (sc, so);
    if let Some(br) = ended.filter(|_| joins) {
        edit.remove(scope, br)?;
        start.1 -= 1;
    }
    // (…the inline elements the deletion left empty there gone, before anything is joined after them)
    if joins && start_block != start.0 && realm(scope, edit.cid).is_element(start.0) {
        start = clear_emptied(scope, edit, start_block, start.0, leave.wrappers)?.unwrap_or(start);
    }
    let (sc, so) = start;
    edges.emptied = edges.emptied && holds_nothing(realm(scope, edit.cid), end_block);
    let arena = realm(scope, edit.cid);
    // (…a block taken whole before a list's item goes, and the item stays: `<p>[a</p><ul><li>]b</li></ul>` is
    // `<ul><li>b</li></ul>`, Chrome, Firefox — but a list's own, a `<dd>` too, whose place the item takes: web-platform-tests, Chrome)
    let listed = |n: NodeId| item_of(arena, n, host).is_some();
    let gone = taken_whole && listed(end_block) && !listed(start_block) && !tag_in(arena, start_block, &["dd"]) && holds_nothing(arena, start_block);
    if joins && !collapsed && !edges.emptied && gone {
        remove_emptied_up(scope, edit, start_block, end_block)?;
        let start = into_text(realm(scope, edit.cid), end_block, (end_block, 0));
        return Some(Some(tidy(scope, edit, (end_block, end_block), start, start.0, false, leave.wrappers, draws)?));
    }
    // (…a flex item or an out-of-flow box empty but for the line the caret is on, joined to nothing: it goes, and what holds it
    // alone, the caret at the line after it — Chrome, Firefox)
    let apart = Some(start_block).filter(|&b| joins && collapsed && !within(arena, b, end_block) && only_line(arena, b)).and_then(|b| apart_alone(arena, b, host));
    if let Some(gone) = apart {
        let place = (arena.parent_of(gone)?, arena.child_index(gone) as u32);
        remove_emptied_up(scope, edit, gone, end_block)?;
        let arena = realm(scope, edit.cid);
        let start = if within(arena, end_block, place.0) { crate::ranges::text_point_of(arena, place) } else { into_text(arena, end_block, (end_block, 0)) };
        return Some(Some(tidy(scope, edit, (end_block, end_block), start, start.0, false, None, draws)?));
    }
    let joint = if joins { join(scope, edit, (start_block, end_block), (sc, so), edges)? } else { None };
    // (…nothing deleted, nothing joined: no change, the caret where it was)
    if !deleted && joint.is_none() {
        return Some(None);
    }
    // (…the caret at the joint where the start is between children or in no block the join kept; where nothing
    // joined and the start is the place before the block that holds the end — a block atom taken back, a line's start
    // — at the end, at what the deletion left of it)
    let arena = realm(scope, edit.cid);
    // (…and in the inline element that is in after a step back, but after text, or one on from an island: Chrome, Firefox)
    let into_inline = match stepped {
        Some(false) if !follows_text(arena, (sc, so)) => true,
        Some(_) => beside(arena, (sc, so), false).is_some_and(|n| arena.is_element(n) && arena.editing_host(n).is_none()),
        None => false,
    };
    let start = match joint {
        Some(joint) if joint.0 == sc || arena.is_element(sc) || !within(arena, start_block, sc) => into_text(arena, start_block, joint),
        Some(_) => (sc, so.min(crate::range_contents::node_length(arena, sc))),
        None if beside(arena, (sc, so), true).is_some_and(|n| within(arena, n, ec) && (inline_level(arena, n) == Some(false) || into_inline)) => (ec, 0),
        None if joins && within(arena, start_block, end_block) => {
            clear_emptied(scope, edit, start_block, sc, None)?;
            (ec, 0)
        }
        // (…a block atom gone from between blocks, at the start of the one after it: Chrome)
        None if took == Took::Atom => match nearest(arena, sc, so, true).filter(|&n| joinable(arena, n)) {
            Some(next) => into_text(arena, next, (next, 0)),
            None => crate::ranges::text_point_of(arena, (sc, so)),
        },
        None => (sc, so),
    };
    let start = match hung && crate::editing::line_space(realm(scope, edit.cid), start, true).1 != Edge::Content {
        true => crate::editing::collapse_space(scope, edit.caller, start, false)?,
        false => start,
    };
    // (…the inline elements and the text the deletion emptied at either end removed, and a block it emptied held open)
    let caret = tidy(scope, edit, (start_block, end_block), start, ec, line, leave.wrappers, draws)?;
    Some(Some(caret))
}
// Whether the first a deletion from `start` takes is text that shows.
fn takes_text(arena: &RealmArena, start: (NodeId, u32)) -> bool {
    let shown = |n: &NodeData, from: usize| {
        let rest = &n.data[from.min(n.data.len())..];
        rest.iter().any(|&u| !crate::rendered::is_collapsible_ws(u)) || (!rest.is_empty() && !crate::rendered::collapses_spaces(arena, n.parent))
    };
    let shows = |id: NodeId| arena.get(id).is_some_and(|n| n.kind == NodeKind::Text && shown(n, 0));
    match arena.get(start.0) {
        Some(n) if n.kind == NodeKind::Text => shown(n, start.1 as usize),
        _ => beside(arena, start, true).is_some_and(|n| {
            let into = |&n: &NodeId| arena.get(n).filter(|d| d.kind == NodeKind::Element && inline_level(arena, n) == Some(true))?.children.first().copied();
            std::iter::successors(Some(n), into).any(shows)
        }),
    }
}
// Whether a block holds an empty line alone, or nothing.
fn only_line(arena: &RealmArena, block: NodeId) -> bool {
    let shown: Vec<NodeId> = arena.get(block).map_or(&[][..], |n| &n.children).iter().copied().filter(|&n| !holds_nothing(arena, n)).collect();
    matches!(shown[..], [] | [_]) && shown.iter().all(|&n| lone_br(arena, n))
}
// The outermost element with nothing in it but `block` where that, or one it is alone in, is a flex item alone in its
// container or is out of flow — none where a list's item is among them.
fn apart_alone(arena: &RealmArena, block: NodeId, host: NodeId) -> Option<NodeId> {
    let alone = |n: NodeId| arena.parent_of(n).filter(|&p| p != host && arena.get(p).is_some_and(|d| d.children.iter().all(|&c| c == n || holds_nothing(arena, c))));
    let mut at = block;
    loop {
        if at == host || tag_in(arena, at, &["li", "dt", "dd"]) {
            return None;
        }
        let up = alone(at);
        if crate::rendered::leaves_flow(arena, at) || (crate::rendered::is_flex_item(arena, at) && (up.is_some() || arena.parent_of(at) == Some(host))) {
            return Some(at);
        }
        at = up?;
    }
}
// The table cells a deletion from in `start` to in `end` reaches, where both are in cells of one table: theirs first and
// last — none that is not editable between. (…it empties them, and takes none away: the Editing draft, Firefox; Chrome takes
// the cells between)
fn cells_between(arena: &RealmArena, (start, end): (NodeId, NodeId), host: NodeId) -> Option<Vec<NodeId>> {
    let (first, last) = (cell_of(arena, start, host), cell_of(arena, end, host));
    let table = |cell: NodeId| std::iter::successors(arena.parent_of(cell), |&n| arena.parent_of(n)).take_while(|&n| n != host).find(|&n| arena.get(n).is_some_and(|d| d.is_html_named("table")));
    if first == host || last == host || table(first)? != table(last)? {
        return None;
    }
    let holder = table(first)?;
    let cells = crate::focus::descendants(arena, holder).into_iter().filter(|&n| cell_of(arena, n, host) == n && table(n) == Some(holder));
    let mut cells: Vec<NodeId> = cells.skip_while(|&n| n != first).collect();
    cells.truncate(cells.iter().position(|&n| n == last)? + 1);
    cells.retain(|&n| n == first || n == last || arena.editing_host(n).is_some());
    Some(cells)
}
// …each one's part of the range deleted, one that leaves empty held open by a `<br>` — the start's left to `tidy`.
fn delete_in_cells(
    scope: &mut v8::PinScope<'_, '_>,
    edit: &mut Edit<'_, '_>,
    (start, end): ((NodeId, u32), (NodeId, u32)),
    cells: &[NodeId],
) -> Option<bool> {
    let mut deleted = false;
    for (k, &cell) in cells.iter().enumerate() {
        let (sc, so) = if k == 0 { start } else { (cell, 0) };
        let (ec, eo) = if k + 1 == cells.len() { end } else { (cell, realm(scope, edit.cid).get(cell)?.children.len() as u32) };
        deleted |= edit.delete_contents(scope, ((sc, so), (ec, eo)))?;
        if k > 0 && !crate::editing::has_content(realm(scope, edit.cid), cell) {
            for n in realm(scope, edit.cid).get(cell)?.children.to_vec() {
                edit.remove(scope, n)?;
            }
            let br = edit.element(scope, cell, "br");
            edit.insert(scope, cell, &[br], None)?;
        }
    }
    Some(deleted)
}

// The end's block joined to the start's, whether one holds the other or neither does — the content moving moved after
// the start's, the text either side of the joint one text (Chrome), a `<br>` that was all of it — in inline elements or not
// —, holding an empty line open, dropped. Where the end's block goes on after its first line (`first_line`), that line
// alone, but for two blocks of one name and `white-space` (`alike`): `<h1>foo[</h1><p>]bar<br>baz</p>` is
// `<h1>foobar</h1><p>baz</p>`, Chrome and Firefox, where the draft moves it all, and `<p>foo[</p><p>]bar<br>baz</p>`
// `<p>foobar<br>baz</p>`, the draft and Firefox:
//   - neither: the end's block's line to the end of the start's, and the end's block, left empty, removed, with the
//     ancestors that leaves empty, up to the host;
//   - the start's holds the end's (`aa<p>bb</p>`, a nested list's item): the end's block's line right after the
//     start — after the inline elements it is in, at the start's block's level — and the end's block, left empty, removed
//     with the ancestors that leaves empty, short of the start's; a `<br>` after it where more of the line follows
//     (`aa<p>bb</p>cc` is `aabb<br>cc`, `aa<p>bb</p><br>cc` `aabb<br><br>cc`); none where the start's line is empty;
//   - the end's holds the start's (`<p>aa</p>bb`): the line after the start's block to the end of the start's — and the
//     `<br>` that ended it removed.
// The joint — the place the moved content starts at — where anything joined.
fn join(
    scope: &mut v8::PinScope<'_, '_>,
    edit: &mut Edit<'_, '_>,
    (start_block, end_block): (NodeId, NodeId),
    start: (NodeId, u32),
    edges: Edges,
) -> Option<Option<(NodeId, u32)>> {
    let arena = realm(scope, edit.cid);
    if within(arena, end_block, start_block) {
        let mut top = start_block;
        while arena.parent_of(top) != Some(end_block) {
            top = arena.parent_of(top)?;
        }
        let Some(first) = arena.sibling(top, 1) else { return Some(None) };
        let line = first_line(arena, first, end_block);
        if !line.shows && !matches!(line.end, Some(LineEnd::Br(_) | LineEnd::Feed(..))) {
            return Some(None);
        }
        let nodes = take_line(scope, edit, first, end_block, line.end)?;
        return Some(Some(if nodes.is_empty() { start } else { move_into(scope, edit, start_block, None, &nodes, edges)? }));
    }
    // (…nothing joined to a line that is empty, the end's block the next one: `abc<br><br><p>[]def</p>` is
    // `abc<br><p>def</p>`, Chrome and Firefox — but one the deletion emptied, which goes, and one right after a block atom)
    let nested = within(arena, start_block, end_block);
    let whole = !nested && alike(scope, edit, start_block, end_block);
    let arena = realm(scope, edit.cid);
    let starts_line = line_starts_at(arena, start);
    if nested && !edges.emptied && !edges.after_atom && starts_line {
        return Some(None);
    }
    // (…where the end's block's line goes: at the end of the start's, or right after the start — after its text, or at its
    // place between children, out of the inline elements it is in that do not hold the end's block)
    let (mut parent, mut before) = match arena.get(start.0) {
        _ if !nested => (start_block, None),
        Some(n) if n.kind == NodeKind::Text => (n.parent?, arena.sibling(start.0, 1)),
        Some(n) => (start.0, n.children.get(start.1 as usize).copied()),
        None => return Some(None),
    };
    while parent != start_block && inline_level(arena, parent) != Some(false) && !within(arena, parent, end_block) {
        before = arena.sibling(parent, 1);
        parent = arena.parent_of(parent)?;
    }
    let kids = arena.get(end_block)?.children.to_vec();
    if let Some(&first) = kids.first() {
        let line = first_line(arena, first, end_block);
        let empty = !line.shows && matches!(line.end, Some(LineEnd::Block(_)));
        if line.goes_on && !empty && !whole {
            let nodes = take_line(scope, edit, first, end_block, line.end)?;
            return Some(Some(if nodes.is_empty() { start } else { move_into(scope, edit, parent, before, &nodes, edges)? }));
        }
    }
    // (…what follows the end's block on the start's line, where the removal leaves it after the moved content, or after what
    // of that line stays: `{<p>a]</p>b` is `b`, the draft and Firefox)
    let mut top = end_block;
    while let Some(p) = arena.parent_of(top).filter(|&p| p != parent && arena.get(p).is_some_and(|n| n.children.len() == 1)) {
        top = p;
    }
    let after = arena.sibling(top, 1).filter(|&n| {
        nested && arena.parent_of(top) == Some(parent) && !blank(arena, n) && (inline_content(arena, n) || arena.get(n).is_some_and(|d| d.is_html_named("br")))
    });
    let empty = only_line(arena, end_block);
    let end = if nested { start } else { (start_block, arena.get(start_block)?.children.len() as u32) };
    let joint = if empty { end } else { move_into(scope, edit, parent, before, &kids, edges)? };
    remove_emptied_up(scope, edit, end_block, start_block)?;
    if let Some(after) = after.filter(|_| !(edges.emptied && starts_line)) {
        let br = edit.element(scope, parent, "br");
        edit.insert(scope, parent, &[br], Some(after))?;
    }
    Some(Some(joint))
}
// A joint nothing of its block is before, in the text it starts with, through the inline elements that is in:
// `<p><br></p><p> <i>[]a</i></p>` is `<p><i>[]a</i></p>`, Chrome and Firefox.
fn into_text(arena: &RealmArena, block: NodeId, joint: (NodeId, u32)) -> (NodeId, u32) {
    let first = arena.get(joint.0).filter(|_| starts(arena, block, joint)).and_then(|n| n.children.first().copied());
    let inline = |&n: &NodeId| arena.is_element(n) && inline_level(arena, n) == Some(true) && arena.editing_host(n) != Some(n);
    let leaf = std::iter::successors(first, |n| arena.get(*n).filter(|_| inline(n))?.children.first().copied()).last();
    leaf.filter(|&n| arena.get(n).is_some_and(|d| d.kind == NodeKind::Text)).map_or(joint, |n| (n, 0))
}
// Whether a block holds nothing a line shows, nor an empty line: white space that collapses alone.
fn holds_nothing(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_none_or(|n| match n.kind {
        NodeKind::Text => n.data.is_empty() || (blank(arena, id) && crate::rendered::collapses_white_space(arena, n.parent)),
        NodeKind::Element if crate::caret::caret_void(arena, n) || n.is_html_named("br") => false,
        _ => n.children.iter().all(|&c| crate::deep_stack::on_deep_stack(|| holds_nothing(arena, c))),
    })
}
// Whether `id` is a `<br>`, or an inline element that holds one and nothing else: what holds an empty line open.
fn lone_br(arena: &RealmArena, id: NodeId) -> bool {
    let alone = |&n: &NodeId| match arena.get(n)?.children[..] {
        [only] if inline_level(arena, n) == Some(true) => Some(only),
        [text, only] | [only, text] if inline_level(arena, n) == Some(true) && arena.get(text).is_some_and(|t| t.kind == NodeKind::Text && t.data.is_empty()) => Some(only),
        _ => None,
    };
    std::iter::successors(Some(id), alone).last().and_then(|n| arena.get(n)).is_some_and(|n| n.is_html_named("br"))
}
// Whether two blocks are of one element name, and their content of one `white-space`.
fn alike(scope: &mut v8::PinScope<'_, '_>, edit: &Edit<'_, '_>, a: NodeId, b: NodeId) -> bool {
    let arena = realm(scope, edit.cid);
    let named = arena.get(a).zip(arena.get(b)).is_some_and(|(x, y)| x.is_html() && y.is_html() && x.local_name == y.local_name);
    named && crate::rendered::with_engine_in(scope, edit.cid, |engine, arena, _| engine.page_white_space(arena, a) == engine.page_white_space(arena, b)).unwrap_or(true)
}
// What ends a line: a `<br>`, a line feed its text keeps — the text, and the place of it there — or a block's start.
#[derive(Clone, Copy)]
enum LineEnd {
    Br(NodeId),
    Feed(NodeId, usize),
    Block(NodeId),
}
// A block's line: what ends it before the block does, whether it shows anything, and whether anything follows what ends it.
struct Line {
    end: Option<LineEnd>,
    shows: bool,
    goes_on: bool,
}
// The line of `block` that starts at its child `first`, through the inline elements it is in.
fn first_line(arena: &RealmArena, first: NodeId, block: NodeId) -> Line {
    let next = |node: NodeId| std::iter::successors(Some(node), |&n| arena.parent_of(n)).take_while(|&n| n != block).find_map(|n| arena.sibling(n, 1));
    let hidden = |node: NodeId| blank(arena, node) && crate::rendered::collapses_white_space(arena, arena.parent_of(node));
    let follows = |node: NodeId| std::iter::successors(next(node), |&n| next(n)).any(|n| !hidden(n));
    let (mut at, mut shows) = (Some(first), false);
    while let Some(node) = at {
        let Some(n) = arena.get(node) else { break };
        let feed = (n.kind == NodeKind::Text && !crate::rendered::collapses_white_space(arena, n.parent)).then(|| n.data.iter().position(|&u| u == 0x0A)).flatten();
        if let Some(k) = feed {
            return Line { end: Some(LineEnd::Feed(node, k)), shows: shows || k > 0, goes_on: k + 1 < n.data.len() || follows(node) };
        }
        if n.is_html_named("br") {
            return Line { end: Some(LineEnd::Br(node)), shows, goes_on: follows(node) };
        }
        let element = n.kind == NodeKind::Element;
        if element && inline_level(arena, node) == Some(false) {
            return Line { end: Some(LineEnd::Block(node)), shows, goes_on: true };
        }
        let entered = element && arena.editing_host(node).is_some() && !crate::rendered::is_atomic_inline(arena, node);
        let child = if entered { n.children.first().copied() } else { None };
        shows |= if element { child.is_none() } else { !hidden(node) };
        at = child.or_else(|| next(node));
    }
    Line { end: None, shows, goes_on: false }
}
// The nodes of the line of `block` that starts at its child `first`, what ended it — `end` — gone: the inline elements it
// ended in split there, and what followed left where it was.
fn take_line(scope: &mut v8::PinScope<'_, '_>, edit: &mut Edit<'_, '_>, first: NodeId, block: NodeId, end: Option<LineEnd>) -> Option<Vec<NodeId>> {
    let prev = realm(scope, edit.cid).sibling(first, -1);
    let place = match end {
        None => None,
        Some(LineEnd::Block(node)) => Some((realm(scope, edit.cid).parent_of(node)?, Some(node))),
        Some(LineEnd::Feed(text, at)) if realm(scope, edit.cid).get(text)?.data.len() > 1 => {
            edit.replace_data(scope, text, at, 1, &[])?;
            Some(edit.split_at(scope, (text, at as u32))?)
        }
        Some(LineEnd::Br(node) | LineEnd::Feed(node, _)) => {
            let arena = realm(scope, edit.cid);
            let place = (arena.parent_of(node)?, arena.sibling(node, 1));
            edit.remove(scope, node)?;
            Some(place)
        }
    };
    let mut rest = None;
    if let Some((mut parent, mut before)) = place {
        // (…out of the elements it is at an edge of, one that left empty gone)
        while parent != block {
            let arena = realm(scope, edit.cid);
            let (emptied, up) = (arena.get(parent)?.children.is_empty(), arena.parent_of(parent)?);
            match before {
                None => before = arena.sibling(parent, 1),
                Some(b) if arena.sibling(b, -1).is_none() => before = Some(parent),
                Some(_) => break,
            }
            if emptied {
                edit.remove(scope, parent)?;
            }
            parent = up;
        }
        let (copy, next) = edit.split_inlines(scope, parent, before, block)?;
        if let Some(copy) = copy {
            edit.insert(scope, block, &[copy], next)?;
        }
        rest = copy.or(next);
    }
    let arena = realm(scope, edit.cid);
    let start = prev.map_or_else(|| arena.get(block).and_then(|n| n.children.first().copied()), |p| arena.sibling(p, 1));
    Some(std::iter::successors(start, |&n| arena.sibling(n, 1)).take_while(|&n| Some(n) != rest).collect())
}
// `gone` removed, and the ancestors that leaves empty, or with white space alone — short of any that holds `keep`, the host at most.
fn remove_emptied_up(
    scope: &mut v8::PinScope<'_, '_>,
    edit: &mut Edit<'_, '_>,
    mut gone: NodeId,
    keep: NodeId,
) -> Option<()> {
    loop {
        let parent = realm(scope, edit.cid).parent_of(gone)?;
        edit.remove(scope, gone)?;
        let arena = realm(scope, edit.cid);
        let empty = arena.get(parent).is_some_and(|n| n.children.iter().all(|&c| blank(arena, c)));
        if !empty || within(arena, parent, keep) || arena.editing_host(parent) == Some(parent) {
            return Some(());
        }
        gone = parent;
    }
}
// What a joint is made of: whether the start was at the end of its line and the end at the start of its own before anything
// was deleted, the white space beside them showing nothing; whether that emptied the end's block, with some of the start's
// line; whether the text either side is made one; and whether the start was between a block atom and the end's block.
#[derive(Clone, Copy)]
struct Edges {
    start: bool,
    end: bool,
    emptied: bool,
    merge: bool,
    after_atom: bool,
}
// `nodes`, children of one block, into `parent` before `before` (none: last), and the text either side of the joint, the
// white space that showed nothing at their lines' `edges` gone, one text with `merge`: the first moved one's data the end of
// the text before it, and it gone (Chrome). The joint.
fn move_into(
    scope: &mut v8::PinScope<'_, '_>,
    edit: &mut Edit<'_, '_>,
    parent: NodeId,
    before: Option<NodeId>,
    nodes: &[NodeId],
    edges: Edges,
) -> Option<(NodeId, u32)> {
    let arena = realm(scope, edit.cid);
    let last = match before {
        Some(b) => arena.sibling(b, -1),
        None => arena.get(parent)?.children.last().copied(),
    };
    let is_text = |arena: &RealmArena, n: Option<NodeId>| n.filter(|&n| arena.get(n).is_some_and(|d| d.kind == NodeKind::Text));
    if let Some(ends) = is_text(arena, last).filter(|_| edges.start) {
        let end = arena.get(ends)?.data.len() as u32;
        crate::editing::collapse_space(scope, edit.caller, (ends, end), false)?;
    }
    if let Some(starts) = is_text(realm(scope, edit.cid), nodes.first().copied()).filter(|_| edges.end) {
        crate::editing::collapse_space(scope, edit.caller, (starts, 0), false)?;
    }
    let nodes = keep_white_space(scope, edit, parent, nodes)?;
    edit.move_before(scope, parent, &nodes, before)?;
    let arena = realm(scope, edit.cid);
    if let (Some(prev), Some(moved), true) = (is_text(arena, last), is_text(arena, nodes.first().copied()), edges.merge) {
        let (at, data) = (arena.get(prev)?.data.len(), arena.get(moved)?.data.clone());
        edit.replace_data(scope, prev, at, 0, &data)?;
        edit.remove(scope, moved)?;
        return Some((prev, at as u32));
    }
    let first = *nodes.first()?;
    Some((parent, arena.child_index(first) as u32))
}
// `nodes`, on their way from the block they are in to `parent`, which the page gives another `white-space`, keeping theirs:
// an element by a style of its own, a text in a `<span>` of it (`<div style="white-space: pre">a</div><p>b</p>` is `<div
// style="white-space: pre">a<span style="white-space: normal">b</span></div>`, Chrome and Firefox) — none where either is
// the user agent's, a `<pre>`'s (WPT join-pre-and-other-block: "traditional behavior"), and none in a `<style>` or a
// `<script>` the page shows, whose content is text alone (Firefox; Chrome where what comes is `normal`).
fn keep_white_space(scope: &mut v8::PinScope<'_, '_>, edit: &mut Edit<'_, '_>, parent: NodeId, nodes: &[NodeId]) -> Option<Vec<NodeId>> {
    if realm(scope, edit.cid).get(parent).is_some_and(|p| p.is_html_named("style") || p.is_html_named("script")) {
        return Some(nodes.to_vec());
    }
    let kept = crate::rendered::with_engine_in(scope, edit.cid, |engine, arena, _| {
        let there = engine.page_white_space(arena, parent)?;
        let shows = |&&n: &&NodeId| arena.get(n).is_some_and(|d| !d.children.is_empty() || (d.kind == NodeKind::Text && !d.data.is_empty()));
        let theirs = |n: NodeId| engine.page_white_space(arena, n).filter(|&said| said != there);
        Some(nodes.iter().filter(shows).filter_map(|&n| Some((n, theirs(n)?))).collect::<Vec<_>>())
    });
    let mut out = nodes.to_vec();
    for (node, white_space) in kept.flatten().unwrap_or_default() {
        if realm(scope, edit.cid).is_element(node) {
            edit.set_style(scope, node, "white-space", Some(white_space));
            continue;
        }
        let span = edit.element(scope, parent, "span");
        edit.set_style(scope, span, "white-space", Some(white_space));
        edit.move_into(scope, span, &[node])?;
        out.iter_mut().filter(|n| **n == node).for_each(|n| *n = span);
    }
    Some(out)
}

// From `node` up, the empty text and the inline elements a deletion left empty removed, short of `block` (Chrome:
// `x<b>y</b>z`, the `y` deleted, is `xz`), and of what `keep` is in: the place before the outermost one removed, where any
// was.
fn clear_emptied(
    scope: &mut v8::PinScope<'_, '_>,
    edit: &mut Edit<'_, '_>,
    block: NodeId,
    node: NodeId,
    keep: Option<NodeId>,
) -> Option<Option<(NodeId, u32)>> {
    let mut place = None;
    let mut at = node;
    loop {
        let arena = realm(scope, edit.cid);
        let Some(n) = arena.get(at) else { break };
        let empty = match n.kind {
            NodeKind::Text => n.data.is_empty(),
            NodeKind::Element => n.children.is_empty() && !crate::caret::caret_void(arena, n) && inline_level(arena, at) != Some(false),
            _ => false,
        };
        let Some(parent) = arena.parent_of(at).filter(|_| empty && at != block && within(arena, block, at) && !keep.is_some_and(|k| within(arena, at, k))) else { break };
        place = Some((parent, arena.child_index(at) as u32));
        edit.remove(scope, at)?;
        at = parent;
    }
    Some(place)
}

// The white space a deletion brought together, kept as the line shows it, Chrome and Firefox: what ran together at the
// caret collapsed as it shows (`abc <b>def</b>  ghi`, its first part deleted, is `&nbsp;ghi`, the run a line's start); a space
// after the caret that starts its text a no-break one (`abc ` and ` ghi` is `abc &nbsp;ghi`, `ab|<img> cd` is `ab&nbsp;cd`) —
// where two blocks were joined, or something is inserted in what is left next (`apart`), only after another. Where a
// step took the white space before it (`space`: `Draws`), which it was one with, it goes too, back (Chrome, Firefox:
// `<b>ab |</b> cd` is `<b>ab</b>cd`), and stays as it was, on (Firefox, the draft; Chrome has it go). Where the caret is
// then.
fn settle_space(scope: &mut v8::PinScope<'_, '_>, edit: &Edit<'_, '_>, caret: (NodeId, u32), apart: bool, space: Option<bool>) -> Option<(NodeId, u32)> {
    let caret = (caret.0, crate::editing::rebalance_collapsed(scope, edit.caller, caret.0, caret.1)?);
    let arena = realm(scope, edit.cid);
    let text = arena.get(caret.0).filter(|n| n.kind == NodeKind::Text);
    let place = if text.is_some() && caret.1 == 0 { (arena.parent_of(caret.0)?, arena.child_index(caret.0) as u32) } else { caret };
    let beside = crate::editing::line_space(arena, place, true).0;
    let Some(&(after, 0, _)) = beside.first() else { return Some(caret) };
    let spaced = text.is_some_and(|n| caret.1 > 0 && matches!(n.data.last(), Some(0x20 | 0xA0)));
    if space == Some(false) && !spaced {
        return crate::editing::cut_spaces(scope, edit.caller, caret, beside);
    }
    if after != caret.0 && !spaced {
        crate::editing::rebalance_collapsed(scope, edit.caller, after, 0)?;
    }
    if spaced || (!apart && space.is_none()) {
        crate::editing::space_to_nbsp(scope, edit.caller, after)?;
    }
    Some(caret)
}

// Where a line shows the caret of a place between children: at the end of the text before it, or, where the line ends there,
// of what the inline elements before it hold (`<b>ab</b>|` in `<p>` is `<b>ab|</b>`); at a line's start, at that of what
// they do after it — of those `draws` has it go in, none where something is inserted there next.
fn drawn_on(arena: &RealmArena, place: (NodeId, u32), draws: Option<Draws>) -> (NodeId, u32) {
    if !arena.is_element(place.0) {
        return place;
    }
    // (…and those that end in white space hidden there, kept as `&nbsp;`: the draft, Chrome)
    let spaced = !crate::editing::line_space(arena, place, false).0.is_empty();
    let holds = |n: NodeId, forward: bool| {
        let unlinked = || crate::editing_insert::link_of(arena, n).is_none();
        draws.is_some_and(|draws| match forward {
            true => draws.after == After::Links || (draws.after == After::Elements && unlinked()),
            false => draws.before || (spaced && unlinked()),
        }) && inline_level(arena, n) == Some(true) && !crate::rendered::is_atomic_inline(arena, n) && arena.editing_host(n).is_some()
            && arena.get(n).is_some_and(|d| !d.children.is_empty() && !d.is_html_named("br") && !crate::caret::caret_void(arena, d))
    };
    let text = |n: NodeId| arena.get(n).is_some_and(|d| d.kind == NodeKind::Text);
    let (ends, starts) = (crate::editing::line_space(arena, place, true).1 != Edge::Content, line_starts_at(arena, place));
    let step = |forward: bool| {
        move |&at: &(NodeId, u32)| {
            let n = beside(arena, at, forward).filter(|&n| text(n) || holds(n, forward))?;
            Some((n, if forward { 0 } else { crate::range_contents::node_length(arena, n) }))
        }
    };
    let deepest = |forward: bool| std::iter::successors(Some(place), step(forward)).last().unwrap_or(place);
    match () {
        _ if follows_text(arena, place) => deepest(false),
        _ if starts => deepest(true),
        _ if ends => deepest(false),
        _ => place,
    }
}
fn follows_text(arena: &RealmArena, place: (NodeId, u32)) -> bool {
    beside(arena, place, false).and_then(|n| arena.get(n)).is_some_and(|n| n.kind == NodeKind::Text)
}

// Whether `host` is in a `plaintext-only` one, or is one.
pub(crate) fn in_plaintext(arena: &RealmArena, host: NodeId) -> bool {
    arena.editing_root(host).and_then(|root| arena.get(root)).is_some_and(crate::editing_commands::plaintext_only)
}
// Whether `text`, emptied, was all of its line and is in an inline element of a `plaintext-only` host, which has no command
// to give the line its style again: the element stays, round the `<br>` that holds the line open (the draft, Firefox, where
// Chrome removes it as in any host) — but a link, which what is typed there would be out of; and, after a step back,
// where the line is not its block's, or the host's, first (neither engine keeps it).
fn holds_style(arena: &RealmArena, host: NodeId, block: NodeId, text: NodeId, back: bool) -> bool {
    let first = |n: NodeId| arena.parent_of(n).is_some_and(|p| nearest(arena, p, arena.child_index(n) as u32, false).is_none());
    in_plaintext(arena, host)
        && (!back || std::iter::successors(Some(text), |&n| arena.parent_of(n)).take_while(|&n| n != block).all(first))
        && arena.get(text).is_some_and(|n| n.kind == NodeKind::Text && n.data.is_empty())
        && arena.parent_of(text).is_some_and(|p| p != block && p != host && inline_level(arena, p) == Some(true))
        && crate::editing_insert::link_of(arena, text).is_none()
        && crate::editing::line_space(arena, (text, 0), true).1 == Edge::Block
        && crate::editing::line_space(arena, (text, 0), false).1 != Edge::Content
}

// What a deletion leaves tidied: the white space that showed nothing at the line's edge the caret is at gone; the inline
// elements and the text it emptied at either end removed — the end's first — the caret before what went at the start; the
// start's block, or the one the caret is in, left empty, or a line it emptied between blocks, held open by a `<br>` the
// caret is before (`line`: it took a line's content from between them); the caret, between children, at the end of the text before it, where there is one; and the white space
// brought together kept as the line shows it. Where the caret lands.
fn tidy(
    scope: &mut v8::PinScope<'_, '_>,
    edit: &mut Edit<'_, '_>,
    (start_block, end_block): (NodeId, NodeId),
    start: (NodeId, u32),
    end: NodeId,
    line: bool,
    keep: Option<NodeId>,
    draws: Draws,
) -> Option<(NodeId, u32)> {
    let joined = start_block != end_block;
    let (mut start, spaced) = crate::editing::drop_hidden_space(scope, edit.caller, start)?;
    // (…a text of white space alone gone with it, and the elements it leaves empty: `ab|<b> </b>`, its `b` taken back, is
    // `a`, Chrome and Firefox)
    for text in spaced.into_iter().filter(|&t| t != start.0 && t != end) {
        if let Some((parent, at)) = clear_emptied(scope, edit, start_block, text, keep)? {
            if parent == start.0 && at < start.1 {
                start.1 -= 1;
            }
        }
    }
    if start.0 == end && keep.is_none() && holds_style(realm(scope, edit.cid), edit.host, start_block, end, draws.back) {
        let arena = realm(scope, edit.cid);
        let (parent, at) = (arena.parent_of(end)?, arena.child_index(end) as u32);
        let br = edit.element(scope, parent, "br");
        edit.insert(scope, parent, &[br], Some(end))?;
        edit.remove(scope, end)?;
        return Some((parent, at));
    }
    let gone = !within(realm(scope, edit.cid), edit.host, end_block);
    let end_block = if within(realm(scope, edit.cid), end_block, end) { end_block } else { start_block };
    let end_place = clear_emptied(scope, edit, end_block, end, keep)?;
    let mut caret = if within(realm(scope, edit.cid), start_block, start.0) { start } else { end_place.unwrap_or(start) };
    let mut emptied = line || gone || end_place.is_some();
    if within(realm(scope, edit.cid), start_block, caret.0) && caret.0 != start_block {
        if let Some(place) = clear_emptied(scope, edit, start_block, caret.0, keep)? {
            (caret, emptied) = (place, true);
        }
    }
    let arena = realm(scope, edit.cid);
    let blocks = [start_block, block_of(arena, caret.0, edit.host)];
    if let Some(block) = blocks.into_iter().find(|&b| arena.get(b).is_some_and(|n| n.children.is_empty())) {
        // (…an inline host left empty as it is: Chrome, Firefox)
        if inline_level(arena, block) == Some(true) {
            return Some((block, 0));
        }
        let br = edit.element(scope, block, "br");
        edit.insert(scope, block, &[br], None)?;
        return Some((block, 0));
    }
    // (…on a line of its own a `<br>` starts, which another holds open; or one the deletion emptied between blocks, or
    // before a float: `<p>a</p>x<p>b</p>`, its `x` deleted, is `<p>a</p><br><p>b</p>`, Chrome and Firefox)
    if arena.is_element(caret.0) {
        let next = arena.get(caret.0).and_then(|n| n.children.get(caret.1 as usize).copied());
        let starts = match edge(arena, caret.0, next, false) {
            Edge::Br => true,
            Edge::Block => emptied,
            Edge::Content => false,
        };
        if starts && edge(arena, caret.0, next, true) == Edge::Block {
            let br = edit.element(scope, caret.0, "br");
            edit.insert(scope, caret.0, &[br], next)?;
            return Some(caret);
        }
    }
    // (…and one a line feed its text keeps starts: `a\nb`, its `b` taken back, is `a\n<br>`, Chrome and Firefox)
    if after_last_feed(arena, caret) {
        let (parent, next) = (arena.parent_of(caret.0)?, arena.sibling(caret.0, 1));
        let br = edit.element(scope, parent, "br");
        edit.insert(scope, parent, &[br], next)?;
        return Some(caret);
    }
    let caret = drawn_on(realm(scope, edit.cid), caret, keep.is_none().then_some(draws));
    settle_space(scope, edit, caret, joined || keep.is_some(), draws.space)
}

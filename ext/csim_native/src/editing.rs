// What the engine's edits of an editing host — deleting, inserting and `document.execCommand`'s (editing_delete.rs,
// editing_insert.rs, editing_draft.rs) — share: the host a selection edits, the block, the table cell and the non-editable
// island a place is in; what a line holds and where it ends; the nodes the engine makes; and the white space an edit
// brings together rebalanced as the line shows it (`rebalance_space`).

use crate::dom::{realm, NodeData, NodeId, NodeKind, RealmArena};

// The elements HTML's rendering lays out as blocks — `display: block`, `list-item`, a table — anything else, an unknown
// or custom element too, inline: what an element the engine made, which nothing has styled yet, is taken for.
const BLOCK_TAGS: [&str; 52] = [
    "address", "article", "aside", "blockquote", "body", "caption", "center", "col", "colgroup", "dd", "details", "dialog", "dir",
    "div", "dl", "dt", "fieldset", "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hgroup",
    "hr", "html", "legend", "li", "listing", "main", "menu", "nav", "ol", "p", "plaintext", "pre", "search", "section", "summary",
    "table", "tbody", "td", "tfoot", "th", "thead", "tr", "ul",
];
// Whether `id` is laid out inline — by its computed style, or, where it has none yet (one an edit made), by its name.
pub(crate) fn inline_level(arena: &RealmArena, id: NodeId) -> Option<bool> {
    crate::rendered::is_inline_level(arena, id).or_else(|| {
        arena.get(id).filter(|n| n.kind == NodeKind::Element).map(|n| !(n.ns == web_atoms::ns!(html) && BLOCK_TAGS.contains(&&*n.local_name)))
    })
}
// The editing host a selection from `anchor` to `focus` edits, and its range in it, start first: its anchor's — none
// where that is in a non-editable island or no host (Chrome) — the focus, where it is outside the host, at its edge, and
// where it is in a non-editable island in it, out of the island on the anchor's side (Chrome: `a[<span
// contenteditable=false>X]Y</span>b`, typed over, is `x<span contenteditable=false>XY</span>b`). A design-mode
// document's is its body where the selection is in it or the head (`design_mode_body`): its document element would take
// the head into a block an edit wraps — an end outside the body, the anchor's too, at the body's edge on its side.
#[allow(clippy::type_complexity)]
pub(crate) fn selection_host(arena: &RealmArena, anchor: (NodeId, u32), focus: (NodeId, u32)) -> Option<(NodeId, ((NodeId, u32), (NodeId, u32)))> {
    let start = if arena.is_element(anchor.0) { anchor.0 } else { arena.parent_of(anchor.0)? };
    let root = arena.editing_host(start)?;
    let host = arena.design_mode_body(root, start);
    // (…one from an element a script put beside a design-mode body, which edits in place, to the body, the head or the
    // document element edits nothing: the head is never in an edit's range. One from the body side to such an element
    // is the body's, its end at the body's edge: Chrome.)
    if host == root {
        let end = if arena.is_element(focus.0) { focus.0 } else { arena.parent_of(focus.0)? };
        if arena.design_mode_body(root, end) != root {
            return None;
        }
    }
    let backward = crate::ranges::compare_points(arena, anchor, focus)? == std::cmp::Ordering::Greater;
    let clamp = |(node, offset): (NodeId, u32), after: bool| -> Option<(NodeId, u32)> {
        if !within(arena, host, node) {
            let before = crate::ranges::compare_points(arena, (node, offset), (host, 0))? == std::cmp::Ordering::Less;
            return Some(if before { (host, 0) } else { (host, arena.get(host)?.children.len() as u32) });
        }
        Some(match island_of(arena, node, host) {
            Some(island) => (arena.parent_of(island)?, arena.child_index(island) as u32 + after as u32),
            None => (node, offset),
        })
    };
    // (…both ends in one leaf the one place beside it, the anchor's: nothing of the leaf selected)
    let (anchor, focus) = (clamp(anchor, !backward)?, clamp(focus, backward)?);
    let (anchor, focus) = if anchor.0 == focus.0 && beside_leaf(arena, anchor).0 != anchor.0 {
        let place = beside_leaf(arena, if backward { focus } else { anchor });
        (place, place)
    } else {
        (beside_leaf(arena, anchor), beside_leaf(arena, focus))
    };
    Some((host, if backward { (focus, anchor) } else { (anchor, focus) }))
}
// A place in a comment or a processing instruction — which an edit puts nothing in — as the place before it (at its
// start) or after it (anywhere else); any other place as it is.
pub(crate) fn beside_leaf(arena: &RealmArena, (node, offset): (NodeId, u32)) -> (NodeId, u32) {
    let leaf = arena.get(node).is_some_and(|n| matches!(n.kind, NodeKind::Comment | NodeKind::ProcessingInstruction));
    match arena.parent_of(node).filter(|_| leaf) {
        Some(parent) => (parent, arena.child_index(node) as u32 + (offset > 0) as u32),
        None => (node, offset),
    }
}
// The block a place in `node` is in: its nearest inclusive ancestor that is no inline — a block, a table's part, a list
// item — or `host`, at most.
pub(crate) fn block_of(arena: &RealmArena, node: NodeId, host: NodeId) -> NodeId {
    let mut at = if arena.is_element(node) { node } else { arena.parent_of(node).unwrap_or(node) };
    while at != host && inline_level(arena, at) != Some(false) {
        match arena.parent_of(at) {
            Some(p) => at = p,
            None => break,
        }
    }
    at
}
// …the table cell (or caption) it is in, below `host` — or `host`: what a deletion never joins across.
pub(crate) fn cell_of(arena: &RealmArena, node: NodeId, host: NodeId) -> NodeId {
    let mut at = Some(node);
    while let Some(n) = at.filter(|&n| n != host) {
        if arena.get(n).is_some_and(|d| d.is_html_named("td") || d.is_html_named("th") || d.is_html_named("caption")) {
            return n;
        }
        at = arena.parent_of(n);
    }
    host
}
// …whether an element is a table's own — the table or a part of its structure — which no join moves content into or out
// of.
pub(crate) fn table_part(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| ["table", "thead", "tbody", "tfoot", "tr", "td", "th", "caption", "colgroup", "col"].iter().any(|t| n.is_html_named(t)))
}
// …and the outermost element `node` is in, below `host`, that its editing does not reach (`contenteditable=false`): an
// island a deletion takes whole.
pub(crate) fn island_of(arena: &RealmArena, node: NodeId, host: NodeId) -> Option<NodeId> {
    let mut island = None;
    let mut at = Some(node);
    while let Some(n) = at.filter(|&n| n != host) {
        if arena.is_element(n) && arena.editing_host(n).is_none() {
            island = Some(n);
        }
        at = arena.parent_of(n);
    }
    island
}
// Whether `node` is `root` or in it.
pub(crate) fn within(arena: &RealmArena, root: NodeId, node: NodeId) -> bool {
    let mut at = Some(node);
    while let Some(n) = at {
        if n == root {
            return true;
        }
        at = arena.parent_of(n);
    }
    false
}
// Whether `id` is content on a line: text, or an inline element other than a `<br>`.
pub(crate) fn inline_content(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| n.kind == NodeKind::Text || (n.kind == NodeKind::Element && !n.is_html_named("br") && inline_level(arena, id) != Some(false)))
}
// Whether `id` is text of white space alone — what a line shows nothing of between blocks.
pub(crate) fn blank(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| n.kind == NodeKind::Text && n.data.iter().all(|&c| matches!(c, 0x20 | 0x09 | 0x0A | 0x0C | 0x0D)))
}

// What a line meets at an edge: more of its content, a `<br>` — or a line feed its text keeps — that ends it, or the edge
// of its block.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Edge {
    Content,
    Br,
    Block,
}
// Whether the text `n` is entered, going on (`forward`) or back, by a line feed it keeps: a line's edge as a `<br>` is.
fn feed_at_edge(arena: &RealmArena, n: &NodeData, forward: bool) -> bool {
    (if forward { n.data.first() } else { n.data.last() }) == Some(&0x0A) && !crate::rendered::collapses_white_space(arena, n.parent)
}
// What the line meets going on (`forward`) — or back — from the place before `child` in `parent` (none: its end), past
// empty text and white space, which what it leads to makes show or not, and into and out of inline elements: a block's edge
// where it climbs out of one, or an editing host.
pub(crate) fn edge(arena: &RealmArena, parent: NodeId, child: Option<NodeId>, forward: bool) -> Edge {
    let first = |p: NodeId| arena.get(p).and_then(|n| if forward { n.children.first() } else { n.children.last() }.copied());
    let (mut parent, mut next) = (parent, if forward { child } else { child.map_or_else(|| first(parent), |c| arena.sibling(c, -1)) });
    loop {
        let Some(at) = next else {
            // (…out of an inline element, on; out of anything else, at the line's edge)
            match arena.parent_of(parent) {
                Some(up) if inline_level(arena, parent) == Some(true) && arena.editing_host(parent) != Some(parent) => {
                    next = arena.sibling(parent, if forward { 1 } else { -1 });
                    parent = up;
                    continue;
                }
                _ => return Edge::Block,
            }
        };
        let Some(n) = arena.get(at) else { return Edge::Block };
        match n.kind {
            NodeKind::Text if n.data.is_empty() || (blank(arena, at) && crate::rendered::collapses_white_space(arena, n.parent)) => next = arena.sibling(at, if forward { 1 } else { -1 }),
            NodeKind::Text if feed_at_edge(arena, n, forward) => return Edge::Br,
            NodeKind::Text => return Edge::Content,
            NodeKind::Element if n.is_html_named("br") => return Edge::Br,
            NodeKind::Element if inline_level(arena, at) == Some(false) => return Edge::Block,
            NodeKind::Element if crate::caret::caret_void(arena, n) || crate::rendered::is_atomic_inline(arena, at) => return Edge::Content,
            NodeKind::Element => {
                parent = at;
                next = first(at);
            }
            _ => next = arena.sibling(at, if forward { 1 } else { -1 }),
        }
    }
}
// …from `node`'s edge on that side.
pub(crate) fn line_edge(arena: &RealmArena, node: NodeId, forward: bool) -> Edge {
    match arena.parent_of(node) {
        Some(parent) => edge(arena, parent, if forward { arena.sibling(node, 1) } else { Some(node) }, forward),
        None => Edge::Block,
    }
}
// Whether a line starts at a place: nothing before it on its line.
pub(crate) fn line_starts_at(arena: &RealmArena, (node, offset): (NodeId, u32)) -> bool {
    let Some(n) = arena.get(node) else { return false };
    if n.kind != NodeKind::Text {
        return edge(arena, node, n.children.get(offset as usize).copied(), false) != Edge::Content;
    }
    match n.data[..(offset as usize).min(n.data.len())].last() {
        Some(&last) => last == 0x0A && !crate::rendered::collapses_white_space(arena, n.parent),
        None => line_edge(arena, node, false) != Edge::Content,
    }
}
// Whether `id` holds something a line shows: text, or a void element or an atom other than a `<br>`.
pub(crate) fn has_content(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| match n.kind {
        NodeKind::Text => !n.data.is_empty(),
        NodeKind::Element if n.is_html_named("br") => false,
        NodeKind::Element if crate::caret::caret_void(arena, n) => true,
        _ => n.children.iter().any(|&c| crate::deep_stack::on_deep_stack(|| has_content(arena, c))),
    })
}

// The white space around the code units `from` to `to` of the text `node` — and what they hold — rebalanced as Chrome
// does after an edit, where white space collapses: each run of spaces and no-break spaces, a single space between
// content a space, any other alternating no-break space and space, a no-break space first, and — where it ends the line —
// last; one that starts the line a no-break space first too (`a&nbsp; b`, `a&nbsp; &nbsp;b`, `ab&nbsp;&nbsp;`).
pub(crate) fn rebalance_space(scope: &mut v8::PinScope<'_, '_>, caller: i32, node: NodeId, from: u32, to: u32) -> Option<()> {
    rebalance(scope, caller, node, from, to, Around::Edit).map(|_| ())
}
// …and around what was typed, one at either end of the text beside an element too, whatever its line goes on with there:
// `<b>a</b>&nbsp;b`, Chrome and Firefox, where the execCommand draft's canonical space there is a plain one.
pub(crate) fn rebalance_typed(scope: &mut v8::PinScope<'_, '_>, caller: i32, node: NodeId, from: u32, to: u32) -> Option<()> {
    rebalance(scope, caller, node, from, to, Around::Typed).map(|_| ())
}
// …and at `at` of a text an edit left as it was, a run of plain spaces there one as it shows: where `at` is then.
pub(crate) fn rebalance_collapsed(scope: &mut v8::PinScope<'_, '_>, caller: i32, node: NodeId, at: u32) -> Option<u32> {
    rebalance(scope, caller, node, at, at, Around::Joint)
}
// Whether a text in `parent` shows `unit` as a space, one with those beside it where it is no no-break space: a line feed of
// the source too, where the white space there collapses.
fn is_space(arena: &RealmArena, parent: Option<NodeId>, unit: u16) -> bool {
    matches!(unit, 0x20 | 0xA0) || (matches!(unit, 0x0A | 0x0D) && crate::rendered::collapses_white_space(arena, parent))
}
// The text before the text `node` on its line, up and down through inline elements alone.
pub(crate) fn previous_leaf_text(arena: &RealmArena, node: NodeId) -> Option<NodeId> {
    let mut up = node;
    let mut at = loop {
        match arena.sibling(up, -1) {
            Some(before) => break before,
            None => up = arena.parent_of(up).filter(|&p| inline_level(arena, p) == Some(true) && arena.editing_host(p) != Some(p))?,
        }
    };
    loop {
        let n = arena.get(at)?;
        match n.kind {
            NodeKind::Text => return Some(at),
            NodeKind::Element if inline_level(arena, at) == Some(true) => at = n.children.last().copied()?,
            _ => return None,
        }
    }
}
// The first text a place's line goes on with — down what follows the place, inline — where it starts with a space.
pub(crate) fn next_leaf_text(arena: &RealmArena, (node, offset): (NodeId, u32)) -> Option<NodeId> {
    let n = arena.get(node)?;
    let mut at = if n.kind == NodeKind::Text {
        if (offset as usize) < n.data.len() {
            return None;
        }
        arena.sibling(node, 1)
    } else {
        n.children.get(offset as usize).copied()
    };
    while let Some(id) = at {
        let d = arena.get(id)?;
        match d.kind {
            NodeKind::Text if d.data.first().is_some_and(|&u| u != 0xA0 && is_space(arena, d.parent, u)) => return Some(id),
            NodeKind::Element if inline_level(arena, id) == Some(true) => at = d.children.first().copied(),
            _ => return None,
        }
    }
    None
}
// …its first unit a no-break space, where the white space collapses there.
pub(crate) fn space_to_nbsp(scope: &mut v8::PinScope<'_, '_>, caller: i32, node: NodeId) -> Option<()> {
    let arena = &crate::dom::dom(scope).arena;
    let n = arena.get(node).filter(|n| n.kind == NodeKind::Text)?;
    if !crate::rendered::collapses_spaces(arena, n.parent) {
        return Some(());
    }
    let object = crate::dom::node_value(scope, Some(node));
    if crate::dom::factory_threw(scope) {
        return None;
    }
    let string = v8::String::new_from_two_byte(scope, &[0xA0], v8::NewStringType::Normal)?;
    crate::character_data::replace_data(scope, caller, node, object, 0, 1, string).ok()?;
    Some(())
}
// The white space about the place an insertion goes to as it shows there, before the insertion makes more of it show: none
// of a run that starts or ends its line, one space of one between content (Chrome, Firefox: `ab  |`, a space typed, is
// `ab&nbsp;`). Where the place is then.
pub(crate) fn collapse_space(scope: &mut v8::PinScope<'_, '_>, caller: i32, place: (NodeId, u32)) -> Option<(NodeId, u32)> {
    let Some((data, at)) = collapsing_text(&crate::dom::dom(scope).arena, place) else { return collapse_line_edge(scope, caller, place) };
    let from = at - data[..at].iter().rev().take_while(|&&u| crate::rendered::is_collapsible_ws(u)).count();
    let to = at + data[at..].iter().take_while(|&&u| crate::rendered::is_collapsible_ws(u)).count();
    let arena = &crate::dom::dom(scope).arena;
    let edge = (from == 0 && line_edge(arena, place.0, false) != Edge::Content) || (to == data.len() && line_edge(arena, place.0, true) != Edge::Content);
    let kept = if edge { from } else { (from + 1).min(to) };
    cut(scope, caller, place.0, kept, to)?;
    Some((place.0, at.min(kept) as u32))
}
// …where white space collapses but its line feeds, that at either end of a line alone: `abc |`, `x` typed, is `abcx` in
// `white-space: pre-line` too (Chrome, Firefox).
fn collapse_line_edge(scope: &mut v8::PinScope<'_, '_>, caller: i32, (node, offset): (NodeId, u32)) -> Option<(NodeId, u32)> {
    let arena = &crate::dom::dom(scope).arena;
    let spaces = |n: &crate::dom::NodeData| {
        let at = (offset as usize).min(n.data.len());
        let space = |&&u: &&u16| u != 0x0A && crate::rendered::is_collapsible_ws(u);
        let (from, to) = (at - n.data[..at].iter().rev().take_while(space).count(), at + n.data[at..].iter().take_while(space).count());
        let starts = if from == 0 { line_edge(arena, node, false) == Edge::Block } else { n.data[from - 1] == 0x0A };
        let ends = if to == n.data.len() { line_edge(arena, node, true) == Edge::Block } else { n.data[to] == 0x0A };
        (from < to && (starts || ends)).then_some((from, to))
    };
    let run = arena.get(node).filter(|n| n.kind == NodeKind::Text && crate::rendered::collapses_spaces(arena, n.parent)).and_then(spaces);
    let Some((from, to)) = run else { return Some((node, offset)) };
    cut(scope, caller, node, from, to)?;
    Some((node, from as u32))
}
// …and about the place a deletion leaves: none of what starts the line before it, or ends the line after it, which showed
// nothing before the deletion either.
pub(crate) fn drop_hidden_space(scope: &mut v8::PinScope<'_, '_>, caller: i32, place: (NodeId, u32)) -> Option<(NodeId, u32)> {
    let arena = &crate::dom::dom(scope).arena;
    let Some(n) = arena.get(place.0).filter(|n| n.kind == NodeKind::Text && crate::rendered::collapses_spaces(arena, n.parent)) else { return Some(place) };
    let (data, at) = (&n.data, (place.1 as usize).min(n.data.len()));
    // (…a line feed the text shows ends its line: `white-space: pre-line`)
    let feeds = !crate::rendered::collapses_white_space(arena, n.parent);
    let space = |&&u: &&u16| crate::rendered::is_collapsible_ws(u) && !(feeds && u == 0x0A);
    let (from, to) = (at - data[..at].iter().rev().take_while(space).count(), at + data[at..].iter().take_while(space).count());
    let starts = if from == 0 { line_edge(arena, place.0, false) != Edge::Content } else { feeds && data[from - 1] == 0x0A };
    let ends = if to == data.len() { line_edge(arena, place.0, true) != Edge::Content } else { feeds && data[to] == 0x0A };
    let (from, to) = (if starts { from } else { at }, if ends { to } else { at });
    cut(scope, caller, place.0, from, to)?;
    Some((place.0, from as u32))
}
// Whether nothing of the text at `place` shows from it to its line's edge, after it (`forward`) or before: white space
// beside it shows nothing either.
pub(crate) fn at_line_edge(arena: &RealmArena, place: (NodeId, u32), forward: bool) -> bool {
    let place = match arena.get(place.0).filter(|n| n.kind == NodeKind::Element) {
        Some(n) if forward => (place.1 as usize).checked_sub(1).and_then(|i| n.children.get(i)).map_or(place, |&c| (c, u32::MAX)),
        Some(n) => n.children.get(place.1 as usize).map_or(place, |&c| (c, 0)),
        None => place,
    };
    collapsing_text(arena, place).is_some_and(|(data, at)| {
        let part = if forward { &data[at..] } else { &data[..at] };
        part.iter().all(|&u| crate::rendered::is_collapsible_ws(u)) && line_edge(arena, place.0, forward) != Edge::Content
    })
}
fn collapsing_text(arena: &RealmArena, (node, offset): (NodeId, u32)) -> Option<(Vec<u16>, usize)> {
    let n = arena.get(node).filter(|n| n.kind == NodeKind::Text && crate::rendered::collapses_white_space(arena, n.parent))?;
    Some((n.data.to_vec(), (offset as usize).min(n.data.len())))
}
// The code units from `from` to `to` of the text `node` deleted.
fn cut(scope: &mut v8::PinScope<'_, '_>, caller: i32, node: NodeId, from: usize, to: usize) -> Option<()> {
    if from == to {
        return Some(());
    }
    let object = crate::dom::node_value(scope, Some(node));
    if crate::dom::factory_threw(scope) {
        return None;
    }
    crate::character_data::replace_data(scope, caller, node, object, from, to - from, v8::String::empty(scope)).ok()
}
// What a run of white space is rebalanced around: an edit, one that typed text, or the place one brought it together at.
#[derive(Clone, Copy, PartialEq)]
enum Around {
    Edit,
    Typed,
    Joint,
}
// …where `from` is then.
fn rebalance(scope: &mut v8::PinScope<'_, '_>, caller: i32, node: NodeId, from: u32, to: u32, around: Around) -> Option<u32> {
    let arena = &crate::dom::dom(scope).arena;
    let Some(n) = arena.get(node).filter(|n| n.kind == NodeKind::Text) else { return Some(from) };
    if !crate::rendered::collapses_spaces(arena, n.parent) {
        return Some(from);
    }
    let data = &n.data;
    let space = |c: u16| is_space(arena, n.parent, c);
    let (mut i, mut end) = ((from as usize).min(data.len()), (to as usize).min(data.len()));
    while i > 0 && space(data[i - 1]) {
        i -= 1;
    }
    while end < data.len() && space(data[end]) {
        end += 1;
    }
    let apart = |step: isize| {
        // (…nor beside a text that goes on with no space of its own)
        let faces = |n: NodeId| arena.get(n).filter(|d| d.kind == NodeKind::Text).and_then(|d| if step < 0 { d.data.last() } else { d.data.first() }.copied());
        around == Around::Typed && arena.sibling(node, step).and_then(faces).is_none_or(space)
    };
    let mut runs = Vec::new();
    while i < end {
        if !space(data[i]) {
            i += 1;
            continue;
        }
        let a = i;
        while i < end && space(data[i]) {
            i += 1;
        }
        // (…plain spaces next to each other showing as one, but for the two the edit brought together at the place: `foo
        // [bar] baz` shows both as Chrome keeps them)
        let shown = |upto: usize| (a..upto).filter(|&k| around != Around::Joint || data[k] == 0xA0 || k == a || k == from as usize || data[k - 1] == 0xA0).count();
        let count = shown(i);
        // (…at a line feed the text shows too: `white-space: pre-line`)
        let starts = if a == 0 { apart(-1) || line_edge(arena, node, false) != Edge::Content } else { data[a - 1] == 0x0A };
        let ends = if i == data.len() { apart(1) || line_edge(arena, node, true) != Edge::Content } else { data[i] == 0x0A };
        // (…a line feed alone as the source has it, but at a line's edge where the edit was: `foo\nbar`)
        if i - a == 1 && !matches!(data[a], 0x20 | 0xA0) && !starts && !ends {
            continue;
        }
        let units: Vec<u16> = (0..count)
            .map(|k| if count == 1 && !starts && !ends { 0x20 } else if (k == count - 1 && ends) || k % 2 == 0 { 0xA0 } else { 0x20 })
            .collect();
        if units[..] != data[a..i] {
            runs.push((a, i - a, shown(i.min((from as usize).max(a))), units));
        }
    }
    if runs.is_empty() {
        return Some(from);
    }
    let object = crate::dom::node_value(scope, Some(node));
    if crate::dom::factory_threw(scope) {
        return None;
    }
    let mut place = from as usize;
    for (at, length, before, units) in runs.into_iter().rev() {
        if place > at {
            place = if place < at + length { at + before } else { place - length + units.len() };
        }
        let string = v8::String::new_from_two_byte(scope, &units, v8::NewStringType::Normal)?;
        crate::character_data::replace_data(scope, caller, node, object, at, length, string).ok()?;
    }
    Some(place as u32)
}

// The document object `near`'s node document is — what a node the engine makes beside it is in.
pub(crate) fn document_of<'s>(scope: &mut v8::PinScope<'s, '_>, near: NodeId) -> Option<v8::Local<'s, v8::Object>> {
    let handle = crate::dom::dom(scope).arena.get(near).and_then(|n| n.link.handle().map(|h| h as *const crate::node_handle::NodeHandle));
    // SAFETY: the node's handle lives while its node is in the arena, which this reads before anything allocates.
    if let Some(doc) = handle.and_then(|h| unsafe { &*h }.document(scope)) {
        return Some(doc);
    }
    // (…none kept for a node of its realm's own document, whose objects default to it: that document, its root — as
    // which realm's code asks must not decide)
    let arena = &crate::dom::dom(scope).arena;
    let root = arena.shadow_including_root(near);
    let root = arena.get(root).filter(|n| n.kind == NodeKind::Document).map(|_| root)?;
    let doc = crate::dom::node_value(scope, Some(root));
    v8::Local::<v8::Object>::try_from(doc).ok()
}
// A node the engine makes of `data` for a step of `near`, in its node document and of its realm (`maker_of`) — and what
// holds its handle until a tree does.
pub(crate) fn make(scope: &mut v8::PinScope<'_, '_>, cid: i32, near: NodeId, data: NodeData) -> (NodeId, v8::cppgc::Persistent<crate::node_handle::NodeHandle>) {
    let doc = document_of(scope, near);
    let maker = crate::node_handle::maker_of(scope, near).unwrap_or(cid);
    let id = realm(scope, cid).create(data, None);
    (id, crate::node_handle::bare(scope, id, doc, maker))
}
// …an HTML element named `name`, …
pub(crate) fn make_element(scope: &mut v8::PinScope<'_, '_>, cid: i32, near: NodeId, name: &str) -> (NodeId, v8::cppgc::Persistent<crate::node_handle::NodeHandle>) {
    let data = NodeData { local_name: web_atoms::LocalName::from(name), ns: web_atoms::ns!(html), ..NodeData::of_kind(NodeKind::Element, Vec::new()) };
    make(scope, cid, near, data)
}
// …a `<br>`.
pub(crate) fn make_br(scope: &mut v8::PinScope<'_, '_>, cid: i32, near: NodeId) -> (NodeId, v8::cppgc::Persistent<crate::node_handle::NodeHandle>) {
    make_element(scope, cid, near, "br")
}

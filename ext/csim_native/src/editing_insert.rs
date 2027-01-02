// Inserting in an editing host — what typing, Enter and Shift+Enter do, and execCommand's `insertText`,
// `insertLineBreak` and `insertParagraph` — the engine's: the selection's contents deleted first (editing_delete.rs
// `delete`), then at the caret text (`Edit::text`), a line's end (`Edit::line_break`), or the caret's block split in two
// (`Edit::paragraph`); the white space the insertion brings together rebalanced as the line shows it (editing.rs
// `rebalance_space`). Every change of children the engine's change; the bindings finish them as the op returns, run the
// cloning steps of the elements a split copied, and put the caret where it says. As the execCommand draft has it where a
// browser does too, else as Chrome and Firefox do: each place that chooses says whose it is.

use crate::attributes::Changed;
use crate::cloning::BindingsSteps;
use crate::dom::{realm, NodeData, NodeId, NodeKind, RealmArena};
use crate::edit_history::Part;
use crate::editing::{inline_level, selection_host, block_of, has_content, blank, line_edge, edge, make, make_element, rebalance_space, rebalance_typed, within, Edge};
use crate::editing_delete::{block_atom, nearest};
use crate::editing_draft::Draft;
use crate::editing_terms::{Range, Settings};
use crate::mutation::Change;
use crate::node_handle::NodeHandle;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "editInsert", edit_insert);
}

// What an insertion inserts (`editInsert`'s `kind`): text, a line break, a paragraph's break.
pub(crate) const TEXT: u32 = 0;
pub(crate) const LINE_BREAK: u32 = 1;
pub(crate) const PARAGRAPH: u32 = 2;
// …and pasted text: its white space all rebalanced as the line shows it (`a  b` is `a&nbsp; b`, Chrome and Firefox), where
// a script's or a keystroke's stands as it is.
pub(crate) const PASTED_TEXT: u32 = 3;

// __dom.editInsert(anchorNode, anchorOffset, focusNode, focusOffset, kind, text, steps) -> what `editCommand` answers
// (editing_commands.rs), or undefined where nothing is inserted: the insertion in the editing host the selection from the
// anchor to the focus edits (editing.rs `selection_host`: its anchor's, the focus kept to it and out of its non-editable
// islands) at the selection's range — its contents deleted first — of `text` (`TEXT`: its lines, a paragraph's break
// between them; nothing at all where it is empty), a line break (`LINE_BREAK`) or a paragraph's break (any other).
fn edit_insert(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(sc), Some(ec)) = (crate::dom::nid_arg(scope, &args, 0), crate::dom::nid_arg(scope, &args, 2)) else { return };
    let (so, eo) = (args.get(1).uint32_value(scope).unwrap_or(0), args.get(3).uint32_value(scope).unwrap_or(0));
    crate::cloning::begin_clone(scope);
    let kind = args.get(4).uint32_value(scope).unwrap_or(TEXT);
    let text = args.get(5).to_string(scope).map_or_else(Vec::new, |s| {
        let mut units = vec![0u16; s.length()];
        s.write_v2(scope, 0, &mut units, v8::WriteFlags::empty());
        units
    });
    let Ok(steps) = v8::Local::<v8::Array>::try_from(args.get(6)) else { return };
    let caller = crate::dom::realm_id(scope);
    let steps = v8::Local::new(scope, steps);
    let ends = ((sc, so), (ec, eo));
    let ((sc, so), (ec, eo)) = if kind == TEXT && (sc, so) == (ec, eo) {
        let place = typing_place(&crate::dom::dom(scope).arena, (sc, so));
        if let Some(settings) = crate::dom::node_document(scope, sc).and_then(|doc| crate::dom::dom(scope).arena.document_states.editing_mut(doc)) {
            settings.overrides.follow(((sc, so), (sc, so)), place);
        }
        (place, place)
    } else {
        ((sc, so), (ec, eo))
    };
    crate::edit_history::recorded(scope, ends, Part::Typing, |scope| {
        if let Some(made) = insertion(scope, caller, steps, (sc, so), (ec, eo), kind, &text) {
            crate::editing_commands::answer_made(scope, &mut rv, true, None, made);
        }
    });
}

// What an insertion made: the host's realm, where the caret goes (none where a copy's shadow root threw, what it changed
// answered all the same for the bindings to finish before they throw it: `takeCloneException`), the attributes it wrote, the
// changes of children, the elements a split copied, and what holds the nodes it made.
pub(crate) struct Inserted {
    pub(crate) cid: i32,
    pub(crate) caret: Option<(NodeId, u32)>,
    pub(crate) written: Vec<Changed>,
    pub(crate) changes: Vec<Change>,
    pub(crate) copies: BindingsSteps,
    pub(crate) held: Vec<v8::cppgc::Persistent<NodeHandle>>,
}
// The insertion `editInsert` answers, by realm `caller`'s code: none where nothing is inserted.
pub(crate) fn insertion<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    caller: i32,
    steps: v8::Local<'s, v8::Array>,
    anchor: (NodeId, u32),
    focus: (NodeId, u32),
    kind: u32,
    text: &[u16],
) -> Option<Inserted> {
    if matches!(kind, TEXT | PASTED_TEXT) && text.is_empty() {
        return None;
    }
    let arena = &crate::dom::dom(scope).arena;
    let (host, range) = selection_host(arena, anchor, focus)?;
    let mut range = crate::editing_delete::taken(arena, host, range);
    if kind == LINE_BREAK {
        // (…none in a text alone's element, an `<xmp>` or a script: the draft, Firefox; Chrome puts a line feed there)
        if std::iter::successors(Some(range.0.0), |&n| arena.parent_of(n)).take_while(|&n| n != host).any(|n| tag_in(arena, n, &["xmp", "script", "style"])) {
            return None;
        }
        range = into_style(arena, range);
    }
    let ((sc, so), (ec, eo)) = range;
    let collapsed = range.0 == range.1;
    let cid = crate::dom::dom(scope).arena.get(host).map(|n| n.realm)?;
    // (…what its steps ask of the styles, the page's as they are now)
    crate::dom::flush_style(scope, cid).ok()?;
    let (mut changes, mut copies, mut written, mut held) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut edit = Edit { cid, caller, steps, host, changes: &mut changes, copies: &mut copies, written: &mut written, held: &mut held };
    let mut caret = (sc, so);
    let doc = crate::dom::node_document(scope, host)?;
    let mut settings = crate::dom::dom(scope).arena.document_states.editing(doc).cloned().unwrap_or_default();
    let (mut joined, mut joined_apart) = (Vec::new(), false);
    if !collapsed {
        // (…what is typed over a selection in the styles it had: "record current states and values")
        let mut draft = edit.draft(range, &settings);
        let recorded = draft.record_overrides(scope, true);
        (joined, joined_apart) = draft.joined_values(scope, range);
        settings.overrides = recorded;
    }
    let styled = settings.clone();
    let ahead = settings.overrides.ahead_of(range);
    let mut typing = Typing::at(settings, range);
    if !collapsed {
        let took = crate::editing_delete::Took::Step;
        // (…what is typed over a selection in the elements it starts in, as it was: "strip wrappers" false, Chrome, Firefox;
        // and at its start where none is deleted, a non-editable island's edge having left the range empty)
        // (…a link it is typed over a part of holds it: `<a>b[c]</a>`, `x` typed, is `<a>bx</a>`; one it takes whole
        // with more after it goes: Chrome, Firefox)
        let arena = realm(scope, cid);
        let link = link_of(arena, sc);
        typing.linked = link.is_some() && link == link_of(arena, ec);
        let ends_in_feed = arena.get(ec).is_some_and(|n| n.kind == NodeKind::Text && n.data.get(eo as usize..) == Some(&[0x0A]));
        let br = || arena.sibling(ec, 1).filter(|&n| eo == crate::range_contents::node_length(arena, ec) && arena.get(n).is_some_and(|d| d.is_html_named("br")));
        let ended = if ends_in_feed { Some(ec) } else { br() };
        typing.ended = ended.filter(|_| block_of(arena, sc, host) == block_of(arena, ec, host));
        let gone = link.is_some_and(|link| {
            let past = !within(arena, link, ec) || (kind == LINE_BREAK && crate::editing_delete::ends(arena, link, (ec, eo)));
            past && crate::editing_delete::starts(arena, link, (sc, so))
        });
        // (…a line broken over an image and what follows it, in none of the elements round that: `<b>{<img>}</b>`, Chrome,
        // Firefox — nor what is typed over one, or a `<br>`, and on into another block: Chrome, where Firefox types in them)
        let atom = || arena.get(sc)?.children.get(so as usize).and_then(|&c| arena.get(c)).map(|n| crate::caret::caret_atom(arena, n));
        let across = block_of(arena, sc, host) != block_of(arena, ec, host);
        let kept = kind != PARAGRAPH && !((kind == LINE_BREAK || across) && atom() == Some(true));
        let leave = crate::editing_delete::Leave { wrappers: (kept && !gone).then_some(sc), joined_apart, ..Default::default() };
        if let Some(at) = crate::editing_delete::delete(scope, &mut edit, range, took, None, leave)? {
            caret = at;
        } else if matches!(kind, TEXT | PASTED_TEXT) {
            // (…nothing in it, and its start at a line's: in what the line starts with, Chrome, Firefox)
            let arena = realm(scope, cid);
            let next = arena.get(sc).and_then(|n| n.children.get(so as usize)).filter(|_| crate::editing::line_starts_at(arena, (sc, so)));
            caret = next.and_then(|&n| line_start(arena, n)).unwrap_or(caret);
        }
        // (…what is joined to the line in the styles its own block gave it: the draft, Chrome; Firefox leaves it the block's)
        if !joined.is_empty() {
            let mut draft = edit.draft((caret, caret), &styled);
            draft.restore_joined(scope, joined)?;
            caret = draft.range().0;
        }
    }
    let typed = matches!(kind, TEXT | PASTED_TEXT);
    if typed && text.first().is_some_and(|&u| u != 0x0A && u != 0x0D) {
        // (…a `<br>` it is typed after, not one it is typed before, which Firefox and the draft leave)
        let arena = realm(scope, cid);
        let before = before_line_end(arena, caret);
        if let Some(br) = Some(before).filter(|&before| before != caret).and_then(|before| island_line_end(arena, before)) {
            edit.remove(scope, br)?;
            caret = before;
        }
    }
    if let Some(ahead) = ahead.filter(|_| typed) {
        caret = match out_of_edges(realm(scope, cid), caret, |n| n == ahead) {
            // (…the link gone where it holds the line open alone)
            Some(_) if !has_content(realm(scope, cid), ahead) => {
                let arena = realm(scope, cid);
                let place = (arena.parent_of(ahead)?, arena.child_index(ahead) as u32);
                edit.remove(scope, ahead)?;
                place
            }
            Some(out) => out,
            None => edit.split_link(scope, caret, ahead)?,
        };
    }
    let linked = typing.linked && typed;
    if typed && !linked {
        caret = edit.leave_link(scope, caret)?;
    }
    // (…a line break at a link's edge in it, as Firefox and the draft have it, where Chrome puts it beside it)
    let arena = realm(scope, cid);
    let edge_of = link_of(arena, caret.0).filter(|_| kind == LINE_BREAK && out_of_link(arena, caret).is_some());
    let place = if linked || edge_of.is_some() { beside_text(arena, caret) } else { insertion_point(arena, caret) };
    let caret = crate::editing::collapse_space(scope, caller, place, !collapsed)?;
    let caret = match kind {
        TEXT => edit.lines(scope, caret, text, false, &mut typing),
        PASTED_TEXT => edit.lines(scope, caret, text, true, &mut typing),
        LINE_BREAK => edit.line_break(scope, caret, true),
        _ => edit.paragraph(scope, caret, typing.separator, collapsed),
    };
    if caret.is_none() && crate::dom::dom(scope).clone_exception.is_none() {
        return None;
    }
    // (…the overrides nothing was typed in, those of where the caret goes: "preserves overrides")
    let mut left = caret.and_then(|at| Some(typing.settings?.overrides.at(at))).unwrap_or_default();
    // (…and what is typed next in the part of a link Enter began a block with, before it: Chrome; Firefox types in it)
    let arena = realm(scope, cid);
    if let Some(at) = caret.filter(|&at| kind == PARAGRAPH && out_of_link(arena, at).is_some()) {
        left.of((at, at)).ahead = link_of(arena, at.0);
    }
    // (…nor is what is typed after the line break in the link: both)
    if let Some((at, link)) = caret.zip(edge_of).filter(|&(at, link)| within(arena, link, at.0)) {
        left.of((at, at)).ahead = Some(link);
    }
    crate::dom::dom(scope).arena.document_states.set_overrides(doc, left);
    Some(Inserted { cid, caret, written, changes, copies, held })
}
// The range `start` to `end` from in the text it starts with, past the edges of the inline elements that style it — no link,
// nor a `<span>` with no style — where more of its line follows it: a line broken over a whole `<b>` is broken in it (the
// draft, Chrome; Firefox leaves nothing of it).
fn into_style(arena: &RealmArena, (start, end): Range) -> Range {
    let styles = |n: NodeId| arena.get(n).is_some_and(|d| !d.is_html_named("span") || d.plain_attr("style").is_some());
    let first = arena.get(start.0).filter(|n| n.kind == NodeKind::Element).and_then(|n| n.children.get(start.1 as usize).copied());
    let into = |&n: &NodeId| side_child(arena, n, true).filter(|_| inline_level(arena, n) == Some(true) && holds_caret(arena, n) && styles(n));
    let text = std::iter::successors(first, into).last().filter(|&n| Some(n) != first && arena.get(n).is_some_and(|d| d.kind == NodeKind::Text));
    match text {
        Some(text) if start != end && !first.is_some_and(|first| within(arena, first, end.0)) && crate::editing::line_space(arena, end, true).1 == Edge::Content => ((text, 0), end),
        _ => (start, end),
    }
}
// What an insertion takes of the document's settings: the name of the block a paragraph's break makes; and the overrides of
// the selection it is at (editing_terms.rs `Overrides`), with what else the commands go by, until text is typed for them
// to style.
struct Typing {
    separator: &'static str,
    settings: Option<Settings>,
    // Whether a link the selection was in holds what is typed over it, at its edge too, until text is typed.
    linked: bool,
    // The `<br>` that ended the line the selection took the end of, or the text it ended in whose last line feed did, which
    // what is typed over it leaves: `<p>[ab]<br></p>`,
    // `q` typed, is `<p>q<br></p>` (Chrome, Firefox).
    ended: Option<NodeId>,
}
impl Typing {
    fn at(settings: Settings, range: Range) -> Typing {
        Typing {
            separator: settings.separator(),
            settings: Some(settings).filter(|s| s.overrides.any_of(range)),
            linked: false,
            ended: None,
        }
    }
}

// Where what is inserted at a place goes: outside a link the place is at the edge of (`<a>link</a>`, typed at its end,
// is `<a>link</a>x`); at the end of the text before it, or the start of the text after it, where there is one; and
// before a `<br>` that ends its block's last line — no line follows it — rather than after it (`ab<br>`, typed at its
// end, is `abx<br>`).
fn insertion_point(arena: &RealmArena, place: (NodeId, u32)) -> (NodeId, u32) {
    beside_text(arena, out_of_link(arena, place).unwrap_or(place))
}
// …but for the link: the place in it.
fn beside_text(arena: &RealmArena, (node, offset): (NodeId, u32)) -> (NodeId, u32) {
    let (node, k) = before_line_end(arena, (node, offset));
    let Some(n) = arena.get(node).filter(|n| n.kind == NodeKind::Element) else { return (node, k) };
    let k = k as usize;
    let text = |c: Option<NodeId>| c.filter(|&c| arena.get(c).is_some_and(|d| d.kind == NodeKind::Text));
    let before = k.checked_sub(1).and_then(|i| n.children.get(i).copied());
    if let Some(t) = text(before) {
        return (t, arena.get(t).map_or(0, |d| d.data.len() as u32));
    }
    if let Some(t) = text(n.children.get(k).copied()) {
        return (t, 0);
    }
    (node, k as u32)
}
// The place before the `<br>` that ends its block's last line, for the one after it — in an empty text there too.
pub(crate) fn before_line_end(arena: &RealmArena, (node, offset): (NodeId, u32)) -> (NodeId, u32) {
    if let Some(parent) = arena.get(node).filter(|n| n.kind == NodeKind::Text && n.data.is_empty()).and_then(|n| n.parent) {
        let after = (parent, arena.child_index(node) as u32);
        return Some(before_line_end(arena, after)).filter(|&before| before != after).unwrap_or((node, offset));
    }
    let Some(n) = arena.get(node).filter(|n| n.kind == NodeKind::Element) else { return (node, offset) };
    let k = (offset as usize).min(n.children.len());
    // (…an empty inline element with an edge of its own, a line: Firefox, the draft)
    let edged = |b: NodeId| arena.sibling(b, 1).is_some_and(|n| inline_level(arena, n) == Some(true) && crate::rendered::has_edges(arena, n));
    let ends = |&b: &NodeId| arena.get(b).is_some_and(|d| d.is_html_named("br")) && line_edge(arena, b, true) == Edge::Block && !edged(b);
    (node, (k - k.checked_sub(1).and_then(|i| n.children.get(i)).is_some_and(ends) as usize) as u32)
}
// The `<br>` right after a place, past the end of the inline elements it is in.
pub(crate) fn br_after(arena: &RealmArena, place: (NodeId, u32)) -> Option<NodeId> {
    node_after(arena, place).filter(|&n| arena.get(n).is_some_and(|d| d.is_html_named("br")))
}
// …and the empty text there, which would be a line of its own once a block goes in before it.
pub(crate) fn empty_text_after(arena: &RealmArena, place: (NodeId, u32)) -> Option<NodeId> {
    node_after(arena, place).filter(|&n| arena.get(n).is_some_and(|d| d.kind == NodeKind::Text && d.data.is_empty()))
}
fn node_after(arena: &RealmArena, (node, offset): (NodeId, u32)) -> Option<NodeId> {
    let (mut at, mut offset) = (node, offset as usize);
    loop {
        let n = arena.get(at)?;
        let length = if n.kind == NodeKind::Text { n.data.len() } else { n.children.len() };
        if offset < length {
            return n.children.get(offset).copied();
        }
        if n.kind != NodeKind::Text && inline_level(arena, at) != Some(true) {
            return None;
        }
        (at, offset) = (n.parent?, arena.child_index(at) + 1);
    }
}
// Whether what is before the node `id` on its line, past white space, is a non-editable island.
fn after_island(arena: &RealmArena, id: NodeId) -> bool {
    let last = |n: NodeId| crate::editing_delete::nearest(arena, n, u32::MAX, false);
    let inline = |&n: &NodeId| inline_level(arena, n) == Some(true) && arena.editing_host(n) != Some(n);
    let mut at = id;
    let before = loop {
        let Some(parent) = arena.parent_of(at) else { return false };
        match crate::editing_delete::nearest(arena, parent, arena.child_index(at) as u32, false) {
            Some(n) => break n,
            None if inline(&parent) => at = parent,
            None => return false,
        }
    };
    let island = |n: NodeId| arena.is_element(n) && arena.editing_host(n).is_none() && inline_level(arena, n) == Some(true);
    std::iter::successors(Some(before), |&n| last(n).filter(|_| inline(&n) && !island(n))).any(island)
}
// The `<br>` at a place that ends its block's last line after a non-editable island, which what goes there takes the place
// of: `<span contenteditable=false>x</span><br>`, typed after, is `<span contenteditable=false>x</span>q` (Chrome, Firefox).
pub(crate) fn island_line_end(arena: &RealmArena, (node, offset): (NodeId, u32)) -> Option<NodeId> {
    let br = *arena.get(node).filter(|n| n.kind == NodeKind::Element)?.children.get(offset as usize)?;
    let ends = arena.get(br).is_some_and(|n| n.is_html_named("br")) && line_edge(arena, br, true) == Edge::Block;
    (ends && after_island(arena, br)).then_some(br)
}
// The start of the text a line begins with, `next` its first node, in the inline elements that hold it: where a line break
// before it leaves the caret — `a[]<b>c</b>` is `a<br><b>[]c</b>` (Chrome, Firefox).
pub(crate) fn line_start(arena: &RealmArena, next: NodeId) -> Option<(NodeId, u32)> {
    let within = |&n: &NodeId| side_child(arena, n, true).filter(|_| inline_level(arena, n) == Some(true) && holds_caret(arena, n));
    let first = std::iter::successors(Some(next), within).last()?;
    arena.get(first).filter(|n| n.kind == NodeKind::Text).map(|_| (first, 0))
}
// Where a user's typing at the caret `place` goes: into the end of what is before it —
// `<b>x</b>`, typed after, is `<b>xT</b>`, and `<p>x</p>` `<p>xT</p>`, Chrome and Firefox — where a script's `insertText` at
// that point, whose place the Editing draft says, stays (editing/run/inserttext) — and so does one between a block and an
// atom laid out as one, on the atom's own line: `<p>x</p>T<img style="display:block">`, both.
pub(crate) fn typing_place(arena: &RealmArena, place: (NodeId, u32)) -> (NodeId, u32) {
    let Some(n) = arena.get(place.0).filter(|n| n.kind == NodeKind::Element) else { return place };
    let side = |forward: bool| nearest(arena, place.0, place.1, forward);
    if side(true).is_some_and(|n| block_atom(arena, n)) && side(false).is_some_and(|n| inline_level(arena, n) == Some(false)) {
        return place;
    }
    let before = &n.children[..(place.1 as usize).min(n.children.len())];
    shown_end(arena, before).unwrap_or(place)
}
// The end of what typing after `nodes` goes into: their last that shows anything, past what shows nothing (a style, a script,
// a `display: none`, `visibility: hidden` or `hidden` element, an empty one, a comment: `<b>x</b><style>…</style>`, typed after, is `<b>xT</b>`,
// Chrome; a `<br>` is a line's end, no nothing) — none where that one holds no caret at its end.
pub(crate) fn shown_end(arena: &RealmArena, nodes: &[NodeId]) -> Option<(NodeId, u32)> {
    let last = nodes.iter().rev().copied().find(|&c| !shows_nothing(arena, c))?;
    typing_end(arena, last)
}
fn shows_nothing(arena: &RealmArena, id: NodeId) -> bool {
    let Some(d) = arena.get(id) else { return true };
    match d.kind {
        NodeKind::Comment | NodeKind::ProcessingInstruction => true,
        NodeKind::Text => d.data.is_empty(),
        NodeKind::Element => {
            ["script", "style", "template", "title", "meta", "link", "base", "noscript"].iter().any(|t| (*d.local_name).eq_ignore_ascii_case(t))
                || (crate::geometry::box_style(arena, id).is_some() && !crate::rendered::has_own_box(arena, id))
                || d.plain_attr("hidden").is_some_and(|v| !v.eq_ignore_ascii_case("until-found"))
                || crate::rendered::hides_by_visibility(arena, id, false)
                || (!d.is_html_named("br") && !crate::editing::has_content(arena, id))
        }
        _ => false,
    }
}
// Whether `id` can hold a caret typed text goes in at its end — an element of the host's that shows inline or block
// content of its own: editable (no island), rendered (no `display: none`), not raw text (a script, a style, a textarea's or a
// title's text is no line), not replaced or void (a `<br>`, an image, a control, a frame), not a table or one of its parts,
// whose content no caret after it reaches, not a link, whose edge `out_of_link` keeps a caret out of, not a template. The
// execCommand draft's own rules have it so in part: "editable", and its "visible" (no `display: none`, none of a collapsed
// whitespace's or line break's) for what the caret may be beside.
const NO_CARET_INSIDE: [&str; 26] = [
    "script", "style", "xmp", "textarea", "title", "noscript", "noframes", "noembed", "iframe", "plaintext", "template", "select",
    "option", "optgroup", "datalist", "button", "img", "input", "video", "audio", "canvas", "object", "embed", "svg", "math", "a",
];
pub(crate) fn holds_caret(arena: &RealmArena, id: NodeId) -> bool {
    let Some(d) = arena.get(id).filter(|d| d.kind == NodeKind::Element) else { return false };
    !crate::caret::caret_void(arena, d)
        && !NO_CARET_INSIDE.iter().any(|t| (*d.local_name).eq_ignore_ascii_case(t))
        && !crate::editing::table_part(arena, id)
        && arena.editing_host(id).is_some()
        && !crate::rendered::is_atomic_inline(arena, id)
        && (crate::geometry::box_style(arena, id).is_none() || crate::rendered::has_own_box(arena, id))
}
// The end of the last text that shows down the end of `id` — through what holds a caret, each one's last child — where
// there is one: none where that ends in anything else (`<b>x<br></b>`, an empty `<b>`, a `<b>` ending in a non-editable
// island), whose end the caret stays outside of (Chrome, Firefox).
pub(crate) fn typing_end(arena: &RealmArena, id: NodeId) -> Option<(NodeId, u32)> {
    let mut at = id;
    loop {
        let n = arena.get(at)?;
        if n.kind == NodeKind::Text {
            let shows = arena.parent_of(at).is_some_and(|p| at == id || holds_caret(arena, p));
            return (shows && !n.data.is_empty()).then_some((at, n.data.len() as u32));
        }
        // (…a `<br>` ending its block's line: before it, as `insertion_point` takes a place there: `<b>a<br></b>`, typed
        // after, is `<b>aT<br></b>`, Chrome)
        if n.is_html_named("br") && at != id && line_edge(arena, at, true) == Edge::Block {
            return Some((arena.parent_of(at)?, arena.child_index(at) as u32));
        }
        if !holds_caret(arena, at) {
            return None;
        }
        let kids = &n.children;
        at = *kids.iter().rev().find(|&&c| !shows_nothing(arena, c))?;
    }
}
// The first (`first`) or the last child of a node, past the empty texts there.
fn side_child(arena: &RealmArena, node: NodeId, first: bool) -> Option<NodeId> {
    let children = &arena.get(node)?.children;
    let shows = |n: &&NodeId| arena.get(**n).is_some_and(|d| d.kind != NodeKind::Text || !d.data.is_empty());
    if first { children.iter().find(shows).or(children.first()) } else { children.iter().rfind(shows).or(children.last()) }.copied()
}
// The innermost element on one side of `block` — its first (`first`) or last children's — none a non-editable island or an
// atom.
fn innermost(arena: &RealmArena, block: NodeId, first: bool) -> NodeId {
    let into = |c: NodeId| {
        arena.get(c).is_some_and(|d| d.kind == NodeKind::Element && !crate::caret::caret_void(arena, d))
            && arena.editing_host(c).is_some()
            && !crate::rendered::is_atomic_inline(arena, c)
    };
    let mut at = block;
    while let Some(c) = side_child(arena, at, first).filter(|&c| into(c)) {
        at = c;
    }
    at
}
// The innermost block that `block` starts with, itself where that is none — by its name, a copy just made having no style
// yet.
fn first_block(arena: &RealmArena, block: NodeId) -> NodeId {
    let into = |&n: &NodeId| side_child(arena, n, true).filter(|&c| named_block(arena, c) && !arena.get(c).is_some_and(|d| crate::caret::caret_void(arena, d)));
    std::iter::successors(Some(block), into).last().unwrap_or(block)
}
// The link `node` is in, in its host.
pub(crate) fn link_of(arena: &RealmArena, node: NodeId) -> Option<NodeId> {
    let root = arena.editing_host(if arena.is_element(node) { node } else { arena.parent_of(node)? })?;
    let is_link = |n: NodeId| arena.get(n).is_some_and(|d| d.is_html_named("a") && d.plain_attr("href").is_some());
    std::iter::successors(Some(node), |&n| arena.parent_of(n)).take_while(|&n| n != root).find(|&n| is_link(n))
}
// The place outside the link `(node, offset)` is at the start or the end of — the inline elements between ending or
// starting there too — before the link or after it; none where it is at no link's edge.
pub(crate) fn out_of_link(arena: &RealmArena, place: (NodeId, u32)) -> Option<(NodeId, u32)> {
    out_of_edges(arena, place, |n| arena.get(n).is_some_and(|d| d.is_html_named("a") && d.plain_attr("href").is_some()))
}
// …outside the outermost inline element that `leaves` holds of among those it is at the start or the end of.
pub(crate) fn out_of_edges(arena: &RealmArena, (node, offset): (NodeId, u32), leaves: impl Fn(NodeId) -> bool) -> Option<(NodeId, u32)> {
    let n = arena.get(node)?;
    let length = if n.kind == NodeKind::Text { n.data.len() } else { n.children.len() };
    let end = offset as usize == length;
    if length == 0 {
        // (…in what the text typed over left empty, in it: `<a>[foo]</a>`; in an empty text beside anything else, there)
        let parent = n.parent.filter(|&p| n.kind == NodeKind::Text && arena.get(p).is_some_and(|p| p.children.len() > 1))?;
        let k = arena.child_index(node);
        return out_of_edges(arena, (parent, (k + usize::from(k > 0)) as u32), leaves);
    }
    if !end && offset != 0 {
        return None;
    }
    let (mut at, mut out) = (node, None);
    while let Some(parent) = arena.parent_of(at).filter(|&p| arena.editing_host(at) != Some(at) && arena.is_element(p)) {
        if arena.is_element(at) && (inline_level(arena, at) != Some(true) || crate::rendered::is_atomic_inline(arena, at)) {
            break;
        }
        if arena.is_element(at) && leaves(at) {
            out = Some((parent, arena.child_index(at) as u32 + u32::from(end)));
        }
        if side_child(arena, parent, !end) != Some(at) {
            break;
        }
        at = parent;
    }
    out
}
// Whether `id` is a `<br>` holding an empty line open — nothing on its line before it, the block's end after it — which
// the line's first text takes the place of (`<p><b><br></b></p>`, typed into, is `<p><b>x</b></p>`; `abcd<br><br>`,
// typed into its last line, `abcd<br>x`).
fn placeholder(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| n.is_html_named("br")) && line_edge(arena, id, true) == Edge::Block && line_edge(arena, id, false) != Edge::Content
}
// …and whether the line feed at `at` in a text that keeps it is one: alone on its line, the block's last.
fn holding_feed(arena: &RealmArena, text: NodeId, at: usize) -> bool {
    arena.get(text).is_some_and(|n| n.data[at..] == [0x0A] && !crate::rendered::collapses_white_space(arena, n.parent))
        && line_edge(arena, text, true) == Edge::Block
        && crate::editing::line_starts_at(arena, (text, at as u32))
}
// The elements that hold a phrase, no paragraph: a host that is one has its lines broken, whatever its `display` (Chrome,
// Firefox — where the two part, in an `<ins>`, a `<del>`, a `<slot>` or an obsolete `<font>` or `<tt>`, a host laid out as a
// block has paragraphs, as the Editing draft has them).
const PHRASES: [&str; 27] = [
    "a", "abbr", "b", "bdi", "bdo", "cite", "code", "data", "dfn", "em", "i", "kbd", "label", "mark", "output", "q", "ruby", "s", "samp",
    "small", "span", "strong", "sub", "sup", "time", "u", "var",
];
// The blocks that hold paragraphs rather than text of their own, a line of which is broken into paragraphs in them (the draft,
// for what is no "single-line container", where Chrome breaks the block in two and Firefox puts a `<br>` in it) — in a `<div>`
// too: the draft breaks that in two, which both engines leave whole, so its paragraphs go in the block there as well.
const HOLDS_PARAGRAPHS: [&str; 17] = [
    "article", "aside", "blockquote", "center", "details", "dialog", "fieldset", "figcaption", "figure", "footer", "header", "hgroup", "main",
    "nav", "search", "section", "summary",
];
// Whether `id` is a block by its name.
fn named_block(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| n.is_html() && crate::rendered::is_block_tag(&n.local_name))
}
// The name of the block that follows `id` where it is broken with nothing after the caret: a paragraph after a heading, a
// term's description after it, the next term after that — none where it is one more of the same.
fn successor(arena: &RealmArena, id: NodeId, separator: &'static str) -> Option<&'static str> {
    if tag_in(arena, id, &["h1", "h2", "h3", "h4", "h5", "h6"]) {
        Some(separator)
    } else if tag_in(arena, id, &["dt"]) {
        Some("dd")
    } else {
        tag_in(arena, id, &["dd"]).then_some("dt")
    }
}

// One edit's state — an insertion's, or an editing command's (editing_commands.rs): the host's realm, the realm whose code
// edits, the bindings' steps of a change of children, and the host; the changes of children it makes, the elements it
// copies, the attributes it writes, for the bindings to finish as they do the changes, and what holds the nodes it makes
// until a tree does.
pub(crate) struct Edit<'s, 'a> {
    pub(crate) cid: i32,
    pub(crate) caller: i32,
    pub(crate) steps: v8::Local<'s, v8::Array>,
    pub(crate) host: NodeId,
    pub(crate) changes: &'a mut Vec<Change>,
    pub(crate) copies: &'a mut BindingsSteps,
    pub(crate) written: &'a mut Vec<Changed>,
    pub(crate) held: &'a mut Vec<v8::cppgc::Persistent<NodeHandle>>,
}

// What a paragraph's break goes before, the caret in it: WPT insertparagraph-in-non-splittable-element, Chrome and Firefox.
const NOT_SPLIT: [&str; 16] =
    ["br", "iframe", "meter", "progress", "select", "optgroup", "option", "object", "video", "audio", "table", "colgroup", "tbody", "thead", "tfoot", "tr"];

impl<'s> Edit<'s, '_> {
    // A command's steps on the range `range`, as part of this edit.
    fn draft(&mut self, range: Range, settings: &Settings) -> Draft<'s, '_> {
        Draft::new(Edit { changes: &mut *self.changes, copies: &mut *self.copies, written: &mut *self.written, held: &mut *self.held, ..*self }, range, settings)
    }
    pub(crate) fn insert(&mut self, scope: &mut v8::PinScope<'_, '_>, parent: NodeId, nodes: &[NodeId], before: Option<NodeId>) -> Option<()> {
        self.changes.push(crate::mutation::insert(scope, self.cid, self.caller, parent, nodes, before, self.steps)?);
        Some(())
    }
    pub(crate) fn remove(&mut self, scope: &mut v8::PinScope<'_, '_>, node: NodeId) -> Option<()> {
        self.changes.push(crate::mutation::remove(scope, self.cid, self.caller, node, self.steps)?);
        Some(())
    }
    // The contents of a range deleted: whether there was anything to delete.
    pub(crate) fn delete_contents(&mut self, scope: &mut v8::PinScope<'_, '_>, ((sc, so), (ec, eo)): Range) -> Option<bool> {
        let steps = v8::Local::new(scope, self.steps);
        let (made, any) = crate::range_contents::delete(scope, self.cid, self.caller, steps, sc, so, ec, eo)?;
        self.changes.extend(made);
        Some(any)
    }
    // `count` units of a text from `at` replaced by `data` (DOM "replace data").
    pub(crate) fn replace_data(&mut self, scope: &mut v8::PinScope<'_, '_>, text: NodeId, at: usize, count: usize, data: &[u16]) -> Option<()> {
        let object = crate::dom::node_value(scope, Some(text));
        if crate::dom::factory_threw(scope) {
            return None;
        }
        let data = v8::String::new_from_two_byte(scope, data, v8::NewStringType::Normal)?;
        crate::character_data::replace_data(scope, self.caller, text, object, at, count, data).ok()
    }
    // `nodes` out of where they are, into `parent` at its end — or before `before`.
    pub(crate) fn move_into(&mut self, scope: &mut v8::PinScope<'_, '_>, parent: NodeId, nodes: &[NodeId]) -> Option<()> {
        self.move_before(scope, parent, nodes, None)
    }
    pub(crate) fn move_before(&mut self, scope: &mut v8::PinScope<'_, '_>, parent: NodeId, nodes: &[NodeId], before: Option<NodeId>) -> Option<()> {
        for &n in nodes {
            if realm(scope, self.cid).parent_of(n).is_some() {
                self.remove(scope, n)?;
            }
        }
        if !nodes.is_empty() {
            self.insert(scope, parent, nodes, before)?;
        }
        Some(())
    }
    // The attribute under `key` of `node` set, or removed.
    pub(crate) fn set_attribute(&mut self, scope: &mut v8::PinScope<'_, '_>, node: NodeId, key: &str, value: Option<&[u16]>) {
        self.written.extend(crate::attributes::write(scope, self.cid, self.caller, node, key, value, None));
    }
    // The property `name` of an element's inline style set, or — none — removed; the `style` attribute that leaves empty
    // gone. (…its removal the Editing draft's: "if the style attribute … is empty, remove it")
    pub(crate) fn set_style(&mut self, scope: &mut v8::PinScope<'_, '_>, node: NodeId, name: &str, value: Option<&str>) {
        let Some(text) = crate::dom::write_inline_style(scope, self.cid, node, name, value) else { return };
        let units: Vec<u16> = text.encode_utf16().collect();
        self.set_attribute(scope, node, "style", (!units.is_empty()).then_some(&units));
    }
    pub(crate) fn element(&mut self, scope: &mut v8::PinScope<'_, '_>, near: NodeId, name: &str) -> NodeId {
        let (id, held) = make_element(scope, self.cid, near, name);
        self.held.push(held);
        id
    }
    // A copy of `src` alone, its cloning steps the bindings' to run where it has them.
    pub(crate) fn copy(&mut self, scope: &mut v8::PinScope<'_, '_>, src: NodeId) -> Option<NodeId> {
        let doc = crate::editing::document_of(scope, src);
        let maker = crate::node_handle::maker_of(scope, src).unwrap_or(self.cid);
        crate::cloning::clone_into(scope, self.cid, maker, src, None, crate::cloning::Depth::Alone, doc, self.held, self.copies)
    }
    // …for the second part of a split `src`, which keeps its `id` (the Editing draft, Firefox; Chrome copies it).
    fn copy_after(&mut self, scope: &mut v8::PinScope<'_, '_>, src: NodeId) -> Option<NodeId> {
        let copy = self.copy(scope, src)?;
        crate::attributes::write(scope, self.cid, self.caller, copy, "id", None, None);
        Some(copy)
    }

    // The place text typed at the caret goes at where that is at the edge of a link: beside it, in copies of the elements in
    // the link that hold the caret, which style what is typed all the same (`<a><b>foo[]</b></a>`, typed at, is
    // `<a><b>foo</b></a><b>x</b>`: Firefox, and Chrome once two blocks are joined there).
    fn leave_link(&mut self, scope: &mut v8::PinScope<'_, '_>, caret: (NodeId, u32)) -> Option<(NodeId, u32)> {
        let arena = realm(scope, self.cid);
        let Some(((parent, index), link)) = out_of_link(arena, caret).zip(link_of(arena, caret.0)) else { return Some(caret) };
        let before = arena.get(parent)?.children.get(index as usize).copied();
        let holders: Vec<NodeId> = std::iter::successors(Some(caret.0), |&n| arena.parent_of(n)).take_while(|&n| n != link).filter(|&n| arena.is_element(n)).collect();
        let mut place = (parent, index);
        let mut outer = None;
        for holder in holders {
            let copy = self.copy_after(scope, holder)?;
            match outer {
                Some(inner) => self.insert(scope, copy, &[inner], None)?,
                None => place = (copy, 0),
            }
            outer = Some(copy);
        }
        if let Some(outer) = outer {
            self.insert(scope, parent, &[outer], before)?;
        }
        Some(place)
    }
    // `link` split at the caret in it, which a line break it starts or ends with is before: the place between the two, the
    // second gone where that holds its last line open alone.
    fn split_link(&mut self, scope: &mut v8::PinScope<'_, '_>, caret: (NodeId, u32), link: NodeId) -> Option<(NodeId, u32)> {
        let holder = realm(scope, self.cid).parent_of(link).filter(|_| within(realm(scope, self.cid), link, caret.0));
        let Some(holder) = holder else { return Some(caret) };
        let (parent, before) = self.split_at(scope, caret)?;
        let (rest, before) = self.split_inlines(scope, parent, before, holder)?;
        if let Some(rest) = rest.filter(|&rest| has_content(realm(scope, self.cid), rest)) {
            self.insert(scope, holder, &[rest], before)?;
        }
        Some((holder, realm(scope, self.cid).child_index(link) as u32 + 1))
    }

    // Text of lines: each line at the caret, a paragraph's break between them (CR LF, CR or LF — Enter's); where one
    // inserts nothing the next goes where the caret was. Where the caret goes, none where nothing went in or a copy's
    // shadow root threw.
    fn lines(&mut self, scope: &mut v8::PinScope<'_, '_>, mut caret: (NodeId, u32), text: &[u16], pasted: bool, typing: &mut Typing) -> Option<(NodeId, u32)> {
        let mut inserted = false;
        let mut rest = text;
        loop {
            let end = rest.iter().position(|&u| u == 0x0d || u == 0x0a).unwrap_or(rest.len());
            if end > 0 {
                let place = if std::mem::take(&mut typing.linked) { beside_text(realm(scope, self.cid), caret) } else { insertion_point(realm(scope, self.cid), caret) };
                if let Some(at) = self.text(scope, place, &rest[..end], pasted, typing.ended) {
                    (caret, inserted) = (at, true);
                    if let Some(settings) = typing.settings.take() {
                        caret = self.styled(scope, ((at.0, at.1 - end as u32), at), &settings)?;
                    }
                }
            }
            if end == rest.len() || crate::dom::dom(scope).clone_exception.is_some() || crate::dom::factory_threw(scope) {
                break;
            }
            let crlf = rest[end] == 0x0d && rest.get(end + 1) == Some(&0x0a);
            rest = &rest[end + if crlf { 2 } else { 1 }..];
            if let Some(at) = self.host_break(scope, caret, typing.separator) {
                (caret, inserted) = (at, true);
            }
            if crate::dom::dom(scope).clone_exception.is_some() || crate::dom::factory_threw(scope) {
                break;
            }
        }
        inserted.then_some(caret)
    }

    // The text `typed` given the styles its place had overrides for: where the caret goes, after it.
    fn styled(&mut self, scope: &mut v8::PinScope<'_, '_>, typed: Range, settings: &Settings) -> Option<(NodeId, u32)> {
        let mut draft = self.draft(typed, settings);
        draft.restore_overrides(scope, &settings.overrides)?;
        draft.free_line_end(scope)?;
        Some(draft.range().1)
    }

    // A line's end in the host: a paragraph's break — but in a `plaintext-only` host, which holds no block of its own, a
    // line break (editing/plaintext-only's tests).
    fn host_break(&mut self, scope: &mut v8::PinScope<'_, '_>, caret: (NodeId, u32), separator: &'static str) -> Option<(NodeId, u32)> {
        let arena = realm(scope, self.cid);
        let plaintext = crate::editing_delete::in_plaintext(arena, self.host);
        let place = insertion_point(arena, caret);
        if plaintext { self.line_break(scope, place, true) } else { self.paragraph(scope, caret, separator, true) }
    }

    // `text` at a place `insertion_point` gave: into the text there, or a text of its own — taking the place of a
    // placeholder `<br>` or line feed, but `ended` — and the white space at either edge of it rebalanced (what it holds as it is:
    // Chrome). Where the caret goes: after it.
    fn text(&mut self, scope: &mut v8::PinScope<'_, '_>, (node, offset): (NodeId, u32), text: &[u16], whole: bool, ended: Option<NodeId>) -> Option<(NodeId, u32)> {
        let arena = realm(scope, self.cid);
        let (target, at) = if arena.get(node)?.kind == NodeKind::Text {
            let taken = (Some(node) != ended && holding_feed(arena, node, offset as usize)) as usize;
            let br = arena.sibling(node, 1).filter(|&b| offset as usize == arena.get(node).map_or(0, |n| n.data.len()) && Some(b) != ended && placeholder(arena, b));
            if let Some(br) = br {
                self.remove(scope, br)?;
            }
            self.replace_data(scope, node, offset as usize, taken, text)?;
            (node, offset)
        } else {
            let before = arena.get(node)?.children.get(offset as usize).copied();
            let (placeholder, next) = match before.filter(|&b| Some(b) != ended && placeholder(arena, b)) {
                Some(br) => (Some(br), arena.sibling(br, 1)),
                None => (None, before),
            };
            let (made, held) = make(scope, self.cid, node, NodeData::of_kind(NodeKind::Text, text.to_vec()));
            self.held.push(held);
            if let Some(br) = placeholder {
                self.remove(scope, br)?;
            }
            self.insert(scope, node, &[made], next)?;
            (made, 0)
        };
        let end = at + text.len() as u32;
        if whole {
            rebalance_typed(scope, self.caller, target, at, end)?;
        } else {
            rebalance_typed(scope, self.caller, target, at, at)?;
            rebalance_typed(scope, self.caller, target, end, end)?;
        }
        Some((target, end))
    }

    // A line's end at the caret — a line feed where the page has the white space there keep them, else a `<br>` (Chrome;
    // Firefox a `<br>` in a block that is not the host, but in a `plaintext-only` one) — with a `<br>` after it where it
    // ends its block, which the line it starts is; and the white space starting the line after it rebalanced (that ending
    // the line before it collapses as it is: Chrome). Where the caret goes: after it, at the start of the text that
    // follows it, in the elements that hold that (`into`) or before them — out of those the break ends:
    // `<b>x[]</b>c` is `<b>x<br></b>[]c` (Chrome, Firefox).
    fn line_break(&mut self, scope: &mut v8::PinScope<'_, '_>, caret: (NodeId, u32), into: bool) -> Option<(NodeId, u32)> {
        let place = beside_text(realm(scope, self.cid), caret);
        let said = crate::rendered::with_engine_in(scope, self.cid, |engine, arena, _| engine.page_white_space(arena, place.0)).flatten();
        if said.is_some_and(|ws| !matches!(ws, "normal" | "nowrap")) {
            let (text, end) = self.text(scope, place, &[0x0A], false, None)?;
            let arena = realm(scope, self.cid);
            if end as usize == arena.get(text)?.data.len() && line_edge(arena, text, true) == Edge::Block {
                let parent = arena.parent_of(text)?;
                let after = arena.sibling(text, 1);
                let br = self.element(scope, parent, "br");
                self.insert(scope, parent, &[br], after)?;
                return Some((parent, realm(scope, self.cid).child_index(br) as u32));
            }
            return Some((text, end));
        }
        // (…the text a deletion left empty for what is typed there gone: a break goes in none)
        let arena = realm(scope, self.cid);
        let emptied = arena.get(place.0).is_some_and(|n| n.kind == NodeKind::Text && n.data.is_empty());
        let (parent, before) = if emptied {
            let beside = (arena.parent_of(place.0)?, arena.sibling(place.0, 1));
            self.remove(scope, place.0)?;
            beside
        } else {
            self.split_at(scope, place)?
        };
        let br = self.element(scope, parent, "br");
        self.insert(scope, parent, &[br], before)?;
        if line_edge(realm(scope, self.cid), br, true) == Edge::Block {
            let second = self.element(scope, parent, "br");
            let after = realm(scope, self.cid).sibling(br, 1);
            self.insert(scope, parent, &[second], after)?;
        }
        let arena = realm(scope, self.cid);
        let ended = |&n: &NodeId| arena.parent_of(n).filter(|&p| arena.sibling(n, 1).is_none() && p != self.host && inline_level(arena, p) == Some(true));
        let last = std::iter::successors(Some(br), ended).last()?;
        let (parent, after) = (arena.parent_of(last)?, arena.sibling(last, 1));
        self.rebalance_beside(scope, parent, after)?;
        let arena = realm(scope, self.cid);
        let next = arena.sibling(last, 1).filter(|&next| into || !arena.is_element(next));
        Some(next.and_then(|next| line_start(arena, next)).unwrap_or((parent, arena.child_index(last) as u32 + 1)))
    }

    // The caret's block split in two at the caret — in a table's cell, an `<address>`, a `<form>`, a `<legend>`, a `<button>`,
    // a `<pre>`, an inline host or one whose element is a phrase's (`PHRASES`) a line break; in an empty list item, term or
    // description (or one whose block the caret's is), the item out of its list (`out_of_list`); in the host itself, the
    // line, made a block first (`host_line`): what follows the caret in it — in the elements between, copies of them — in a copy of it after it (or its `successor`,
    // nothing following the caret in it), a list item split with the block it holds (`<li><p>ab</p></li>`, broken at its
    // end, is `<li><p>ab</p></li><li><p><br></p></li>`), the inline elements the caret leaves empty at the end of the first
    // part gone where it shows anything else, and either part that shows nothing held open by a `<br>`. Where the caret
    // goes: the start of the second — a line's, before the element it starts with where a selection was deleted there
    // (`into` false: Chrome, Firefox).
    fn paragraph(&mut self, scope: &mut v8::PinScope<'_, '_>, caret: (NodeId, u32), separator: &'static str, into: bool) -> Option<(NodeId, u32)> {
        let (cid, host) = (self.cid, self.host);
        let arena = realm(scope, cid);
        let mut place = insertion_point(arena, caret);
        // (…before what no paragraph's break splits, a `<br>`, a control or a table the caret is in outside its cells)
        let up = |n: NodeId| arena.parent_of(n).filter(|_| n != host);
        let whole = std::iter::successors(Some(place.0), |&n| up(n).filter(|_| !tag_in(arena, n, &["td", "th", "caption"]))).filter(|&n| n != host && tag_in(arena, n, &NOT_SPLIT)).last();
        if let Some(whole) = whole {
            place = (arena.parent_of(whole)?, arena.child_index(whole) as u32);
        }
        let block = block_of(arena, place.0, host);
        let pre = tag_in(arena, block, &["pre", "listing"]);
        // (…before the line feed that ends its text, on its last line: `<pre>foo\n[]</pre>`, broken, is `<pre>foo<br>\n</pre>`,
        // Chrome, Firefox)
        if pre && crate::editing_delete::after_last_feed(arena, place) {
            place.1 -= 1;
        }
        let phrase = tag_in(arena, host, &PHRASES) && !named_block(arena, block);
        if pre || phrase || tag_in(arena, block, &["td", "th", "caption", "address", "form", "legend", "button"]) || (block == host && inline_level(arena, host) == Some(true)) {
            return self.line_break(scope, place, into);
        }
        let listed = |n: NodeId| n != host && tag_in(arena, n, &["li", "dt", "dd"]);
        let item = Some(block).filter(|&n| listed(n)).or_else(|| arena.parent_of(block).filter(|&p| listed(p) && block != host));
        if let Some(item) = item.filter(|&i| !has_content(arena, i) && arena.parent_of(i).is_some_and(|list| within(arena, host, list) && arena.editing_root(list) != Some(list))) {
            return self.out_of_list(scope, item, separator);
        }
        // (…on a line a line feed its text keeps starts, which something follows on: held open once that is gone, Chrome, Firefox)
        let fed = crate::editing_delete::after_feed(arena, place) && !crate::editing_delete::after_last_feed(arena, place);
        let collapses = crate::rendered::collapses_spaces(arena, arena.get(place.0).filter(|n| n.kind != NodeKind::Text).map_or_else(|| arena.parent_of(place.0), |_| Some(place.0)));
        let mut top = item.unwrap_or(block);
        if top == host || tag_in(arena, top, &HOLDS_PARAGRAPHS) {
            (top, place) = self.host_line(scope, top, place, separator)?;
        }
        // (…what the first part's end is held open in: what the caret is in, but a link it is at an edge of — not the inline
        // elements before it: `<b>a<br></b>[]b` is `<b>a<br></b><br>`, `b`, Chrome, Firefox)
        let arena = realm(scope, cid);
        let holds = out_of_link(arena, place).unwrap_or(place).0;
        let holds = if arena.is_element(holds) { holds } else { arena.parent_of(holds)? };
        let after_link = (place.1 as usize).checked_sub(1).and_then(|k| arena.get(place.0)?.children.get(k)).is_some_and(|&n| link_of(arena, n) == Some(n));
        let (parent, before) = self.split_at(scope, place)?;
        let (moved, before) = self.split_inlines(scope, parent, before, top)?;
        let arena = realm(scope, cid);
        let nodes: Vec<NodeId> = moved.into_iter().chain(std::iter::successors(before, |&n| arena.sibling(n, 1))).collect();
        let copy = match successor(arena, top, separator).filter(|_| !nodes.iter().any(|&n| has_content(arena, n))) {
            Some(name) => self.element(scope, top, name),
            None => self.copy_after(scope, top)?,
        };
        self.move_into(scope, copy, &nodes)?;
        // (…after a link that ends its block's text, in none of the elements round that: the draft, Chrome; Firefox goes on in
        // them)
        let first = first_block(realm(scope, cid), copy);
        if after_link && !has_content(realm(scope, cid), first) {
            for node in realm(scope, cid).get(first)?.children.to_vec() {
                self.remove(scope, node)?;
            }
        }
        let arena = realm(scope, cid);
        let (outer, after) = (arena.parent_of(top)?, arena.sibling(top, 1));
        self.insert(scope, outer, &[copy], after)?;
        // (…the first part's last line, empty after a `<br>` — or an image laid out as a block, or a float alone — held open
        // by another: `a<br>[]b` is `a<br><br>`, `b`: Chrome, Firefox — but one after a line feed its text keeps:
        // web-platform-tests)
        let arena = realm(scope, cid);
        let br = |n: NodeId| arena.get(n).is_some_and(|d| d.is_html_named("br"));
        let last = || crate::focus::descendants(arena, top).into_iter().rev().find(|&n| br(n) || (has_content(arena, n) && !blank(arena, n)));
        let apart = |n: NodeId| {
            arena.get(n).is_some_and(|d| crate::caret::caret_atom(arena, d))
                && (inline_level(arena, n) == Some(false) || (crate::rendered::leaves_flow(arena, n) && line_edge(arena, n, false) != Edge::Content))
        };
        let empty = match edge(arena, top, None, false) {
            Edge::Content => false,
            Edge::Br => last().is_some_and(br),
            Edge::Block => last().is_some_and(apart),
        };
        if fed || empty {
            let br = self.element(scope, holds, "br");
            self.insert(scope, holds, &[br], None)?;
        } else {
            self.drop_emptied_edge(scope, top, false)?;
            // (…the block the caret was in, in an item, whatever is before it there: Firefox)
            let arena = realm(scope, cid);
            let line = if within(arena, top, block) && !has_content(arena, block) { block } else { top };
            self.hold_open(scope, line, false)?;
        }
        self.drop_emptied_edge(scope, copy, true)?;
        // (…the first block it holds, where that shows nothing, whatever follows it)
        let line = if has_content(realm(scope, cid), first) { copy } else { first };
        let caret = self.hold_open(scope, line, true)?;
        // (…by the white space of the caret's place, the copy having no style yet)
        if collapses {
            self.rebalance_leaf(scope, top, false)?;
            self.rebalance_leaf(scope, copy, true)?;
        }
        Some(caret)
    }
    // The line `place` is on in the host itself, or another block that holds paragraphs, `host` — from the `<br>` or the
    // block before it to the host's next block, its own `<br>`s and the lines after them too — in a new block (the Editing
    // draft, Firefox: `ab`, broken in the middle, is `<div>a</div><div>b</div>`, where Chrome's is `a<div>b</div>`) — a
    // `<div>` where it holds what no `<p>` may. That block, and where the place is then.
    fn host_line(&mut self, scope: &mut v8::PinScope<'_, '_>, host: NodeId, place: (NodeId, u32), separator: &str) -> Option<(NodeId, (NodeId, u32))> {
        let arena = realm(scope, self.cid);
        let children = &arena.get(host)?.children;
        let at = if place.0 == host {
            place.1 as usize
        } else {
            let mut top = place.0;
            while arena.parent_of(top)? != host {
                top = arena.parent_of(top)?;
            }
            arena.child_index(top)
        };
        let block = |n: NodeId| arena.is_element(n) && inline_level(arena, n) == Some(false);
        let start = children[..at].iter().rposition(|&n| block(n) || arena.get(n).is_some_and(|d| d.is_html_named("br"))).map_or(0, |k| k + 1);
        let end = children[at..].iter().position(|&n| block(n)).map_or(children.len(), |k| at + k);
        let (line, next) = (children[start..end].to_vec(), children.get(end).copied());
        let blocks = line.iter().any(|&n| named_block(arena, n) || crate::focus::descendants(arena, n).into_iter().any(|d| named_block(arena, d)));
        let holder = self.element(scope, host, if blocks { "div" } else { separator });
        self.move_into(scope, holder, &line)?;
        self.insert(scope, host, &[holder], next)?;
        Some((holder, if place.0 == host { (holder, (at - start) as u32) } else { place }))
    }
    // An empty list item out of its list: in a list that ends another's item, a new item of that list after it, in one that
    // is another's child, one of that list; else a paragraph (`separator`) after the list (`<li>a<ul><li></li></ul>b</li>`
    // is `<li>a<div><br></div>b</li>`); the items after this one in a copy of the list after that, the list removed where
    // that empties it. Where the caret goes: in the new block, before its `<br>`.
    fn out_of_list(&mut self, scope: &mut v8::PinScope<'_, '_>, item: NodeId, separator: &str) -> Option<(NodeId, u32)> {
        let arena = realm(scope, self.cid);
        let list = arena.parent_of(item)?;
        let outer = arena.parent_of(list)?;
        let ends = std::iter::successors(arena.sibling(list, 1), |&n| arena.sibling(n, 1)).all(|n| !has_content(arena, n));
        let nested = outer != self.host && ends && tag_in(arena, outer, &["li"]) && tag_in(arena, item, &["li"]);
        let listed = tag_in(arena, outer, &["ol", "ul"]) && tag_in(arena, item, &["li"]);
        let following: Vec<NodeId> = std::iter::successors(arena.sibling(item, 1), |&n| arena.sibling(n, 1)).collect();
        self.remove(scope, item)?;
        let (block, into, after) = if nested {
            let arena = realm(scope, self.cid);
            let (into, after) = (arena.parent_of(outer)?, arena.sibling(outer, 1));
            (self.element(scope, outer, "li"), into, after)
        } else {
            (self.element(scope, list, if listed { "li" } else { separator }), outer, realm(scope, self.cid).sibling(list, 1))
        };
        let br = self.element(scope, block, "br");
        self.insert(scope, block, &[br], None)?;
        self.insert(scope, into, &[block], after)?;
        if !following.is_empty() {
            let rest = self.copy_after(scope, list)?;
            self.move_into(scope, rest, &following)?;
            let after = realm(scope, self.cid).sibling(block, 1);
            self.insert(scope, into, &[rest], after)?;
        }
        if realm(scope, self.cid).get(list).is_some_and(|n| n.children.is_empty()) {
            self.remove(scope, list)?;
        }
        Some((block, 0))
    }

    // A place made one between children: a text there split at it (character_data.rs `split_text`), where it is inside
    // one. The parent, and the child after the place.
    pub(crate) fn split_at(&mut self, scope: &mut v8::PinScope<'_, '_>, (node, offset): (NodeId, u32)) -> Option<(NodeId, Option<NodeId>)> {
        let arena = realm(scope, self.cid);
        let n = arena.get(node)?;
        if n.kind != NodeKind::Text {
            return Some((node, n.children.get(offset as usize).copied()));
        }
        let parent = n.parent?;
        if offset == 0 {
            return Some((parent, Some(node)));
        }
        if offset as usize >= n.data.len() {
            return Some((parent, arena.sibling(node, 1)));
        }
        let object = crate::dom::node_value(scope, Some(node));
        if crate::dom::factory_threw(scope) {
            return None;
        }
        let (new, made) = crate::character_data::split_text(scope, self.caller, node, object, offset as usize, self.steps)?;
        self.changes.extend(made);
        Some((parent, Some(new)))
    }
    // The inline elements from `parent` up to — not — `top` split at the place before `before`: what follows the place in
    // each moved into a copy of it, the copy of the one below first. The child of `top` the place is before then, and the
    // copy of the one it split, holding what followed the place in it.
    pub(crate) fn split_inlines(&mut self, scope: &mut v8::PinScope<'_, '_>, mut parent: NodeId, mut before: Option<NodeId>, top: NodeId) -> Option<(Option<NodeId>, Option<NodeId>)> {
        let mut moved = None;
        while parent != top {
            let arena = realm(scope, self.cid);
            let nodes: Vec<NodeId> = moved.into_iter().chain(std::iter::successors(before, |&n| arena.sibling(n, 1))).collect();
            let copy = self.copy_after(scope, parent)?;
            self.move_into(scope, copy, &nodes)?;
            let arena = realm(scope, self.cid);
            before = arena.sibling(parent, 1);
            parent = arena.parent_of(parent)?;
            moved = Some(copy);
        }
        Some((moved, before))
    }
    // The inline element at the end of `block` a split left empty — the caret was at its start — or at its start (`first`)
    // — the caret was at its end — gone, where the block shows anything else (`<p>ab<b>|cd</b></p>`, broken, is
    // `<p>ab</p><p><b>cd</b></p>`; `<p><b>ab|</b>cd</p>` `<p><b>ab</b></p><p>cd</p>`).
    fn drop_emptied_edge(&mut self, scope: &mut v8::PinScope<'_, '_>, block: NodeId, first: bool) -> Option<()> {
        let arena = realm(scope, self.cid);
        if !has_content(arena, block) {
            return Some(());
        }
        let last = arena.get(block).and_then(|n| if first { n.children.first() } else { n.children.last() }.copied());
        let emptied = last.filter(|&c| {
            arena.get(c).is_some_and(|d| d.kind == NodeKind::Element && !crate::caret::caret_void(arena, d))
                && inline_level(arena, c) == Some(true)
                && !has_content(arena, c)
        });
        match emptied {
            Some(c) => self.remove(scope, c),
            None => Some(()),
        }
    }
    // `block`, where it shows nothing, held open by a `<br>` in its innermost element on one side, and where the caret goes
    // in it on that side: before that `<br>`, or at the start of its first text.
    fn hold_open(&mut self, scope: &mut v8::PinScope<'_, '_>, block: NodeId, first: bool) -> Option<(NodeId, u32)> {
        let arena = realm(scope, self.cid);
        let at = innermost(arena, block, first);
        if has_content(arena, block) {
            return Some(match side_child(arena, at, first).filter(|&c| arena.get(c).is_some_and(|d| d.kind == NodeKind::Text)) {
                Some(text) if first => (text, 0),
                _ => (at, 0),
            });
        }
        // (…one it has already, in the innermost element)
        match crate::focus::descendants(arena, block).into_iter().find(|&n| arena.get(n).is_some_and(|d| d.is_html_named("br"))) {
            Some(br) if within(arena, at, br) => return Some((arena.parent_of(br)?, arena.child_index(br) as u32)),
            Some(br) => self.move_into(scope, at, &[br])?,
            None => {
                let br = self.element(scope, at, "br");
                self.insert(scope, at, &[br], None)?;
            }
        }
        Some((at, 0))
    }
    // The white space at the start (`first`) or the end of what `root` holds — a line a split began or ended — rebalanced.
    fn rebalance_leaf(&mut self, scope: &mut v8::PinScope<'_, '_>, root: NodeId, first: bool) -> Option<()> {
        let arena = realm(scope, self.cid);
        let mut at = root;
        while let Some(c) = arena.get(at).and_then(|d| if first { d.children.first() } else { d.children.last() }.copied()) {
            at = c;
        }
        let Some(len) = arena.get(at).filter(|d| d.kind == NodeKind::Text).map(|d| d.data.len() as u32) else { return Some(()) };
        let offset = if first { 0 } else { len };
        rebalance_space(scope, self.caller, at, offset, offset)
    }
    // The white space of the texts either side of the place before `child` in `parent`.
    fn rebalance_beside(&mut self, scope: &mut v8::PinScope<'_, '_>, parent: NodeId, child: Option<NodeId>) -> Option<()> {
        let arena = realm(scope, self.cid);
        let before = child.map_or_else(|| arena.get(parent).and_then(|n| n.children.last().copied()), |c| arena.sibling(c, -1));
        let text = |n: Option<NodeId>| n.filter(|&n| arena.get(n).is_some_and(|d| d.kind == NodeKind::Text));
        let sides = [text(before).map(|t| (t, arena.get(t).map_or(0, |d| d.data.len() as u32))), text(child).map(|t| (t, 0))];
        for (t, at) in sides.into_iter().flatten() {
            rebalance_space(scope, self.caller, t, at, at)?;
        }
        Some(())
    }
}

// The Editing draft's "allowed child": what a parent may hold.
pub(crate) enum Child<'a> {
    Node(NodeId),
    Name(&'a str),
}
// (…an `xmp` none of those the draft has: Chrome and Firefox put a block round one)
pub(crate) const PROHIBITED_PARAGRAPH_CHILDREN: [&str; 49] = [
    "address", "article", "aside", "blockquote", "caption", "center", "col", "colgroup", "dd", "details", "dir", "div", "dl", "dt", "fieldset",
    "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hgroup", "hr", "li", "listing", "menu", "nav", "ol", "p",
    "plaintext", "pre", "section", "summary", "table", "tbody", "td", "tfoot", "th", "thead", "tr", "ul", "main", "search", "dialog",
];
pub(crate) const INLINE_CONTENTS: [&str; 44] = [
    "a", "abbr", "b", "bdi", "bdo", "cite", "code", "dfn", "em", "h1", "h2", "h3", "h4", "h5", "h6", "i", "kbd", "mark", "p", "pre", "q", "rp", "rt", "ruby",
    "s", "samp", "small", "span", "strong", "sub", "sup", "u", "var", "acronym", "listing", "strike", "xmp", "big", "blink", "font", "marquee", "nobr", "tt", "label",
];
const HEADINGS: [&str; 6] = ["h1", "h2", "h3", "h4", "h5", "h6"];
pub(crate) fn tag_in(arena: &RealmArena, id: NodeId, names: &[&str]) -> bool {
    arena.get(id).is_some_and(|n| n.kind == NodeKind::Element && n.ns == web_atoms::ns!(html) && names.contains(&&*n.local_name))
}
pub(crate) fn allowed_child(arena: &RealmArena, child: Child<'_>, parent: NodeId) -> bool {
    let Some(p) = arena.get(parent) else { return false };
    const TABLE_PARTS: [&str; 6] = ["colgroup", "table", "tbody", "tfoot", "thead", "tr"];
    let parent_html = p.kind == NodeKind::Element && p.ns == web_atoms::ns!(html);
    let parent_name: &str = if parent_html { &p.local_name } else { "" };
    let child_node = match child {
        Child::Node(id) => arena.get(id),
        Child::Name(_) => None,
    };
    let is_text = child_node.is_some_and(|c| c.kind == NodeKind::Text);
    if TABLE_PARTS.contains(&parent_name) && is_text && child_node.is_some_and(|c| !c.data.iter().all(|&u| matches!(u, 0x20 | 0x09 | 0x0A | 0x0C | 0x0D))) {
        return false;
    }
    if ["script", "style", "plaintext", "xmp"].contains(&parent_name) && !is_text {
        return false;
    }
    let child: &str = match child {
        Child::Name(name) => name,
        Child::Node(_) => match child_node {
            Some(c) if c.kind == NodeKind::Document || c.kind == NodeKind::Fragment => return false,
            Some(c) if c.kind == NodeKind::Element && c.ns == web_atoms::ns!(html) => &c.local_name,
            _ => return true,
        },
    };
    if !parent_html {
        return true;
    }
    let (heading, prohibited) = (HEADINGS.contains(&child), PROHIBITED_PARAGRAPH_CHILDREN.contains(&child));
    let mut at = Some(parent);
    while let Some(a) = at {
        if child == "a" && tag_in(arena, a, &["a"]) {
            return false;
        }
        if prohibited && tag_in(arena, a, &INLINE_CONTENTS) {
            return false;
        }
        if heading && tag_in(arena, a, &HEADINGS) {
            return false;
        }
        at = arena.parent_of(a);
    }
    match parent_name {
        "colgroup" => return child == "col",
        "table" => return ["caption", "col", "colgroup", "tbody", "td", "tfoot", "th", "thead", "tr"].contains(&child),
        "tbody" | "thead" | "tfoot" => return ["td", "th", "tr"].contains(&child),
        "tr" => return ["td", "th"].contains(&child),
        "dl" => return ["dt", "dd"].contains(&child),
        "dir" | "ol" | "ul" => return ["dir", "li", "ol", "ul"].contains(&child),
        // (…any block a command makes in one, but the rule that divides it: Firefox, where Chrome takes that too)
        "hgroup" => return child != "hr",
        _ => {}
    }
    if ["body", "caption", "col", "colgroup", "frame", "frameset", "head", "html", "tbody", "td", "tfoot", "th", "thead", "tr"].contains(&child) {
        return false;
    }
    if (child == "dd" || child == "dt") && parent_name != "dl" {
        return false;
    }
    if child == "li" && parent_name != "ol" && parent_name != "ul" {
        return false;
    }
    let same = |a: &[&str]| a.contains(&parent_name) && a.contains(&child);
    if same(&["a"]) || same(&["dd", "dt"]) || same(&HEADINGS) || same(&["li"]) || same(&["nobr"]) {
        return false;
    }
    if INLINE_CONTENTS.contains(&parent_name) && prohibited {
        return false;
    }
    if (parent_name == "td" || parent_name == "th") && ["caption", "col", "colgroup", "tbody", "td", "tfoot", "th", "thead", "tr"].contains(&child) {
        return false;
    }
    true
}

#[cfg(test)]
mod allowed_child_tests {
    use super::*;
    use web_atoms::ns;

    fn el(arena: &mut RealmArena, parent: Option<NodeId>, name: &str) -> NodeId {
        let mut n = NodeData::of_kind(NodeKind::Element, Vec::new());
        n.local_name = name.into();
        n.ns = ns!(html);
        arena.create(n, parent)
    }

    #[test]
    fn what_a_parent_may_hold() {
        let mut arena = RealmArena::default();
        let arena = &mut arena;
        let div = el(arena, None, "div");
        let p = el(arena, Some(div), "p");
        let b = el(arena, Some(p), "b");
        let ul = el(arena, Some(div), "ul");
        let li = el(arena, Some(ul), "li");
        assert!(allowed_child(arena, Child::Name("p"), div));
        assert!(!allowed_child(arena, Child::Name("p"), p));
        assert!(!allowed_child(arena, Child::Name("div"), b), "not through an ancestor with inline contents");
        assert!(allowed_child(arena, Child::Name("b"), p));
        assert!(allowed_child(arena, Child::Name("li"), ul));
        assert!(!allowed_child(arena, Child::Name("li"), li));
        assert!(!allowed_child(arena, Child::Name("li"), div));
        assert!(!allowed_child(arena, Child::Name("p"), ul));
        assert!(allowed_child(arena, Child::Name("ul"), li));
        assert!(!allowed_child(arena, Child::Name("td"), div));
    }
}

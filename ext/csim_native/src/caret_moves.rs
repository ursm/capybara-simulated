// Where a key's caret move (keys.rs `motion`: Home / End, the arrows — a word's or the whole text's with Control, the
// selection extended with Shift) takes the caret of the element it goes to, as its default action: in an editing host
// its selection's focus — to its line's edge or its text's (text_geometry.rs `line_edge`, caret.rs `caret_edge`), a
// character or a word on (`caret_step`), a line over (`line_over`) — in a textarea its value's caret, by its lines as
// they wrap, and in any other text control the edit that moves it (text_selection.rs `EDIT_*`). The bindings set the
// selection to what it answers, which fires its `selectionchange` (form-fields.js).

use crate::caret::Step;
use crate::dom::{dom, realm, realm_id, register, NodeId, NodeKind, RealmArena};
use crate::keys::{MOVE_CHAR, MOVE_EXTEND, MOVE_FORWARD, MOVE_LINE, MOVE_LINE_EDGE, MOVE_PAGE, MOVE_WHOLE, MOVE_WORD, SCROLL_FORWARD, SCROLL_PAGE};
use crate::text_selection::{Direction, EDIT_AT_SELECTION};

// What a move answers: the selection's focus moved to a point — kept as the move line-wise moves set out from
// (`KEEP`), revealing the caret (`REVEAL`), a page's at the top (`PAGED`) — a textarea's caret moved to an offset, or a text
// control edited; the page scrolled; or, asked before its text was laid out, that a move by its lines needs it to be (`TEXT_WANTED`).
const TO_POINT: u32 = 1;
const TO_VALUE: u32 = 2;
const TO_EDIT: u32 = 3;
const TEXT_WANTED: u32 = 4;
const TO_SCROLL: u32 = 5;
const KEEP: u32 = 1;
const REVEAL: u32 = 2;
const PAGED: u32 = 4;

// The text control edits (text_selection.rs `EDIT_*`) a move makes.
const EDIT_LEFT: u32 = 2;
const EDIT_RIGHT: u32 = 3;
const EDIT_HOME: u32 = 4;
const EDIT_END: u32 = 5;
const EDIT_TEXT_START: u32 = 6;
const EDIT_TEXT_END: u32 = 7;
const EDIT_WORD_LEFT: u32 = 8;
const EDIT_WORD_RIGHT: u32 = 9;
const EDIT_EXTEND: u32 = 16;

// A move's answer.
enum Move {
    // (…the point, the x a line-wise move set out from, whether it is the upstream end of a wrap, and KEEP / REVEAL / PAGED)
    Point((NodeId, u32), Option<f64>, bool, u32),
    // (…the textarea's anchor, the caret's offset, x and upstream as a point's, and REVEAL)
    Value(u32, u32, Option<f64>, bool, u32),
    Edit(u32),
    // (…the scroll a key makes where it moves no caret: keys.rs `scroll_key`)
    Scroll(u32),
    TextWanted,
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "keyMoveTarget", key_move_target_op);
    register(scope, ns, "focusCaret", focus_caret_op);
}

// __dom.focusCaret(el, selectionState) -> [[node], offset, told] where focusing an element puts its document's selection, or
// undefined where it stays — HTML's "platform-specific conventions for focusing new focus target": an editing host's
// first caret position (caret.rs `caret_edge`, Chrome's) where the selection is not in it already (a press's, which set
// it where it pressed first: Chrome and Firefox); a text control's the point before it in its parent, its own selection
// the control's (Chrome, measured 2026-11-27; Firefox since bug 2032191 — WPT html/interaction/focus/focus-selection);
// `told` whether a `selectionchange` tells of it: not where a press focuses a control, nothing selected before, whose own
// tells of the caret the press sets (Chrome, Firefox).
fn focus_caret_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(el) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let cid = realm_id(scope);
    let arena = &dom(scope).arena;
    let pressed = arena.focusing_control.is_some_and(|(c, _)| c == el);
    let control = arena.get(el).is_some_and(|n| n.is_html_named("textarea") || (n.is_html_named("input") && n.input_has(crate::input_types::SELECT)));
    let mut told = true;
    let point = if control {
        let Some(parent) = arena.parent_of(el) else { return };
        let Some(index) = arena.get(parent).and_then(|p| p.children.iter().position(|&c| c == el)) else { return };
        told = !pressed || crate::selection::caret_points(scope, cid, args.get(1)).1.is_some_and(|[start, end]| start != end);
        (parent, index as u32)
    } else {
        if !arena.is_editable(el) {
            return;
        }
        let (_, range) = crate::selection::caret_points(scope, cid, args.get(1));
        if range.is_some_and(|[start, _]| dom(scope).arena.is_inclusive_ancestor(el, start.0)) {
            return;
        }
        let Some(edge) = crate::rendered::with_engine_in(scope, cid, |engine, arena, now| arena.caret_edge(engine, now, el, false)) else { return };
        edge
    };
    let items = [
        crate::dom::nodes_value(scope, cid, &[point.0]),
        v8::Integer::new_from_unsigned(scope, point.1).into(),
        v8::Boolean::new(scope, told).into()
    ];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// An arrow's `motion`, as in horizontal lines, by the way the arrow goes in lines of writing mode `wm`: in vertical ones up and
// down along them, left and right over them. (Home, End and a page's go by the lines as they are.)
fn by_lines(motion: u32, wm: u8) -> u32 {
    let kind = motion & 3;
    if !crate::writing_modes::is_vertical(wm) || kind == MOVE_LINE_EDGE || motion & MOVE_PAGE != 0 {
        return motion;
    }
    let on = if motion & MOVE_FORWARD != 0 { 1.0 } else { -1.0 };
    let [along, across] = crate::writing_modes::logical_vec(wm, if kind == MOVE_CHAR { [on, 0.0] } else { [0.0, on] });
    let (kind, on) = if along != 0.0 { (MOVE_CHAR, along) } else { (MOVE_LINE, across) };
    motion & !(3 | MOVE_FORWARD) | kind | if on > 0.0 { MOVE_FORWARD } else { 0 }
}

// The move `motion` makes of the caret of `n` — an editing host's, its document's selection `selection` (its state), where
// `host` — or None where it moves nowhere; one that reads the lines of its text asked for its text laid out first where
// it is not (`laid_out`).
fn key_move(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, n: NodeId, motion: u32, host: bool, laid_out: bool) -> Option<Move> {
    let cid = realm_id(scope);
    let (focus, range) = crate::selection::caret_points(scope, cid, args.get(3));
    let lines = focus.filter(|_| host).map_or(n, |(node, _)| node);
    let lines = crate::text_geometry::lines_wm(realm(scope, cid), lines);
    let motion = by_lines(motion, lines);
    let forward = motion & MOVE_FORWARD != 0;
    let extend = if motion & MOVE_EXTEND != 0 { EDIT_EXTEND } else { 0 };
    let textarea = dom(scope).arena.get(n).is_some_and(|e| e.is_html_named("textarea"));
    // (…a control's edit, from the caret it has: one never set is a read-only's at its start, the keys going to any other at
    // the end of its value)
    let at_selection = if crate::keys::read_only_text(&dom(scope).arena, n) { EDIT_AT_SELECTION } else { 0 };
    let edit = |to: u32| Move::Edit(to | extend | at_selection);
    let editing_host = dom(scope).arena.editing_host(n);
    // (…the side of a box its lines are one after another along)
    let across = usize::from(!crate::writing_modes::is_vertical(lines));
    match motion & 3 {
        MOVE_LINE_EDGE => {
            let whole = motion & MOVE_WHOLE != 0;
            if host {
                // (…to the start or end of the caret's line in the host — its whole text's with Control)
                let root = editing_host?;
                if whole {
                    let at = crate::rendered::with_engine_in(scope, cid, |engine, arena, now| arena.caret_edge(engine, now, root, forward))?;
                    return Some(Move::Point(at, None, false, KEEP | REVEAL));
                }
                if !laid_out {
                    return Some(Move::TextWanted);
                }
                let (at, upstream) = crate::text_geometry::line_edge(scope, cid, root, focus?.0, focus?.1, forward)?;
                return Some(Move::Point(at, None, upstream, KEEP | REVEAL));
            }
            if textarea && !whole {
                // (…to the start or end of its LINE as it wraps, not of the value's line between newlines)
                if !laid_out {
                    return Some(Move::TextWanted);
                }
                let (focus, anchor) = textarea_ends(scope, cid, n);
                let ((node, offset), upstream) = crate::text_geometry::line_edge(scope, cid, n, n, focus, forward)?;
                return (node == n).then_some(Move::Value(anchor, offset, None, upstream, REVEAL));
            }
            let to = match (forward, whole) {
                (true, true) => EDIT_TEXT_END,
                (true, false) => EDIT_END,
                (false, true) => EDIT_TEXT_START,
                (false, false) => EDIT_HOME,
            };
            Some(edit(to))
        }
        MOVE_CHAR => {
            let word = motion & MOVE_WORD != 0;
            // (…an arrow the way it points: on in right-to-left text for the left one, by the direction of the block the
            // caret is in — Chrome, and Firefox where the text runs its block's way; in text that runs the other way Chrome's
            // goes by the block still, Firefox's by the text — but a selection collapsing by the direction at its ends, where they
            // have one: both. By the block of its focus where they part: Chrome, where Firefox goes by the text there)
            let arena = realm(scope, cid);
            let block = focus.zip(editing_host).filter(|_| host).map_or(n, |((node, _), root)| crate::editing::block_of(arena, node, root));
            let selected = if extend != 0 || word {
                None
            } else if let Some([start, end]) = range.filter(|[s, e]| host && s != e) {
                let root = editing_host?;
                let backward = focus == Some(start);
                let Some([(from, first), (to, last)]) = end_directions(scope, cid, root, [start, end], backward, laid_out) else {
                    return Some(Move::TextWanted);
                };
                Some(if from == to { from } else if backward { first } else { last })
            } else if host {
                None
            } else {
                let (sel, _) = arena.text_selection(n);
                arena.get(n).filter(|_| sel.start != sel.end).map(|e| {
                    let (value, own) = (arena.relevant_value(e), runs_left(arena, block));
                    let backward = sel.direction == Direction::Backward;
                    let [from, to] = [(sel.start, backward), (sel.end, !backward)].map(|(at, focus)| {
                        let (before, after) = value.split_at((at as usize).min(value.len()));
                        let mut text = shown_text(before, false, false);
                        let at = text.len();
                        text.push_str(&shown_text(after, false, false));
                        if crate::bidi::runs_one_way(&text, own) { own } else { direction_at(&text, at, 0..text.len(), focus, own) }
                    });
                    if from == to { from } else { own }
                })
            };
            let rtl = selected.unwrap_or_else(|| runs_left(realm(scope, cid), block));
            let forward = forward != rtl;
            if host {
                // (…a range, with no Shift and no Control, collapsed to its edge that way; else the focus a character —
                // a word with Control — on, across adjacent text leaves, never out of the host: caret.rs)
                let focus = focus?;
                let held = range.filter(|[s, e]| s != e && extend == 0);
                if let Some([start, end]) = held.filter(|_| !word) {
                    return Some(Move::Point(if forward { end } else { start }, None, false, REVEAL));
                }
                let step = if extend == 0 { Step::Move } else { Step::Extend };
                return crate::rendered::with_engine_in(scope, cid, |engine, arena, now| {
                    let from = arena.between_blocks(engine, now, focus.0, focus.1).unwrap_or(focus);
                    // (…with no word to go to, a range collapsed to its focus, a caret between blocks where it is drawn:
                    // Chrome, Firefox)
                    if word {
                        let stay = if from == focus { held.map(|_| focus) } else { Some(crate::editing_insert::before_line_end(arena, from)) };
                        arena.caret_word_step(engine, now, from.0, from.1, forward, step).or(stay)
                    } else {
                        arena.caret_step(engine, now, from.0, from.1, forward, step)
                    }
                })?
                .map(|to| Move::Point(to, None, false, REVEAL));
            }
            let to = match (word, forward) {
                (true, true) => EDIT_WORD_RIGHT,
                (true, false) => EDIT_WORD_LEFT,
                (false, true) => EDIT_RIGHT,
                (false, false) => EDIT_LEFT,
            };
            Some(edit(to))
        }
        MOVE_LINE => {
            let up = !forward;
            if host {
                // (…a line up or down in the host, past its first or last line to its text's edge — in the host still)
                if !laid_out {
                    return Some(Move::TextWanted);
                }
                let root = editing_host?;
                let focus = focus?;
                let edge = crate::rendered::with_engine_in(scope, cid, |engine, arena, now| arena.caret_edge(engine, now, root, !up))?;
                let paged = motion & MOVE_PAGE != 0;
                let page = if paged { crate::scroll_into_view::page_box(realm(scope, cid), root).1[across] } else { 0.0 };
                let (at, x, upstream) = crate::text_geometry::line_over(scope, cid, root, focus.0, focus.1, up, page, Some(edge))?;
                let arena = &dom(scope).arena;
                // (…a page past the text's edge, the caret there already, the scroll of the key — a range's focus there the
                // edge: Chrome, Firefox)
                let at = match range {
                    _ if !paged || at != focus => at,
                    Some([start, end]) if start != end && extend == 0 => edge,
                    _ => return Some(Move::Scroll(SCROLL_PAGE | if up { 0 } else { SCROLL_FORWARD })),
                };
                let element = if arena.is_element(at.0) { Some(at.0) } else { arena.parent_of(at.0) };
                return (element.and_then(|e| arena.editing_host(e)) == Some(root)).then_some(Move::Point(at, x, upstream, KEEP | REVEAL | if paged { PAGED } else { 0 }));
            }
            if textarea {
                if !laid_out {
                    return Some(Move::TextWanted);
                }
                let (focus, anchor) = textarea_ends(scope, cid, n);
                let arena = realm(scope, cid);
                let len = arena.get(n).map_or(0, |e| arena.relevant_value_len(e));
                // (…a page's the lines its client box holds: Firefox — Chrome some of them fewer)
                let page = if motion & MOVE_PAGE != 0 { crate::geometry::client_box(arena, n).map_or(0.0, |b| b[2 + across] * crate::geometry::zoom_of(arena, n)) } else { 0.0 };
                let ((node, offset), x, upstream) = crate::text_geometry::line_over(scope, cid, n, n, focus, up, page, Some((n, if up { 0 } else { len })))?;
                return (node == n).then_some(Move::Value(anchor, offset, x, upstream, REVEAL));
            }
            // (…a field's one line: past it, to its text's start or end — Chrome, Firefox)
            Some(edit(if up { EDIT_TEXT_START } else { EDIT_TEXT_END }))
        }
        _ => None,
    }
}
// A textarea's selection's focus and anchor: its end and start, the other way round where it was selected backwards.
fn textarea_ends(scope: &mut v8::PinScope<'_, '_>, cid: i32, n: NodeId) -> (u32, u32) {
    let (sel, _) = realm(scope, cid).text_selection(n);
    if sel.direction == Direction::Backward { (sel.start, sel.end) } else { (sel.end, sel.start) }
}

// The direction (right-to-left: true) the text runs at each of `ends`, a selection's in the editing host `root` with its focus
// at the first (`backward`) or the last, and that of its block — none where it takes the lines the text is laid out in, and
// it isn't (`laid_out`).
fn end_directions(scope: &mut v8::PinScope<'_, '_>, cid: i32, root: NodeId, ends: [(NodeId, u32); 2], backward: bool, laid_out: bool) -> Option<[(bool, bool); 2]> {
    let arena = realm(scope, cid);
    // (…one before a block at the start of that)
    let into = |&(node, offset): &(NodeId, u32)| {
        let child = arena.get(node)?.children.get(offset as usize).copied().filter(|&c| arena.is_element(c))?;
        (crate::editing::inline_level(arena, child) == Some(false)).then_some((child, 0))
    };
    let places = ends.map(|place| std::iter::successors(Some(crate::editing::beside_leaf(arena, place)), into).last().unwrap_or(place));
    let blocks = places.map(|(node, _)| crate::editing::block_of(arena, node, root));
    let one_way = |i: usize| {
        let own = runs_left(arena, blocks[i]);
        crate::bidi::runs_one_way(&text_around(arena, blocks[i], [Some(places[i])]).0, own).then_some((own, own))
    };
    // (…asked of a long paragraph once, where both ends are in one text of it)
    let first = one_way(0);
    let last = if places[0].0 == places[1].0 { first } else { one_way(1) };
    if !laid_out && (first.is_none() || last.is_none()) {
        return None;
    }
    let [from, to] = [(first, backward), (last, !backward)];
    let mut on_line = |i: usize, focus: bool| line_direction(scope, cid, root, blocks[i], places[i], focus);
    Some([from.0.unwrap_or_else(|| on_line(0, from.1)), to.0.unwrap_or_else(|| on_line(1, to.1))])
}
// …at `place`, in `block`, by the line it is on, which holds text of both directions.
fn line_direction(scope: &mut v8::PinScope<'_, '_>, cid: i32, root: NodeId, block: NodeId, place: (NodeId, u32), focus: bool) -> (bool, bool) {
    let [start, end] = [false, true].map(|end| crate::text_geometry::line_edge(scope, cid, root, place.0, place.1, end).map(|(at, _)| at));
    let arena = realm(scope, cid);
    let own = runs_left(arena, block);
    let (text, [at, from, to]) = text_around(arena, block, [Some(place), start, end]);
    let line = from.unwrap_or(0)..to.unwrap_or(text.len());
    (at.map_or(own, |at| direction_at(&text, at, line, focus, own)), own)
}
// The text of `block` as its directions are resolved — an atom an object replacement character, a line break the only
// newline, the white space `shown_text`'s — and where in it each of `places` is, the caret's first.
fn text_around<const N: usize>(arena: &RealmArena, block: NodeId, places: [Option<(NodeId, u32)>; N]) -> (String, [Option<usize>; N]) {
    let next = places.map(|place| place.and_then(|(node, offset)| arena.get(node)?.children.get(offset as usize).copied()));
    let (mut text, mut at) = (String::new(), [None; N]);
    // (…each element met again past its children)
    let mut stack = vec![(block, false)];
    while let Some((id, passed)) = stack.pop() {
        let Some(n) = arena.get(id) else { continue };
        for (i, place) in places.iter().enumerate() {
            if next[i] == Some(id) && !passed || passed && next[i].is_none() && place.is_some_and(|(node, _)| node == id) {
                at[i] = Some(text.len());
            }
        }
        match n.kind {
            _ if passed => {}
            NodeKind::Text => {
                let parent = arena.parent_of(id);
                let (spaces, newlines) = (crate::rendered::collapses_spaces(arena, parent), crate::rendered::collapses_white_space(arena, parent));
                for (at, (_, offset)) in at.iter_mut().zip(places).filter_map(|(at, place)| Some((at, place.filter(|&(node, _)| node == id)?))) {
                    // (…one in the middle of a surrogate pair after it: Chrome, Firefox)
                    let offset = n.data.len().min(offset as usize);
                    let split = offset > 0 && char::decode_utf16(n.data[offset - 1..].iter().copied().take(2)).next().is_some_and(|c| c.is_ok_and(|c| c.len_utf16() == 2));
                    *at = Some(text.len() + shown_text(&n.data[..offset + usize::from(split)], spaces, newlines).len());
                }
                text.push_str(&shown_text(&n.data, spaces, newlines));
            }
            NodeKind::Element => {
                let holds = |place: &Option<(NodeId, u32)>| place.is_some_and(|(node, _)| crate::editing::within(arena, id, node));
                let empty = n.children.is_empty();
                stack.push((id, true));
                // (…not an inline-block the caret is in)
                if empty || id != block && crate::rendered::is_atomic_inline(arena, id) && !holds(&places[0]) {
                    for (at, _) in at.iter_mut().zip(&places).filter(|(_, place)| holds(place)) {
                        *at = Some(text.len());
                    }
                    text.push(if empty && n.local_name.as_ref() == "br" { LINE_BREAK } else { '\u{FFFC}' });
                } else {
                    stack.extend(n.children.iter().rev().map(|&c| (c, false)));
                }
            }
            _ => {}
        }
    }
    (text, at)
}
// `units` with the white space that collapses — `spaces`, and `newlines` — as SPACE, a space that doesn't as another
// character of its bidi class.
fn shown_text(units: &[u16], spaces: bool, newlines: bool) -> String {
    char::decode_utf16(units.iter().copied())
        .map(|c| match c.unwrap_or(char::REPLACEMENT_CHARACTER) {
            '\n' if newlines => SPACE,
            '\n' => LINE_BREAK,
            ' ' | '\t' | '\r' if spaces => SPACE,
            ' ' => '\u{2003}',
            c => c,
        })
        .collect()
}
const LINE_BREAK: char = '\n';
const SPACE: char = ' ';
// The direction `text` runs at `at`, a selection's focus or its anchor, on its `line` in a block that runs `own` (UAX #9): by
// the levels of the characters either side — where they part, that of the one on the left as the block runs at the focus,
// the deeper at the anchor (which is where Chrome and Firefox came to, in all but a few of 467 random selections) — or of the one there
// is, at a line's end. The white space that collapses away there, or that a wrap leaves hanging, is no part of it.
fn direction_at(text: &str, at: usize, line: std::ops::Range<usize>, focus: bool, own: bool) -> bool {
    let start = text[..at].rfind(LINE_BREAK).map_or(0, |i| i + 1);
    let end = text[at..].find(LINE_BREAK).map_or(text.len(), |i| at + i);
    let (mut before, mut after) = (&text[start..at], &text[at..end]);
    let shown = before.trim_end_matches(SPACE);
    let ends = text[at..line.end.clamp(at, end)].trim_start_matches(SPACE).is_empty() && (before.ends_with(SPACE) || after.starts_with(SPACE));
    if shown.is_empty() {
        (before, after) = ("", after.trim_start_matches(SPACE));
    } else if ends || at <= line.start {
        (before, after) = (shown, "");
    }
    let levels = crate::bidi::levels(&text[start..end], own);
    let before = before.char_indices().next_back().map(|(i, _)| levels[i]);
    let after = (!after.is_empty()).then(|| levels[end - start - after.len()]);
    let level = match before.zip(after) {
        Some((before, after)) if focus => Some(if own { after } else { before }),
        Some((before, after)) => Some(before.max(after)),
        None => before.or(after),
    };
    level.map_or(own, |level| level.is_rtl())
}
// Whether `block` is right-to-left.
fn runs_left(arena: &RealmArena, block: NodeId) -> bool {
    crate::geometry::box_style(arena, block).is_some_and(|s| !s.writing_mode.is_bidi_ltr())
}

// __dom.keyMoveTarget(element, motion, editingHost, selectionState, laidOut) -> where `motion` (keys.rs `motion`, a MOVE
// step's) takes the caret of `element` (`key_move`): `[TO_POINT, [node], offset, x | undefined, upstream, flags]`,
// `[TO_VALUE, anchor, offset, x | undefined, upstream, flags]`, `[TO_EDIT, edit]`, `[TO_SCROLL, scroll]`, `[TEXT_WANTED]` — asked again once its
// text is laid out — undefined where it moves nowhere.
fn key_move_target_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(n) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let motion = args.get(1).uint32_value(scope).unwrap_or(0);
    let host = args.get(2).is_true();
    let laid_out = args.get(4).is_true();
    let Some(mut answer) = key_move(scope, &args, n, motion, host, laid_out) else { return };
    let cid = realm_id(scope);
    // (…a caret that stays where it is shown nowhere: Chrome, and Firefox by the arrows — by Home, or a word, it shows it
    // all the same, and both do in a textarea with no text, or by a page)
    match &mut answer {
        Move::Point(at, _, false, flags) => {
            let (focus, range) = crate::selection::caret_points(scope, cid, args.get(3));
            if focus == Some(*at) && (motion & MOVE_EXTEND != 0 || range.is_none_or(|[start, end]| start == end)) {
                *flags &= !REVEAL;
            }
        }
        Move::Value(anchor, offset, _, false, flags) if motion & MOVE_PAGE == 0 => {
            let (focus, _) = textarea_ends(scope, cid, n);
            let arena = realm(scope, cid);
            if focus == *offset && (motion & MOVE_EXTEND != 0 || focus == *anchor) && arena.get(n).is_some_and(|e| arena.relevant_value_len(e) > 0) {
                *flags &= !REVEAL;
            }
        }
        _ => {}
    }
    fn x<'s>(scope: &mut v8::PinScope<'s, '_>, x: Option<f64>) -> v8::Local<'s, v8::Value> {
        match x {
            Some(x) => v8::Number::new(scope, x).into(),
            None => v8::undefined(scope).into(),
        }
    }
    let items: Vec<v8::Local<v8::Value>> = match answer {
        Move::Point((node, offset), at_x, upstream, flags) => vec![
            v8::Integer::new_from_unsigned(scope, TO_POINT).into(),
            crate::dom::nodes_value(scope, cid, &[node]),
            v8::Integer::new_from_unsigned(scope, offset).into(),
            x(scope, at_x),
            v8::Boolean::new(scope, upstream).into(),
            v8::Integer::new_from_unsigned(scope, flags).into(),
        ],
        Move::Value(anchor, offset, at_x, upstream, flags) => vec![
            v8::Integer::new_from_unsigned(scope, TO_VALUE).into(),
            v8::Integer::new_from_unsigned(scope, anchor).into(),
            v8::Integer::new_from_unsigned(scope, offset).into(),
            x(scope, at_x),
            v8::Boolean::new(scope, upstream).into(),
            v8::Integer::new_from_unsigned(scope, flags).into(),
        ],
        Move::Edit(edit) => vec![v8::Integer::new_from_unsigned(scope, TO_EDIT).into(), v8::Integer::new_from_unsigned(scope, edit).into()],
        Move::Scroll(how) => vec![v8::Integer::new_from_unsigned(scope, TO_SCROLL).into(), v8::Integer::new_from_unsigned(scope, how).into()],
        Move::TextWanted => vec![v8::Integer::new_from_unsigned(scope, TEXT_WANTED).into()],
    };
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// A text control's selection (HTML §4.10.6 "APIs for the text control selections"): the offsets of its selection —
// its text entry cursor where collapsed — into its RELEVANT VALUE (the value the user edits: a dirty one as typed, a
// clean `<input>`'s attribute sanitized for its type, a `<textarea>`'s child text with its newlines normalized), and
// the selection's direction. Kept by the engine for each
// `<input>` / `<textarea>` that has had one (none until then: `selectionStart` reads 0, the driver's typing goes to the
// end), clamped to the value as it is when read; "set the selection range", `setRangeText()` and the cursor the user
// moves all write it. Whether the change is one to send `select` and `selectionchange` for, the bindings hear.

use crate::dom::{nid_arg, utf16_arg, NodeData, NodeId, RealmArena};
use crate::edit_history::Part;
use crate::scroll_into_view::CaretReveal;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct TextSelection {
    pub(crate) start: u32,
    pub(crate) end: u32,
    pub(crate) direction: Direction,
}

// (…no `none` among them, which HTML lets a platform have: what is not backward is forward in Chrome and Firefox, however it
// came to be and whatever a script says — 2026-12-25)
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Direction {
    #[default]
    Forward,
    Backward,
}

impl Direction {
    fn parse(s: &str) -> Direction {
        match s {
            "backward" => Direction::Backward,
            _ => Direction::Forward,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Direction::Forward => "forward",
            Direction::Backward => "backward",
        }
    }
}

// What typing into a control changed (`type_text`): its value, its selection.
pub(crate) const TYPED_VALUE: u32 = 1;
pub(crate) const TYPED_SELECTION: u32 = 2;
// …the user's key having selected text with it, which `select` tells of.
pub(crate) const TYPED_SELECTS: u32 = 4;
// Where typed text goes (`type_text`): at the selection, the caret at the value's end where none was ever set (the
// user's keystrokes); over the whole value (a driver's fill); at the selection a script reads, its start where none was
// set (execCommand, the clipboard).
pub(crate) const TYPE_AT_CARET: u32 = 0;
pub(crate) const TYPE_WHOLE: u32 = 1;
pub(crate) const TYPE_AT_SELECTION: u32 = 2;
// …or over the whole value as a spin button puts it there, a step to undo of its own.
pub(crate) const TYPE_OVER: u32 = 3;
// The editing keys a text control takes (`edit_control`) — the moves extending the selection with `EDIT_EXTEND` (Shift).
pub(crate) const EDIT_BACKSPACE: u32 = 0;
pub(crate) const EDIT_DELETE: u32 = 1;
const EDIT_LEFT: u32 = 2;
const EDIT_RIGHT: u32 = 3;
const EDIT_HOME: u32 = 4;
const EDIT_END: u32 = 5;
const EDIT_TEXT_START: u32 = 6;
const EDIT_TEXT_END: u32 = 7;
const EDIT_WORD_LEFT: u32 = 8;
const EDIT_WORD_RIGHT: u32 = 9;
const EDIT_WORD_BACKSPACE: u32 = 10;
const EDIT_WORD_DELETE: u32 = 11;
const EDIT_LINE_BACKSPACE: u32 = 12;
const EDIT_EXTEND: u32 = 16;
// The deletion a key makes in a text control: back or forward a character, a word (Control), or back to the line's start
// (Control + Shift + Backspace) — keys.rs `edit`.
pub(crate) fn control_edit(forward: bool, word: bool, line: bool) -> u32 {
    match (line, word, forward) {
        (true, ..) => EDIT_LINE_BACKSPACE,
        (false, true, false) => EDIT_WORD_BACKSPACE,
        (false, true, true) => EDIT_WORD_DELETE,
        (false, false, false) => EDIT_BACKSPACE,
        (false, false, true) => EDIT_DELETE,
    }
}
// …made where the selection a script reads is — the start where none was ever set — as a scripted edit
// (`execCommand`) makes it, not at the value's end, where a WebDriver key sent to the control finds its caret.
pub(crate) const EDIT_AT_SELECTION: u32 = 32;

// Why `setRangeText()` refused.
#[derive(Debug, PartialEq)]
pub(crate) enum RangeTextError {
    // The control's type has no selection: InvalidStateError.
    NotApplicable,
    // The start past the end: IndexSizeError.
    Index,
}

impl RealmArena {
    // Do the selection APIs apply to `n`: a `<textarea>`, or an `<input>` of a type they apply to? (`select()`, with
    // `for_select`, to an email field too.)
    pub(crate) fn selection_applies(&self, n: &NodeData, for_select: bool) -> bool {
        let fact = if for_select { crate::input_types::SELECT } else { crate::input_types::SELECTION };
        n.is_html_named("textarea") || (n.is_html_named("input") && n.input_has(fact))
    }

    // `n`'s relevant value.
    pub(crate) fn relevant_value(&self, n: &NodeData) -> Vec<u16> {
        self.relevant_value_with(n, &|v, _| v.to_string())
    }
    // …a colour field's sanitized by `colour` (input_value.rs `colour_value`: the style engine's), where the answer is
    // its value and not a text selection's offsets, which no colour field has.
    pub(crate) fn relevant_value_with(&self, n: &NodeData, colour: &dyn Fn(&str, &crate::input_value::Attrs<'_>) -> String) -> Vec<u16> {
        if n.value.is_some() || !n.is_html_named("input") {
            return self.raw_value_units(n);
        }
        let attr = n.plain_attr_units("value").unwrap_or_default();
        crate::input_value::sanitize_units(n.input_type(), &attr, &crate::input_value::Attrs::of(n), colour)
    }
    // …its length, counted where that needs no copy: a dirty value's, a textarea's child text with each CR LF one.
    pub(crate) fn relevant_value_len(&self, n: &NodeData) -> u32 {
        if let Some(v) = &n.value {
            return v.len() as u32;
        }
        if !n.is_html_named("textarea") {
            return self.relevant_value(n).len() as u32;
        }
        let mut len = 0u32;
        let mut after_cr = false;
        for t in n.children.iter().filter_map(|&c| self.get(c)).filter(|t| t.kind == crate::dom::NodeKind::Text) {
            for &u in t.data.iter() {
                if !(after_cr && u == 0x0A) {
                    len += 1;
                }
                after_cr = u == 0x0D;
            }
        }
        len
    }

    // The user typing `text` into the control `id`: what it inserts replacing its selection (`at`: the caret at its
    // value's end where none was ever set; its start, as a script reads it; or its whole value, as a driver's fill
    // does) — the text entry cursor after it —
    // but no character a number field's keystroke filter refuses (`number_takes`: "1e+1" takes no second sign, "1" takes a
    // `-`, its value then "" and bad input), and of the text no more than `maxlength` has room for where it applies
    // (a textarea, a text-like input): what the value keeps besides the selection is left whole, and a surrogate pair
    // goes in whole or not at all (Chrome: "abcde" at maxlength 5 takes no "X"; a script's longer value takes nothing,
    // and loses nothing). What it changed (`TYPED_*`); the value written is the engine's, the string the bindings held
    // of it forgotten by the caller — and the text that went in.
    pub(crate) fn type_text(&mut self, id: NodeId, text: &[u16], at: u32, part: Part) -> (u32, Vec<u16>) {
        let Some(n) = self.get(id) else { return (0, Vec::new()) };
        let current = self.relevant_value(n);
        let number = n.is_html_named("input") && n.input_type() == "number";
        let textarea = n.is_html_named("textarea");
        let cuts = textarea || (n.is_html_named("input") && n.input_has(crate::input_types::FREE_TEXT));
        let max = if cuts { n.plain_attr("maxlength").and_then(crate::validity::parse_non_negative) } else { None };
        let (sel, set) = self.text_selection(id);
        let (start, end) = match (at, set) {
            (TYPE_WHOLE | TYPE_OVER, _) => (0, current.len()),
            (TYPE_AT_CARET, false) => (current.len(), current.len()),
            _ => (sel.start as usize, sel.end as usize),
        };
        let (start, end) = (start.min(current.len()), end.min(current.len()));
        // (…text inserted at the selection — an editing command's, a paste's — into a single-line control each line break
        // a space: Chrome and Firefox, `insertText('a\r\nb')` into `<input>` → `a b`; keys and a whole value typed keep
        // what the value takes, which strips them)
        let normalized = if !textarea && at == TYPE_AT_SELECTION { single_line_text(text) } else { textarea_text(textarea, text) };
        let mut text = &normalized[..];
        if let Some(max) = max {
            let mut room = (max as usize).saturating_sub(current.len() - (end - start)).min(text.len());
            if room > 0 && room < text.len() && is_high(text[room - 1]) {
                room -= 1;
            }
            text = &text[..room];
        }
        // (…what is selected going whatever of the text is taken: Chrome's, Firefox taking it all as bad input; of a text none of
        // which is a number's both read '')
        let taken = if number { number_takes(&current[..start], text, &current[end..]) } else { Vec::new() };
        if number {
            text = &taken;
        }
        if text.is_empty() && start == end && (number || at == TYPE_AT_CARET) {
            return (0, Vec::new());
        }
        // (…a driver's fill clears the control first, as a script does, and then types: undone, it leaves it empty)
        let (current, start, end, set) = if at == TYPE_WHOLE {
            self.write_live_value(id, Some(Box::default()));
            self.histories.forget(id);
            (Vec::new(), 0, 0, false)
        } else {
            (current, start, end, set)
        };
        let selected = if set { sel } else { TextSelection { start: start as u32, end: end as u32, ..sel } };
        self.reveal_later(CaretReveal::Control(id));
        (self.edit_value(id, current, start..end, text, selected, part), text.to_vec())
    }

    // The text selected in the control `id` that a copy or a cut takes: none for nothing selected, and none in a password
    // field, whose value no clipboard is given (Chrome, Firefox).
    pub(crate) fn selected_text(&mut self, id: NodeId) -> Option<String> {
        let (sel, _) = self.text_selection(id);
        let n = self.get(id)?;
        let value = self.relevant_value(n);
        let (start, end) = ((sel.start as usize).min(value.len()), (sel.end as usize).min(value.len()));
        (start < end && !self.is_password(n)).then(|| String::from_utf16_lossy(&value[start..end]))
    }
    pub(crate) fn is_password(&self, n: &NodeData) -> bool {
        n.is_html_named("input") && n.input_type() == "password"
    }

    // An editing key pressed in the control `id`, as Chrome takes it: Backspace / Delete remove the selection, or what
    // is before / after the caret — Delete a grapheme cluster, Backspace a code point but for an emoji sequence or a
    // flag, which go whole ("é" leaves "e"; "👍🏽" nothing); ArrowLeft / ArrowRight collapse a selection to its start /
    // end, or move the caret by a grapheme cluster; Home / End go to the start / end of the line the caret is on (a
    // textarea's — its value's line, between line feeds — or an input's whole value), Ctrl+Home / Ctrl+End to the
    // value's; Ctrl+ArrowLeft / Ctrl+ArrowRight go a word back / on from the selection's focus (`word_edge`; a password
    // field's words none, its value one), Ctrl+Backspace / Ctrl+Delete remove up to there (at a line's start, its line
    // feed alone), Ctrl+Shift+Backspace up to the line's start; and with `EDIT_EXTEND` (Shift) the moves take the
    // selection's focus there, its anchor staying. What it changed (`TYPED_*`).
    pub(crate) fn edit_control(&mut self, id: NodeId, edit: u32) -> u32 {
        let Some(n) = self.get(id) else { return 0 };
        let value = self.relevant_value(n);
        let multiline = n.is_html_named("textarea");
        // (…a password's words its whole value: Blink steps a password field by its line, its words told to nobody)
        let password = self.is_password(n);
        let len = value.len();
        let (sel, set) = self.text_selection(id);
        let (start, end) = if set || edit & EDIT_AT_SELECTION != 0 { (sel.start as usize, sel.end as usize) } else { (len, len) };
        let line_start = |i: usize| if multiline { value[..i].iter().rposition(|&u| u == 0x0A).map_or(0, |p| p + 1) } else { 0 };
        let line_end = |i: usize| if multiline { value[i..].iter().position(|&u| u == 0x0A).map_or(len, |p| i + p) } else { len };
        let word = |at: usize, forward: bool| match (password, forward) {
            (false, _) => word_edge(&value, at, forward),
            (true, true) => line_end(at),
            (true, false) => line_start(at),
        };
        let extend = edit & EDIT_EXTEND != 0;
        let key = edit & !(EDIT_EXTEND | EDIT_AT_SELECTION);
        // (…the focus the end the selection runs to, the anchor the other)
        let backward = sel.direction == Direction::Backward;
        let (anchor, focus) = if backward { (end, start) } else { (start, end) };
        if extend && key >= EDIT_LEFT {
            let to = match key {
                EDIT_LEFT => cluster_before(&value, focus),
                EDIT_RIGHT => cluster_after(&value, focus),
                EDIT_HOME => line_start(focus),
                EDIT_END => line_end(focus),
                EDIT_TEXT_START => 0,
                EDIT_TEXT_END => len,
                EDIT_WORD_LEFT => word(focus, false),
                EDIT_WORD_RIGHT => word(focus, true),
                _ => return 0,
            };
            let (from, until, direction) = if to < anchor { (to, anchor, Direction::Backward) } else { (anchor, to, Direction::Forward) };
            if !self.set_text_selection(id, from as u32, until as u32, direction) {
                return 0;
            }
            // (…no `select` of a script's `Selection.modify()`: Chrome)
            return TYPED_SELECTION | if from < until && edit & EDIT_AT_SELECTION == 0 { TYPED_SELECTS } else { 0 };
        }
        let (removed, caret) = match key {
            EDIT_BACKSPACE | EDIT_DELETE | EDIT_WORD_BACKSPACE | EDIT_WORD_DELETE | EDIT_LINE_BACKSPACE if end > start => (Some(start..end), start),
            EDIT_WORD_BACKSPACE if start > 0 => {
                let from = if value[start - 1] == 0x0A { start - 1 } else { word(start, false) };
                (Some(from..start), from)
            }
            EDIT_WORD_DELETE if start < len => (Some(start..word(start, true)), start),
            EDIT_LINE_BACKSPACE if start > 0 => {
                let from = if value[start - 1] == 0x0A { start - 1 } else { line_start(start) };
                (Some(from..start), from)
            }
            EDIT_WORD_BACKSPACE | EDIT_WORD_DELETE | EDIT_LINE_BACKSPACE => return 0,
            EDIT_WORD_LEFT => (None, word(focus, false)),
            EDIT_WORD_RIGHT => (None, word(focus, true)),
            EDIT_BACKSPACE if start > 0 => {
                let from = backspace_from(&value, start);
                (Some(from..start), from)
            }
            EDIT_DELETE if start < len => (Some(start..cluster_after(&value, start)), start),
            EDIT_BACKSPACE | EDIT_DELETE => return 0,
            EDIT_LEFT => (None, if end > start { start } else { cluster_before(&value, start) }),
            EDIT_RIGHT => (None, if end > start { end } else { cluster_after(&value, end) }),
            EDIT_HOME => (None, line_start(start)),
            EDIT_END => (None, line_end(end)),
            EDIT_TEXT_START => (None, 0),
            EDIT_TEXT_END => (None, len),
            _ => return 0,
        };
        if let Some(range) = removed {
            let selected = TextSelection { start: start as u32, end: end as u32, ..sel };
            // (…a script's command a step of its own)
            let part = if edit & EDIT_AT_SELECTION != 0 { Part::Command } else { Part::Deletion };
            return self.edit_value(id, value, range, &[], selected, part);
        }
        if self.set_text_selection(id, caret as u32, caret as u32, Direction::Forward) { TYPED_SELECTION } else { 0 }
    }

    // `id`'s selection as it stands — clamped to its value's length, which may have shrunk by a path that moved no
    // cursor (a `type` change re-sanitizing, a reset, a clean `<textarea>`'s children), and kept so — and whether it
    // was ever set.
    pub(crate) fn text_selection(&mut self, id: NodeId) -> (TextSelection, bool) {
        let Some(sel) = self.text_selections.get(&id).copied() else { return (TextSelection::default(), false) };
        let len = self.get(id).map_or(0, |n| self.relevant_value_len(n));
        let clamped = TextSelection { start: sel.start.min(len), end: sel.end.min(len), ..sel };
        self.text_selections.insert(id, clamped);
        (clamped, true)
    }

    // A key that goes to `id`, Tab or its access key: the text entry cursor of a `<textarea>` that has had none is at the start of
    // its value, where one the driver types into with no key before it is typed at its end.
    pub(crate) fn enter_text(&mut self, id: NodeId) {
        if self.get(id).is_some_and(|n| n.is_html_named("textarea")) {
            self.text_selections.entry(id).or_default();
        }
    }

    // A child taken out of `id`: a non-dirty `<textarea>`'s value is its child text, so its text entry cursor is clamped
    // to what is left — which an insertion after it does not restore: a replacement of its text leaves it at 0 (Chrome and
    // Firefox; Firefox moves it to 0 for any removal).
    pub(crate) fn clamp_text_entry_cursor(&mut self, id: NodeId) {
        let clean_textarea = self.get(id).is_some_and(|n| n.is_html_named("textarea") && n.value.is_none());
        if clean_textarea && self.text_selections.contains_key(&id) {
            self.text_selection(id);
        }
    }

    // HTML "set the selection range" of `id` to `start`..`end` in `direction`: each clamped to the value's length, the
    // start no later than the end. Whether that changed it: to one selected backwards or no longer so too.
    pub(crate) fn set_text_selection(&mut self, id: NodeId, start: u32, end: u32, direction: Direction) -> bool {
        let len = self.get(id).map_or(0, |n| self.relevant_value_len(n));
        let end = end.min(len);
        let start = start.min(len).min(end);
        let next = TextSelection { start, end, direction };
        if let Some((_, set)) = self.focusing_control.as_mut().filter(|(control, _)| *control == id) {
            *set = true;
        }
        // (…none set before one at the start of the value, where it was)
        let was = self.text_selections.insert(id, next).unwrap_or_default();
        was != next
    }

    // The user's selection in `id` from `from` — a caret's place, or a word's two ends, which stays selected — to `to`: the
    // selection it leaves, a caret's direction forward too (Chrome, Firefox).
    pub(crate) fn select_in_control(&mut self, id: NodeId, from: (u32, u32), to: u32) -> TextSelection {
        let (start, end, direction) = if to < from.0 {
            (to, from.1, Direction::Backward)
        } else {
            (from.0, to.max(from.1), Direction::Forward)
        };
        self.set_text_selection(id, start, end, direction);
        self.text_selection(id).0
    }

    // The word of `id`'s value at `at` (`word_at`), the place itself where it is in none.
    pub(crate) fn word_in_control(&self, id: NodeId, at: u32) -> (u32, u32) {
        let Some(n) = self.get(id) else { return (at, at) };
        let (start, end) = crate::caret::word_at(&self.relevant_value(n), at as usize);
        (start as u32, end as u32)
    }

    // `setRangeText(replacement, start, end, mode)` of `id` — `start` / `end` the selection's where not given: the value
    // with `replacement` over that range, and the selection after, by `mode` ("select" the replacement, "start" before
    // it, "end" after it, "preserve" — any other — the selection as it was: an edge past the range moved with the text,
    // a start inside it to its start, an end inside it to the replacement's end). Its direction forward, as "set
    // the selection range" given none makes it.
    pub(crate) fn range_text(
        &mut self,
        id: NodeId,
        replacement: &[u16],
        range: Option<(u32, u32)>,
        mode: &str,
    ) -> Result<(Vec<u16>, u32, u32, Direction), RangeTextError> {
        let n = self.get(id).ok_or(RangeTextError::NotApplicable)?;
        if !self.selection_applies(n, false) {
            return Err(RangeTextError::NotApplicable);
        }
        let value = self.relevant_value(n);
        // (…the selection placed by the replacement as given, a textarea's CRs and all, and clamped to the value its
        // newlines normalized leave: HTML "set the selection range" — Chrome: `'1\r\n2\r3'` over `a` of `ab`, selected,
        // is 0 to 6 of `1\n2\n3b`)
        let given = replacement.len() as u32;
        let replacement = &textarea_text(n.is_html_named("textarea"), replacement)[..];
        let (sel, _) = self.text_selection(id);
        let (start, end) = range.unwrap_or((sel.start, sel.end));
        if start > end {
            return Err(RangeTextError::Index);
        }
        let len = value.len() as u32;
        let (s, e) = (start.min(len), end.min(len));
        let next = [&value[..s as usize], replacement, &value[e as usize..]].concat();
        let replaced_end = s + given;
        let (ns, ne) = match mode {
            "select" => (s, replaced_end),
            "start" => (s, s),
            "end" => (replaced_end, replaced_end),
            _ => {
                let delta = i64::from(given) - i64::from(e - s);
                let past = |o: u32| (i64::from(o) + delta) as u32;
                let start = if sel.start > e { past(sel.start) } else if sel.start > s { s } else { sel.start };
                let end = if sel.end > e { past(sel.end) } else if sel.end > s { replaced_end } else { sel.end };
                (start, end)
            }
        };
        let last = next.len() as u32;
        Ok((next, ns.min(last), ne.min(last), Direction::Forward))
    }
}

// Where a word step from `at` in a text control's value goes, as Chrome on Linux steps (`Selection.modify` by a word's
// rules, caret.rs `word_length`): past the spaces, to the end (the start, back) of the word or the punctuation there; on,
// a line feed crossed alone; back, none — Ctrl+ArrowLeft at a line's start stays (Chrome).
fn word_edge(value: &[u16], at: usize, forward: bool) -> usize {
    let points: Vec<(u32, usize)> = {
        let mut out = Vec::with_capacity(value.len());
        let mut i = 0;
        for c in char::decode_utf16(value.iter().copied()) {
            let (cp, width) = match c {
                Ok(c) => (u32::from(c), c.len_utf16()),
                Err(e) => (u32::from(e.unpaired_surrogate()), 1),
            };
            out.push((cp, i));
            i += width;
        }
        out
    };
    let n = points.len();
    let offset = |k: usize| points.get(k).map_or(value.len(), |&(_, o)| o);
    let mut i = points.partition_point(|&(_, o)| o < at);
    let cp = |k: usize| points[k].0;
    let blank = |c: u32| c != 0x0A && crate::caret::is_space(c);
    let dictionary = |c: u32| crate::caret::is_word(c) && crate::unicode::segmented_by_dictionary(c);
    if forward {
        if i < n && cp(i) == 0x0A {
            return offset(i + 1);
        }
        while i < n && blank(cp(i)) {
            i += 1;
        }
        if i == n || cp(i) == 0x0A {
            return offset(i);
        }
        let run: Vec<u32> = (i..n).map(cp).take_while(|&c| !crate::caret::is_space(c)).collect();
        let behind = || (0..i).rev().map(cp).take_while(|&c| dictionary(c)).take(crate::caret::CONTEXT).collect();
        offset(i + crate::caret::word_length(&run, true, behind))
    } else {
        if i > 0 && cp(i - 1) == 0x0A {
            return at;
        }
        while i > 0 && blank(cp(i - 1)) {
            i -= 1;
        }
        if i == 0 || cp(i - 1) == 0x0A {
            return offset(i);
        }
        let run: Vec<u32> = (0..i).rev().map(cp).take_while(|&c| !crate::caret::is_space(c)).collect();
        let behind = || (i..n).map(cp).take_while(|&c| dictionary(c)).take(crate::caret::CONTEXT).collect();
        offset(i - crate::caret::word_length(&run, false, behind))
    }
}

// The grapheme cluster boundaries around `at` in `value` (UAX #29, ICU4X's segmenter): the one before it and the one
// after — what the arrows and Delete step over, read in a window of the text either side (no cluster runs longer).
const CLUSTER_WINDOW: usize = 64;
fn cluster_boundaries(value: &[u16], at: usize) -> (usize, Vec<usize>) {
    let from = at.saturating_sub(CLUSTER_WINDOW);
    let to = (at + CLUSTER_WINDOW).min(value.len());
    let segmenter = icu_segmenter::GraphemeClusterSegmenter::new();
    (from, segmenter.segment_utf16(&value[from..to]).map(|b| from + b).collect())
}
// …and those of `text` from `from` to `to`, both among them.
pub(crate) fn cluster_edges(text: &[u16], from: u32, to: u32) -> impl Iterator<Item = u32> {
    let inner = text.get(from as usize..to as usize).unwrap_or(&[]);
    let plain = inner.iter().all(|&u| u < 0x300 && u != 0x0D);
    let bounds: Vec<u32> = if plain {
        (from..=to).collect()
    } else {
        icu_segmenter::GraphemeClusterSegmenter::new().segment_utf16(inner).map(|b| from + b as u32).collect()
    };
    bounds.into_iter()
}
pub(crate) fn cluster_before(value: &[u16], at: usize) -> usize {
    let (from, bounds) = cluster_boundaries(value, at);
    bounds.into_iter().rev().find(|&b| b < at).unwrap_or(from)
}
pub(crate) fn cluster_after(value: &[u16], at: usize) -> usize {
    let (_, bounds) = cluster_boundaries(value, at);
    bounds.into_iter().find(|&b| b > at).unwrap_or(value.len())
}
// …and where Backspace at `at` deletes from: the code point before it — but the whole cluster where that is an emoji
// sequence or a flag (an extended pictographic, a skin tone, a regional indicator, a joiner in it), as Blink's
// backspace state machine takes them.
fn backspace_from(value: &[u16], at: usize) -> usize {
    let cluster = cluster_before(value, at);
    let emoji = char::decode_utf16(value[cluster..at].iter().copied()).filter_map(Result::ok).any(|c| {
        let c = u32::from(c);
        crate::unicode::is_extended_pictographic(c) || (0x1F1E6..=0x1F1FF).contains(&c) || (0x1F3FB..=0x1F3FF).contains(&c) || c == 0x200D
    });
    if emoji {
        cluster
    } else if at >= 2 && is_low(value[at - 1]) && is_high(value[at - 2]) {
        at - 2
    } else {
        at - 1
    }
}

fn is_high(u: u16) -> bool {
    (0xD800..0xDC00).contains(&u)
}
fn is_low(u: u16) -> bool {
    (0xDC00..0xE000).contains(&u)
}

// What a number field takes of `text` typed between `before` and `after`, each character as Chrome's keystroke filter takes
// it: a digit; a `.` where the rest holds no `.` and no exponent; an `e` / `E` where it holds no exponent; a sign
// at the start, right after an `e` that no sign follows yet, and anywhere else only while there is no exponent —
// anything else none (WPT number-invalid-scientific-key-events: `1e+1` takes no sign after its `e`, and a `+` or `-` before
// its `1`): `1,234` pasted is 1234. What it takes need be no number: `1-` is text the field holds, its value "" and
// suffering from bad input (HTML: the user agent may let the user enter such text). Firefox takes every character. A
// full-width digit, `．` or `－` is taken as the ASCII one it is a form of (Chrome 159, and the value Firefox 162 reads one as).
pub(crate) fn number_takes(before: &[u16], text: &[u16], after: &[u16]) -> Vec<u16> {
    let is_e = |u: u16| matches!(u, 0x45 | 0x65);
    let start = before.len();
    let mut before = before.to_vec();
    for &u in text {
        let u = if matches!(u, 0xFF10..=0xFF19 | 0xFF0E | 0xFF0D) { u - 0xFEE0 } else { u };
        let rest = || before.iter().chain(after);
        let takes = match u {
            0x30..=0x39 => true,
            0x2E => !rest().any(|&r| r == 0x2E || is_e(r)),
            0x45 | 0x65 => !rest().any(|&r| is_e(r)),
            0x2B | 0x2D => match before.last() {
                None => true,
                Some(&p) if is_e(p) => !after.first().is_some_and(|&n| matches!(n, 0x2B | 0x2D)),
                Some(_) => !rest().any(|&r| is_e(r)),
            },
            _ => false,
        };
        if takes {
            before.push(u);
        }
    }
    before.split_off(start)
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "selectionApplies", selection_applies_op);
    crate::dom::register(scope, ns, "textSelection", text_selection_op);
    crate::dom::register(scope, ns, "setTextSelection", set_text_selection_op);
    crate::dom::register(scope, ns, "rangeTextEdit", range_text_op);
    crate::dom::register(scope, ns, "typeText", type_text_op);
    crate::dom::register(scope, ns, "editControl", edit_control_op);
    crate::dom::register(scope, ns, "relevantValue", relevant_value_op);
    crate::dom::register(scope, ns, "childText", child_text_op);
    crate::dom::register(scope, ns, "wholeText", whole_text_op);
    crate::dom::register(scope, ns, "documentTitle", document_title_op);
}

// __dom.relevantValue(control) -> the value the user edits (`relevant_value`): a dirty value as typed, a clean input's
// attribute sanitized for its type, a clean textarea's child text with its newlines normalized.
fn relevant_value_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = crate::node_handle::nid_of(scope, args.get(0));
    let cid = id.and_then(|id| crate::dom::dom(scope).arena.get(id)).map(|n| n.realm);
    let units = match (id, cid) {
        (Some(id), Some(cid)) => {
            let d = crate::dom::dom(scope);
            let arena: &crate::dom::RealmArena = d.arena.enter(cid);
            let engine = d.styles.get(&cid);
            let colour = |v: &str, attrs: &crate::input_value::Attrs<'_>| crate::input_value::colour_value(engine, arena, v, attrs);
            arena.get(id).map(|n| arena.relevant_value_with(n, &colour)).unwrap_or_default()
        }
        _ => Vec::new(),
    };
    rv.set(crate::dom::utf16_value(scope, &units));
}
// __dom.childText(element) -> the data of its direct child Text nodes (`child_text`): a textarea's raw value — what its
// `defaultValue` is, its newlines as written — a `<title>`'s and a `<script>`'s `text`.
fn child_text_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = crate::node_handle::nid_of(scope, args.get(0));
    let units = id.map_or_else(Vec::new, |id| crate::dom::dom(scope).arena.child_text(id));
    rv.set(crate::dom::utf16_value(scope, &units));
}
// __dom.wholeText(text) -> `whole_text`; __dom.documentTitle(doc) -> `document_title`.
fn whole_text_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = crate::node_handle::nid_of(scope, args.get(0));
    let units = id.map_or_else(Vec::new, |id| crate::dom::dom(scope).arena.whole_text(id));
    rv.set(crate::dom::utf16_value(scope, &units));
}
fn document_title_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = crate::node_handle::nid_of(scope, args.get(0));
    let units = id.map_or_else(Vec::new, |id| crate::dom::dom(scope).arena.document_title(id));
    rv.set(crate::dom::utf16_value(scope, &units));
}

// __dom.selectionApplies(nid, forSelect) -> whether the selection APIs (`select()`, with `forSelect`) apply to the
// control (`selection_applies`).
fn selection_applies_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let for_select = args.get(1).is_true();
    let cid = crate::dom::realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    rv.set_bool(arena.get(id).is_some_and(|n| arena.selection_applies(n, for_select)));
}

// __dom.textSelection(nid, applicableOnly) -> [start, end, direction, set] (`text_selection`), or null where
// `applicableOnly` and the selection APIs do not apply to the control.
fn text_selection_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let applicable_only = args.get(1).is_true();
    let cid = crate::dom::realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    if applicable_only && !arena.get(id).is_some_and(|n| arena.selection_applies(n, false)) {
        return;
    }
    let (sel, set) = arena.text_selection(id);
    let items: [v8::Local<'_, v8::Value>; 4] = [
        v8::Integer::new_from_unsigned(scope, sel.start).into(),
        v8::Integer::new_from_unsigned(scope, sel.end).into(),
        v8::String::new(scope, sel.direction.name()).unwrap().into(),
        v8::Boolean::new(scope, set).into(),
    ];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// __dom.setTextSelection(nid, start, end, direction) -> whether the selection changed (`set_text_selection`).
fn set_text_selection_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let start = args.get(1).uint32_value(scope).unwrap_or(0);
    let end = args.get(2).uint32_value(scope).unwrap_or(0);
    let direction = Direction::parse(&args.get(3).to_rust_string_lossy(scope));
    let cid = crate::dom::realm_id(scope);
    rv.set_bool(crate::dom::realm(scope, cid).set_text_selection(id, start, end, direction));
}

// __dom.rangeTextEdit(nid, replacement, start, end, mode) -> [value, start, end, direction] (`range_text`: the value to write
// and the selection to set after), or `RANGE_TEXT_NOT_APPLICABLE` where the selection APIs do not apply,
// `RANGE_TEXT_INDEX` for a start past the end. `start` and `end` undefined for the selection's.
const RANGE_TEXT_NOT_APPLICABLE: i32 = 1;
const RANGE_TEXT_INDEX: i32 = 2;
fn range_text_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_int32(RANGE_TEXT_NOT_APPLICABLE) };
    let replacement = utf16_arg(scope, args.get(1));
    let range = if args.get(2).is_undefined() {
        None
    } else {
        Some((args.get(2).uint32_value(scope).unwrap_or(0), args.get(3).uint32_value(scope).unwrap_or(0)))
    };
    let mode = if args.get(4).is_undefined() { String::from("preserve") } else { args.get(4).to_rust_string_lossy(scope) };
    let cid = crate::dom::realm_id(scope);
    match crate::dom::realm(scope, cid).range_text(id, &replacement, range, &mode) {
        Ok((value, start, end, direction)) => {
            let items: [v8::Local<'_, v8::Value>; 4] = [
                crate::dom::utf16_value(scope, &value),
                v8::Integer::new_from_unsigned(scope, start).into(),
                v8::Integer::new_from_unsigned(scope, end).into(),
                v8::String::new(scope, direction.name()).unwrap().into(),
            ];
            rv.set(v8::Array::new_with_elements(scope, &items).into());
        }
        Err(RangeTextError::NotApplicable) => rv.set_int32(RANGE_TEXT_NOT_APPLICABLE),
        Err(RangeTextError::Index) => rv.set_int32(RANGE_TEXT_INDEX),
    }
}

// What goes into a control's value of `text`: a textarea's with its newlines normalized (CR LF and CR a LF) — its value
// is never anything else (HTML: its API value is its raw value so normalized; Chrome and Firefox: `setRangeText('1\r\n2')`
// leaves `1\n2`) — any other's as it is.
// …and of text inserted into a single-line control: each line break — CR LF, CR, LF — one space.
pub(crate) fn single_line_text(text: &[u16]) -> std::borrow::Cow<'_, [u16]> {
    if !text.iter().any(|&u| u == 0x0A || u == 0x0D) {
        return std::borrow::Cow::Borrowed(text);
    }
    let lines = crate::validity::normalize_newlines(text.iter().copied());
    std::borrow::Cow::Owned(lines.into_iter().map(|u| if u == 0x0A { 0x20 } else { u }).collect())
}
fn textarea_text(textarea: bool, text: &[u16]) -> std::borrow::Cow<'_, [u16]> {
    if textarea && text.contains(&0x0D) {
        std::borrow::Cow::Owned(crate::validity::normalize_newlines(text.iter().copied()))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::{NodeData, NodeKind};
    use web_atoms::ns;

    fn input(arena: &mut RealmArena, value: &str) -> NodeId {
        let mut n = NodeData::of_kind(NodeKind::Element, Vec::new());
        n.local_name = "input".into();
        n.ns = ns!(html);
        n.attributes = vec![("value".into(), value.into())];
        arena.create(n, None)
    }
    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    // What Chrome's number field holds after each text is typed a key at a time (Playwright, 2026-12-09).
    #[test]
    fn a_number_field_takes_what_chromes_takes() {
        let typed = |keys: &str| {
            let mut text = Vec::new();
            for k in u(keys) {
                text.extend(number_takes(&text, &[k], &[]));
            }
            String::from_utf16(&text).unwrap()
        };
        for (keys, held) in [
            ("1-", "1-"), ("--1", "--1"), ("1-+", "1-+"), ("1+e5", "1+e5"), ("1.e", "1.e"),
            ("1e+1+", "1e+1"), ("1.2.3", "1.23"), ("1e5e", "1e5"), ("1e.5", "1e5"), ("1e5.", "1e5"),
            ("-1e+5-2", "-1e+52"), ("1e+-", "1e+"), ("abc", ""), ("1x", "1"), ("－３．５", "-3.5"), ("＋1", "1"), (" 1", "1"), ("1,5", "15"),
        ] {
            assert_eq!(typed(keys), held, "{keys}");
        }
        // (…of a text inserted at once, each character it takes)
        assert_eq!(number_takes(&u("1"), &u("2x"), &[]), u("2"));
        assert_eq!(number_takes(&[], &u("1.5.2"), &[]), u("1.52"));
        assert_eq!(number_takes(&u("1"), &u("."), &u("e5")), u(""));
        // (…and a sign at the start of an exponent's number, or right after an `e` no sign follows)
        assert_eq!(number_takes(&[], &u("-"), &u("1e+1")), u("-"));
        assert_eq!(number_takes(&u("1e"), &u("-"), &u("+1")), u(""));
        assert_eq!(number_takes(&u("1e"), &u("-"), &u("1")), u("-"));
    }

    #[test]
    fn set_and_replace() {
        let mut arena = RealmArena::default();
        let id = input(&mut arena, "hello world");
        assert_eq!(arena.text_selection(id), (TextSelection::default(), false));
        // (…clamped, the start no later than the end; unchanged, no change)
        assert!(arena.set_text_selection(id, 20, 3, Direction::Backward));
        assert_eq!(arena.text_selection(id).0, TextSelection { start: 3, end: 3, direction: Direction::Backward });
        assert!(!arena.set_text_selection(id, 3, 3, Direction::Backward));
        arena.set_text_selection(id, 6, 11, Direction::Forward);
        assert_eq!(arena.range_text(id, &u("there"), None, "select"), Ok((u("hello there"), 6, 11, Direction::Forward)));
        assert_eq!(arena.range_text(id, &u("X"), Some((0, 5)), "preserve"), Ok((u("X world"), 2, 7, Direction::Forward)));
        // (…preserve: a start inside the range to its start, an end inside it to the replacement's end; direction forward)
        arena.set_text_selection(id, 2, 8, Direction::Backward);
        assert_eq!(arena.range_text(id, &u("XYZ"), Some((0, 4)), "preserve"), Ok((u("XYZo world"), 0, 7, Direction::Forward)));
        arena.set_text_selection(id, 2, 3, Direction::Backward);
        assert_eq!(arena.range_text(id, &u("XYZ"), Some((0, 4)), "preserve"), Ok((u("XYZo world"), 0, 3, Direction::Forward)));
        assert_eq!(arena.range_text(id, &u("X"), Some((4, 2)), "end"), Err(RangeTextError::Index));
    }
}

// __dom.typeText(control, text, at) -> [what typing `text` into the control where `at` (`TYPE_*`) says changed (`TYPED_*`
// bits), the text that went in] (`type_text`), null for no control.
fn type_text_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let control = args.get(0);
    let Some(id) = crate::node_handle::nid_of(scope, control) else { return rv.set_null() };
    let text = crate::dom::utf16_arg(scope, args.get(1));
    let at = args.get(2).uint32_value(scope).unwrap_or(TYPE_AT_CARET);
    // (…in the control's realm, whatever realm's code asks: its style state is what the value moves)
    let Some(cid) = crate::dom::dom(scope).arena.get(id).map(|n| n.realm) else { return rv.set_null() };
    let (changed, typed) = crate::dom::realm(scope, cid).type_text(id, &text, at, if at == TYPE_OVER { Part::Command } else { Part::Typing });
    if changed & TYPED_VALUE != 0 {
        crate::node_handle::forget_live_value(scope, control);
    }
    let changed = v8::Integer::new_from_unsigned(scope, changed).into();
    let typed = v8::String::new_from_two_byte(scope, &typed, v8::NewStringType::Normal).map_or_else(|| v8::undefined(scope).into(), Into::into);
    rv.set(v8::Array::new_with_elements(scope, &[changed, typed]).into());
}

// __dom.editControl(control, edit) -> what the editing key `edit` (`EDIT_*`) pressed in the control changed
// (`edit_control`'s `TYPED_*` bits).
fn edit_control_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let control = args.get(0);
    let Some(id) = crate::node_handle::nid_of(scope, control) else { return rv.set_uint32(0) };
    let edit = args.get(1).uint32_value(scope).unwrap_or(u32::MAX);
    let Some(cid) = crate::dom::dom(scope).arena.get(id).map(|n| n.realm) else { return rv.set_uint32(0) };
    let arena = crate::dom::realm(scope, cid);
    let changed = arena.edit_control(id, edit);
    if changed != 0 {
        arena.reveal_later(CaretReveal::Control(id));
    }
    if changed & TYPED_VALUE != 0 {
        crate::node_handle::forget_live_value(scope, control);
    }
    rv.set_uint32(changed);
}

// What the user can undo: the history of edits execCommand's `undo` and `redo` and Control + Z, Control + Shift + Z and
// Control + Y step through. Two kinds, each its own (Firefox; Chrome has one for a document, its text controls' included): a
// text control's, of its value (`ControlStep`), and a document's, of what the edits of its editing hosts changed of the tree
// (`HostStep`) — recorded as the change is made, by whichever algorithm makes it (`Histories::recording`), and made none of
// for what a script changes. A step undone puts back what it took out and takes out what it put in as far as the tree, which
// a script may have changed since, still has the place (Chrome, Firefox: web-platform-tests editing/run/
// undo-redo-after-mutation); and the selection where it was. No spec says what one step is; as Firefox has it — Chrome,
// where they agree —: each command, paste and cut is one, and so is a run of the user's typing, its line breaks included,
// or of deletions, that goes on where the one before left the caret (Chrome ends one at any move of it, back there or not,
// and at a line break). (Measured in Chrome 159 and Firefox 162.)
//
// A page that never edits has no history, and pays a test of that where a node is removed. One that does keeps its last
// `STEPS` steps, and the nodes they put in and took out — until its host leaves its tree, or its document its realm.

use std::collections::VecDeque;

use crate::dom::{realm, NodeId, RealmArena};
use crate::editing_insert::Edit;
use crate::editing_terms::Range;
use crate::node_handle::NodeHandle;
use crate::text_selection::TextSelection;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "editHistory", edit_history);
}

// The most steps a history keeps (Chrome's, and a text control's in both).
const STEPS: usize = 1000;

// What an edit is part of a step as: the user's typing or a deletion, which go on one of the same at the caret that left; a
// command, a step alone; and the two edits `insertHTML` and a paste of markup are (dom-nodes.js `hostFragment`), the
// deletion of what is selected and the markup in its place; and those of a selection dragged from one place to another, which
// are one step (Chrome, Firefox) where one history has both — of two text controls, each its own (Firefox).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Part {
    Typing,
    Deletion,
    Command,
    MarkupDeletion,
    Markup,
    DragOut,
    Drop,
}
impl Part {
    // Whether it goes on the step that ended with `last`.
    fn follows(self, last: Part) -> bool {
        matches!((last, self), (Part::Typing, Part::Typing) | (Part::Deletion, Part::Deletion) | (Part::MarkupDeletion, Part::Markup) | (Part::DragOut, Part::Drop | Part::MarkupDeletion | Part::Markup))
    }
    // …wherever the selection has gone since: nothing of the page's runs between markup's two edits, and a drop's is another place.
    fn follows_anywhere(self, last: Part) -> bool {
        self == Part::Markup || last == Part::DragOut
    }
}

struct History<S> {
    steps: VecDeque<S>,
    // How many of them are done: those past it are undone, for `redo` until the next edit.
    done: usize,
}
impl<S> Default for History<S> {
    fn default() -> Self {
        History { steps: VecDeque::new(), done: 0 }
    }
}
impl<S> History<S> {
    fn has(&self, redo: bool) -> bool {
        if redo { self.done < self.steps.len() } else { self.done > 0 }
    }
    // The step an edit now would go on: the last, none undone.
    fn last(&mut self) -> Option<&mut S> {
        if self.done == self.steps.len() { self.steps.back_mut() } else { None }
    }
    fn push(&mut self, step: S) {
        self.steps.truncate(self.done);
        self.steps.push_back(step);
        if self.steps.len() > STEPS {
            self.steps.pop_front();
        }
        self.done = self.steps.len();
    }
    // The step to undo (`redo`: to do again), which is from then on.
    fn step(&mut self, redo: bool) -> Option<&S> {
        if !self.has(redo) {
            return None;
        }
        self.done = if redo { self.done + 1 } else { self.done - 1 };
        self.steps.get(if redo { self.done - 1 } else { self.done })
    }
}

// Code units of a text replaced: `removed` at `at` by `inserted`.
#[derive(Debug, PartialEq)]
pub(crate) struct TextChange {
    pub(crate) at: usize,
    pub(crate) removed: Vec<u16>,
    pub(crate) inserted: Vec<u16>,
}
impl TextChange {
    // `next`, made after this one, made part of it — or, where the two do not touch, given back.
    fn join(&mut self, next: TextChange) -> Option<TextChange> {
        let (end, next_end) = (self.at + self.inserted.len(), next.at + next.removed.len());
        if next.at > end || next_end < self.at {
            return Some(next);
        }
        // (…what it removed of the text before this one's and after it: that text's own, as it was)
        let TextChange { at, mut removed, inserted } = next;
        let after = removed.split_off(removed.len() - next_end.saturating_sub(end));
        self.removed.extend(after);
        let before = self.at.saturating_sub(at);
        self.removed.splice(..0, removed.drain(..before));
        let (from, to) = (at.saturating_sub(self.at), next_end.min(end).saturating_sub(self.at));
        self.inserted.splice(from..to.max(from), inserted);
        self.at = self.at.min(at);
        None
    }
    // What undoing it, or doing it again, replaces of a text `len` units long, and with what: none past its end.
    fn replaces(&self, redo: bool, len: usize) -> Option<(std::ops::Range<usize>, &[u16])> {
        let (out, back) = if redo { (&self.removed, &self.inserted) } else { (&self.inserted, &self.removed) };
        (self.at <= len).then(|| (self.at..(self.at + out.len()).min(len), &back[..]))
    }
}

struct ControlStep {
    // …more than one where they do not touch: a drag's.
    changes: Vec<TextChange>,
    before: TextSelection,
    after: TextSelection,
    part: Part,
}

// A change of the tree an edit made.
enum Change {
    // `parent`'s children: `removed` taken out and `added` put in their place, between `previous` and `next`.
    Children { parent: NodeId, removed: Vec<NodeId>, added: Vec<NodeId>, previous: Option<NodeId>, next: Option<NodeId> },
    Text(NodeId, TextChange),
    // An attribute's value, none where it was not there: before, after.
    Attribute(NodeId, String, [Option<Vec<u16>>; 2]),
}
struct HostStep {
    host: NodeId,
    changes: Vec<Change>,
    // What holds the nodes the changes put in and took out: one in no tree is put back yet.
    held: Vec<v8::cppgc::Persistent<NodeHandle>>,
    // The selection, its anchor first.
    before: Range,
    after: Range,
    part: Part,
}
impl HostStep {
    fn add(&mut self, changes: Vec<Change>) {
        for change in changes {
            let change = match (self.changes.last_mut(), change) {
                (Some(Change::Text(node, last)), Change::Text(on, next)) if *node == on => match last.join(next) {
                    Some(next) => Change::Text(on, next),
                    None => continue,
                },
                (_, change) => change,
            };
            self.changes.push(change);
        }
    }
}

// The changes an edit under way has made, and what holds their nodes.
#[derive(Default)]
struct Recording {
    changes: Vec<Change>,
    held: Vec<v8::cppgc::Persistent<NodeHandle>>,
    // Where the edit put the selection, where it did.
    after: Option<Range>,
    fires: bool,
}

// The histories of an isolate's text controls and documents, and the edit being recorded.
#[derive(Default)]
pub(crate) struct Histories {
    controls: rustc_hash::FxHashMap<NodeId, History<ControlStep>>,
    documents: rustc_hash::FxHashMap<NodeId, History<HostStep>>,
    recording: Option<Recording>,
}
impl Histories {
    pub(crate) fn forget(&mut self, id: NodeId) {
        self.controls.remove(&id);
        self.documents.remove(&id);
    }
    pub(crate) fn retain(&mut self, keep: impl Fn(&NodeId) -> bool) {
        self.controls.retain(|id, _| keep(id));
        self.documents.retain(|id, _| keep(id));
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.controls.is_empty() && self.documents.is_empty()
    }
    // Whether the text control `id` has a step to undo, or to `redo`.
    pub(crate) fn of_control(&self, id: NodeId, redo: bool) -> bool {
        self.controls.get(&id).is_some_and(|h| h.has(redo))
    }
    // …and the host of the one `doc`'s hosts have.
    pub(crate) fn of_document(&self, doc: NodeId, redo: bool) -> Option<NodeId> {
        let h = self.documents.get(&doc).filter(|h| h.has(redo))?;
        h.steps.get(if redo { h.done } else { h.done - 1 }).map(|s| s.host)
    }
    // No drop follows what was dragged out of its place last.
    pub(crate) fn end_drag(&mut self) {
        let parts = self.controls.values_mut().filter_map(|h| Some(&mut h.steps.back_mut()?.part)).chain(self.documents.values_mut().filter_map(|h| Some(&mut h.steps.back_mut()?.part)));
        parts.filter(|part| **part == Part::DragOut).for_each(|part| *part = Part::Command);
    }
    pub(crate) fn is_recording(&self) -> bool {
        self.recording.is_some()
    }
    // …and whether that edit has changed anything yet.
    pub(crate) fn has_recorded(&self) -> bool {
        self.recording.as_ref().is_some_and(|r| !r.changes.is_empty())
    }
    pub(crate) fn note_attribute(&mut self, element: NodeId, key: &str, old: Option<&[u16]>, new: Option<&[u16]>) {
        if let Some(recording) = self.recording.as_mut().filter(|_| old != new) {
            recording.changes.push(Change::Attribute(element, key.to_owned(), [old, new].map(|v| v.map(<[u16]>::to_vec))));
        }
    }
    // Where the edit being recorded put the selection, and whether its `input` fires.
    pub(crate) fn note_answer(&mut self, after: Option<Range>, fires: bool) {
        if let Some(recording) = &mut self.recording {
            (recording.after, recording.fires) = (after, fires);
        }
    }
}

impl RealmArena {
    // `parent`'s children changed (mutation.rs `record_child_list`): part of the edit being recorded, where one is; and the
    // histories of the hosts and the controls `removed` holds over — one put back begins with none (Chrome, Firefox).
    pub(crate) fn note_children_change(&mut self, parent: NodeId, added: &[NodeId], removed: &[NodeId], siblings: Option<(Option<NodeId>, Option<NodeId>)>) {
        if self.histories.is_recording() {
            let (previous, next) = siblings.unwrap_or_else(|| {
                (added.first().and_then(|&n| self.sibling(n, -1)), added.last().and_then(|&n| self.sibling(n, 1)))
            });
            let held: Vec<_> = added.iter().chain(removed).filter_map(|&n| crate::node_handle::holding(&self.get(n)?.link)).collect();
            if let Some(recording) = &mut self.histories.recording {
                recording.changes.push(Change::Children { parent, removed: removed.to_vec(), added: added.to_vec(), previous, next });
                recording.held.extend(held);
            }
        }
        if removed.is_empty() || self.histories.is_empty() {
            return;
        }
        let mut histories = std::mem::take(&mut self.histories);
        // (…each asked about its ancestors, and those of them alone about `removed` that may be of it: a page empties lists of
        // thousands)
        let gone = |id: NodeId| {
            std::iter::successors(Some(id), |&n| self.shadow_including_parent(n))
                .any(|n| self.shadow_including_parent(n).is_none_or(|p| p == parent) && removed.contains(&n))
        };
        histories.controls.retain(|&id, _| !gone(id));
        histories.documents.retain(|_, history| {
            let mut hosts: Vec<NodeId> = Vec::new();
            for step in &history.steps {
                if !hosts.contains(&step.host) {
                    hosts.push(step.host);
                }
            }
            hosts.retain(|&host| gone(host));
            if !hosts.is_empty() {
                let undone = history.steps.iter().skip(history.done).filter(|s| !hosts.contains(&s.host)).count();
                history.steps.retain(|s| !hosts.contains(&s.host));
                history.done = history.steps.len() - undone;
            }
            !history.steps.is_empty()
        });
        self.histories = histories;
    }

    // …`count` units of the text `node` from `at` about to be replaced by `inserted` (character_data.rs `replace_data`).
    pub(crate) fn note_text_change(&mut self, node: NodeId, at: usize, count: usize, inserted: Vec<u16>) {
        let Some(removed) = self.get(node).map(|n| n.data[at..at + count].to_vec()).filter(|removed| *removed != inserted) else { return };
        if let Some(recording) = &mut self.histories.recording {
            recording.changes.push(Change::Text(node, TextChange { at, removed, inserted }));
        }
    }

    // Whether the deletion markup is about to take the place of, in the document `doc`, took a block away: joined it to
    // another.
    pub(crate) fn markup_joins(&self, doc: NodeId) -> bool {
        let last = self.histories.documents.get(&doc).and_then(|h| h.steps.back().filter(|_| !h.has(true)));
        last.filter(|step| step.part == Part::MarkupDeletion).is_some_and(|step| step.changes.iter().any(|change| match change {
            Change::Children { removed, .. } => removed.iter().any(|&n| self.is_element(n) && crate::editing::inline_level(self, n) == Some(false)),
            _ => false,
        }))
    }

    // The user's change of the text control `id`'s value, `current`: the text `range` of it replaced by `text`, the caret
    // after that — a step of its history, or more of the last where `part` follows that and `selected` is the caret it left.
    // What it changed (text_selection.rs `TYPED_*`).
    pub(crate) fn edit_value(&mut self, id: NodeId, current: Vec<u16>, range: std::ops::Range<usize>, text: &[u16], selected: TextSelection, part: Part) -> u32 {
        let change = TextChange { at: range.start, removed: current[range.clone()].to_vec(), inserted: text.to_vec() };
        let caret = (range.start + text.len()) as u32;
        let mut history = self.histories.controls.remove(&id).unwrap_or_default();
        let changed = self.write_edited(id, current, range, text, TextSelection { start: caret, end: caret, ..Default::default() });
        if !(change.removed.is_empty() && change.inserted.is_empty()) {
            let after = self.text_selection(id).0;
            let follows = |s: &&mut ControlStep| part.follows(s.part) && (part.follows_anywhere(s.part) || (s.after.start, s.after.end) == (selected.start, selected.end));
            match history.last().filter(follows) {
                Some(step) => {
                    step.after = after;
                    step.part = part;
                    let unjoined = match step.changes.last_mut() {
                        Some(last) => last.join(change),
                        None => Some(change),
                    };
                    step.changes.extend(unjoined);
                }
                None => history.push(ControlStep { changes: vec![change], before: selected, after, part }),
            }
        }
        if !history.steps.is_empty() {
            self.histories.controls.insert(id, history);
        }
        changed
    }
    fn write_edited(&mut self, id: NodeId, mut value: Vec<u16>, range: std::ops::Range<usize>, text: &[u16], selection: TextSelection) -> u32 {
        value.splice(range, text.iter().copied());
        let written = self.write_live_value(id, Some(value.into_boxed_slice()));
        let selected = self.set_text_selection(id, selection.start, selection.end, selection.direction);
        (if written { crate::text_selection::TYPED_VALUE } else { 0 }) | (if selected { crate::text_selection::TYPED_SELECTION } else { 0 })
    }
    // The text control `id`'s last step undone, or its last undone one done again (`redo`): what that changed, none for no
    // step.
    pub(crate) fn step_control(&mut self, id: NodeId, redo: bool) -> Option<u32> {
        let mut value = self.get(id).map(|n| self.relevant_value(n))?;
        let mut history = self.histories.controls.remove(&id)?;
        let changed = history.step(redo).map(|step| {
            for k in 0..step.changes.len() {
                let change = &step.changes[if redo { k } else { step.changes.len() - 1 - k }];
                if let Some((range, text)) = change.replaces(redo, value.len()) {
                    value.splice(range, text.iter().copied());
                }
            }
            self.write_edited(id, value, 0..0, &[], if redo { step.after } else { step.before })
        });
        self.histories.controls.insert(id, history);
        changed
    }
}

// An edit of the editing host the selection from `anchor` to `focus` edits (editing.rs `selection_host`), recorded: a step
// of its document's history, or more of the last where `part` follows that and the selection is the caret it left. (…markup's
// wherever that is: nothing of the page's runs between the two)
pub(crate) fn recorded<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>, (anchor, focus): Range, part: Part, edit: impl FnOnce(&mut v8::PinScope<'s, 'i>)) {
    let Some((host, _)) = crate::editing::selection_host(&crate::dom::dom(scope).arena, anchor, focus) else { return edit(scope) };
    let doc = crate::dom::node_document(scope, host);
    crate::dom::dom(scope).arena.histories.recording = Some(Recording::default());
    edit(scope);
    let histories = &mut crate::dom::dom(scope).arena.histories;
    let (Some(mut recording), Some(doc)) = (histories.recording.take(), doc) else { return };
    let after = recording.after.unwrap_or((anchor, focus));
    match histories.documents.get_mut(&doc).and_then(History::last) {
        Some(last) if part.follows(last.part) && if part.follows_anywhere(last.part) { last.part == Part::DragOut || last.host == host } else { last.host == host && last.after == (anchor, focus) } => {
            if !recording.changes.is_empty() {
                last.add(recording.changes);
                last.held.append(&mut recording.held);
                (last.after, last.part) = (after, part);
            }
            return;
        }
        // (…a deletion with no markup in its place, over)
        Some(last) if last.part == Part::MarkupDeletion => last.part = Part::Command,
        _ => {}
    }
    // (…a command that changed nothing and says it did: Chrome's `justifyLeft`, which Firefox makes a change of)
    if !recording.changes.is_empty() || (part == Part::Command && recording.fires) {
        let mut step = HostStep { host, changes: Vec::new(), held: recording.held, before: (anchor, focus), after, part };
        step.add(recording.changes);
        histories.documents.entry(doc).or_default().push(step);
    }
}

// __dom.editHistory(documentNid, redo, steps) -> what `editCommand` answers (editing_commands.rs), or undefined for no such
// step: the document's last step undone, or its last undone one done again, and the selection where it was before it, or
// after it (Chrome, Firefox) — left where it is where that place is out of the document now.
fn edit_history(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(doc), redo) = (crate::dom::nid_arg(scope, &args, 0), args.get(1).is_true()) else { return };
    let Ok(steps) = v8::Local::<v8::Array>::try_from(args.get(2)) else { return };
    let steps = v8::Local::new(scope, steps);
    let caller = crate::dom::realm_id(scope);
    // (…out of the arena while it is undone, whose changes are none of its own)
    let Some(mut history) = crate::dom::dom(scope).arena.histories.documents.remove(&doc) else { return };
    if let Some(step) = history.step(redo) {
        if let Some(cid) = crate::dom::dom(scope).arena.get(step.host).map(|n| n.realm) {
            crate::cloning::begin_clone(scope);
            let (mut changes, mut copies, mut written, mut held) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            let mut edit = Edit { cid, caller, steps, host: step.host, changes: &mut changes, copies: &mut copies, written: &mut written, held: &mut held };
            // (…None where a page's exception ended it: what it changed finished all the same)
            let _ = if redo {
                step.changes.iter().try_for_each(|change| edit.redo(scope, change))
            } else {
                step.changes.iter().rev().try_for_each(|change| edit.undo(scope, change))
            };
            crate::dom::dom(scope).arena.document_states.set_overrides(doc, Default::default());
            let (anchor, focus) = if redo { step.after } else { step.before };
            let caret = crate::editing_commands::Caret::selecting(&crate::dom::dom(scope).arena, doc, anchor, focus);
            crate::editing_commands::answer_edit(scope, &mut rv, cid, true, None, caret, &written, &copies, &changes, held);
        }
    }
    crate::dom::dom(scope).arena.histories.documents.insert(doc, history);
}
impl Edit<'_, '_> {
    fn undo(&mut self, scope: &mut v8::PinScope<'_, '_>, change: &Change) -> Option<()> {
        match change {
            Change::Children { parent, removed, added, previous, next } => self.exchange(scope, *parent, added, removed, (*previous, *next)),
            Change::Text(node, change) => self.replace_text(scope, *node, change, false),
            Change::Attribute(element, key, [old, _]) => self.put_attribute(scope, *element, key, old.as_deref()),
        }
    }
    fn redo(&mut self, scope: &mut v8::PinScope<'_, '_>, change: &Change) -> Option<()> {
        match change {
            Change::Children { parent, removed, added, previous, next } => self.exchange(scope, *parent, removed, added, (*previous, *next)),
            Change::Text(node, change) => self.replace_text(scope, *node, change, true),
            Change::Attribute(element, key, [_, new]) => self.put_attribute(scope, *element, key, new.as_deref()),
        }
    }
    // `out` taken out of wherever they are now, and `back` put in `parent` between the siblings `between`: before the next
    // where it is there yet, at the end where there was none, else after the previous, else — there was none — first; and
    // nowhere where neither is there any more, or the parent is in one of them now.
    fn exchange(&mut self, scope: &mut v8::PinScope<'_, '_>, parent: NodeId, out: &[NodeId], back: &[NodeId], between: (Option<NodeId>, Option<NodeId>)) -> Option<()> {
        for &node in out {
            if realm(scope, self.cid).parent_of(node).is_some() {
                self.remove(scope, node)?;
            }
        }
        let arena = realm(scope, self.cid);
        if back.is_empty() || arena.get(parent).is_none() {
            return Some(());
        }
        let back: Vec<NodeId> = back.iter().copied().filter(|&n| arena.get(n).is_some() && !arena.shadow_including_ancestor(n, parent)).collect();
        let there = |n: &NodeId| arena.parent_of(*n) == Some(parent) && !back.contains(n);
        let before = match between {
            (_, Some(next)) if there(&next) => Some(next),
            (_, None) => None,
            (Some(previous), _) if there(&previous) => arena.sibling(previous, 1),
            (None, _) => arena.get(parent).and_then(|p| p.children.first().copied()),
            _ => return Some(()),
        };
        self.move_before(scope, parent, &back, before)
    }
    // (…a text a script emptied or shortened since: what is left of the place)
    fn replace_text(&mut self, scope: &mut v8::PinScope<'_, '_>, node: NodeId, change: &TextChange, redo: bool) -> Option<()> {
        let len = realm(scope, self.cid).get(node).map(|n| n.data.len());
        match len.and_then(|len| change.replaces(redo, len)) {
            Some((range, text)) => self.replace_data(scope, node, range.start, range.len(), text),
            None => Some(()),
        }
    }
    fn put_attribute(&mut self, scope: &mut v8::PinScope<'_, '_>, element: NodeId, key: &str, value: Option<&[u16]>) -> Option<()> {
        self.set_attribute(scope, element, key, value);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(at: usize, removed: &str, inserted: &str) -> TextChange {
        TextChange { at, removed: removed.encode_utf16().collect(), inserted: inserted.encode_utf16().collect() }
    }
    fn joined(mut first: TextChange, next: TextChange) -> Option<TextChange> {
        first.join(next).is_none().then_some(first)
    }

    #[test]
    fn joins_changes_that_touch() {
        // Typing on.
        assert_eq!(joined(change(2, "", "a"), change(3, "", "b")), Some(change(2, "", "ab")));
        // Backspaces, then deletions forward.
        assert_eq!(joined(change(2, "c", ""), change(1, "b", "")), Some(change(1, "bc", "")));
        assert_eq!(joined(change(2, "c", ""), change(2, "d", "")), Some(change(2, "cd", "")));
        // What was put in replaced in part, with text either side of it.
        assert_eq!(joined(change(2, "x", "abc"), change(3, "b", "Z")), Some(change(2, "x", "aZc")));
        assert_eq!(joined(change(2, "x", "abc"), change(1, "1abc6", "Z")), Some(change(1, "1x6", "Z")));
        assert_eq!(joined(change(2, "x", "abc"), change(4, "c6", "")), Some(change(2, "x6", "ab")));
        assert_eq!(joined(change(2, "x", "abc"), change(0, "01a", "")), Some(change(0, "01x", "bc")));
        // Apart.
        assert_eq!(joined(change(2, "", "a"), change(4, "", "b")), None);
        assert_eq!(joined(change(2, "", "a"), change(0, "0", "")), None);
    }

    #[test]
    fn steps_back_and_on() {
        let mut history = History::default();
        for k in 0..STEPS + 2 {
            history.push(k);
        }
        assert_eq!((history.steps.len(), history.step(false).copied(), history.step(false).copied()), (STEPS, Some(STEPS + 1), Some(STEPS)));
        assert_eq!((history.last().is_none(), history.step(true).copied()), (true, Some(STEPS)));
        // An edit forgets what was undone.
        history.push(0);
        assert_eq!((history.has(true), history.step(false).copied(), history.step(false).copied()), (false, Some(0), Some(STEPS)));
    }
}

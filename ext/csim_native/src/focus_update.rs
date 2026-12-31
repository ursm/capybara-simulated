// The focus model's steps (HTML §6.6.4-6.6.7) — which focusable area has the focus, and how it moves: the FOCUSING
// STEPS (`focus()`, a click, Tab, autofocus, a dialog's or a popover's focusing steps, `window.focus()`), the
// UNFOCUSING STEPS (`blur()`), and the FOCUS UPDATE STEPS both run over FOCUS CHAINS — a focusable area, its document, the
// document's container, that one's document, … up to the top-level traversable's document — blurring the old chain
// where it parts from the new and focusing the new; the rendering update's FOCUS FIXUP, and its "flush autofocus
// candidates". What is focusable, and the sequential order, are focus.rs's.
//
// The state is the engine's: each document's FOCUSED AREA (its realm's `focus`, the element carrying STATE_FOCUSED — none
// for its viewport), and which child navigable each document's focus went into and which window has system focus
// (navigables.rs `focused_child`, `system_focus`). The steps run here and call the bindings for what a script observes
// (dom-nodes.js): `focusLost` (a text control's pending `change`, then `blur` and `focusout`), `focusGained` (an editing
// host's caret, then `focus` and `focusin`) and `windowFocusEvent` (a Window's `blur` / `focus`) — each fired in the
// realm of what it is fired at — and `focusChanged`, the host told the focus chain moved (`WindowClient.focused`).

use crate::dom::{NodeId, NodeKind, RealmArena, STATE_FOCUSED};

// An entry of a focus chain: an element (a focusable area, or the container of a child navigable), a document's
// viewport (a focusable area whose DOM anchor is its document), or a document — whose events are its Window's.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Entry {
    Element(NodeId),
    Viewport(i32),
    Document(i32),
}

impl RealmArena {
    // The realm whose document `id` is in — none for a node of a document no realm shows (a DOMParser's), or of none.
    pub(crate) fn document_realm_of(&self, id: NodeId) -> Option<i32> {
        let root = self.shadow_including_root(id);
        let d = self.get(root).filter(|d| d.kind == NodeKind::Document)?;
        (self.realm_document(d.realm) == Some(root)).then_some(d.realm)
    }

    // The focus chain of `area` (HTML "focus chain"): it, its document, and on up through each child navigable's
    // container — "If currentObject is a focusable area, then set currentObject to currentObject's DOM anchor's node
    // document. Otherwise, if currentObject is a Document whose node navigable's parent is non-null, then set
    // currentObject to currentObject's node navigable's parent" (its container, the parent's focusable area of it).
    pub(crate) fn focus_chain_of(&self, area: Entry) -> Vec<Entry> {
        let mut realm = match area {
            Entry::Element(el) => match self.document_realm_of(el) {
                Some(realm) => realm,
                None => return vec![area],
            },
            Entry::Viewport(realm) | Entry::Document(realm) => realm,
        };
        let mut chain = vec![area];
        if area != Entry::Document(realm) {
            chain.push(Entry::Document(realm));
        }
        for _ in 0..crate::navigables::MAX_NESTING {
            let Some(container) = self.live_container(realm).filter(|&c| self.frame_realm(c) == Some(realm)) else { break };
            let Some(parent) = self.document_realm_of(container) else { break };
            chain.push(Entry::Element(container));
            chain.push(Entry::Document(parent));
            realm = parent;
        }
        chain
    }

    // The currently focused area of the top-level traversable whose document is realm `top`'s: none where it has not the
    // system focus ("If traversable does not have system focus, then return null"); else down each document's focused
    // area that is a child navigable's container to its document (navigables.rs `focus_chain`), that document's focused
    // area — its viewport where it has none.
    pub(crate) fn currently_focused_area(&self, top: i32) -> Option<Entry> {
        let chain = self.focus_chain();
        if chain.first() != Some(&top) {
            return None;
        }
        let realm = *chain.last()?;
        let focused = self.realm_state(realm).and_then(|st| st.focus).filter(|&f| self.document_realm_of(f) == Some(realm));
        Some(focused.map_or(Entry::Viewport(realm), Entry::Element))
    }
    // …and its focus chain (HTML "current focus chain of a top-level traversable"), empty for none.
    pub(crate) fn current_focus_chain(&self, top: i32) -> Vec<Entry> {
        self.currently_focused_area(top).map_or_else(Vec::new, |area| self.focus_chain_of(area))
    }
    // …and the area the traversable would have focused, its documents' as they stand, whether or not it has the system
    // focus (navigables.rs `window_focus_chain`).
    fn window_focused_area(&self, top: i32) -> Option<Entry> {
        let realm = *self.window_focus_chain(top).last()?;
        let focused = self.realm_state(realm).and_then(|st| st.focus).filter(|&f| self.document_realm_of(f) == Some(realm));
        Some(focused.map_or(Entry::Viewport(realm), Entry::Element))
    }

    // The area realm `realm`'s document kept as the focus left it, down a kept container to what its frame's document
    // kept, as the focus chain goes — its viewport where it kept none.
    fn kept_area(&self, realm: i32) -> Entry {
        let (mut at, mut kept) = (realm, None);
        for _ in 0..crate::navigables::MAX_NESTING {
            kept = self.realm_state(at).and_then(|st| st.focus).filter(|&f| self.document_realm_of(f) == Some(at));
            match kept.and_then(|f| crate::focus::child_document_realm(self, f)) {
                Some(child) => at = child,
                None => break,
            }
        }
        kept.map_or(Entry::Viewport(at), Entry::Element)
    }

    // …and as its window's `focus()` finds it: an element of its own, else its viewport, the focus kept in a frame of it let go
    // of by each document down to there.
    fn own_area(&mut self, realm: i32) -> Entry {
        let kept = self.kept_area(realm);
        if self.entry_realm(kept) == Some(realm) {
            return kept;
        }
        let mut at = Some(realm);
        while let Some(document) = at {
            let focus = self.realm_state(document).and_then(|st| st.focus);
            at = focus.and_then(|f| crate::focus::child_document_realm(self, f));
            self.designate(document, None);
        }
        Entry::Viewport(realm)
    }

    // The realm of the document `entry` is of.
    fn entry_realm(&self, entry: Entry) -> Option<i32> {
        match entry {
            Entry::Element(el) => self.document_realm_of(el),
            Entry::Viewport(realm) | Entry::Document(realm) => Some(realm),
        }
    }

    // Designate `area` (an element, or none: the viewport) as the focused area of realm `realm`'s document.
    fn designate(&mut self, realm: i32, area: Option<NodeId>) {
        let arena = self.enter(realm);
        let prev = arena.focus;
        if prev == area {
            return;
        }
        arena.focus_moved = true;
        if let Some(p) = prev {
            let bits = arena.get(p).map_or(0, |n| n.state);
            arena.set_state(p, bits & !STATE_FOCUSED);
        }
        if let Some(a) = area {
            let bits = arena.get(a).map_or(0, |n| n.state);
            arena.set_state(a, bits | STATE_FOCUSED);
        }
    }

    // `:focus-visible` latched as `el` is focused, in its realm: shown unless the focus is a pointer's — a press that
    // focused an element, a label's control a click focused, or a script's after one (a press on what takes no focus
    // leaves none: `press_focus`) — a text entry showing its ring all the same (element_state.rs `is_focus_visible`)
    // (Chrome and Firefox, measured 2026-11-27: a script's focus after a click on a button or a text field shows none,
    // after a click on the page's background one; Selectors 4's heuristics).
    pub(crate) fn latch_focus_ring(&mut self, el: NodeId) {
        let Some(realm) = self.document_realm_of(el) else { return };
        let arena = self.enter(realm);
        let ring = if arena.pointer_modality { crate::dom::RING_POINTER } else { crate::dom::RING_SHOWN };
        arena.set_focus_ring(ring);
    }
    // …and the user's keyboard input in the realm entered: what is focused there shows its ring from now on ("If the user
    // interacts with the page via keyboard, the currently focused element should match :focus-visible"; Chrome, a Shift
    // pressed at a button a click focused) — but a key pressed with Control, Alt or Meta, or one of those, a shortcut's,
    // which shows none (WPT css/selectors focus-visible-012; Firefox shows none for a Shift either).
    pub(crate) fn keyboard_modality(&mut self) {
        self.pointer_modality = false;
        self.set_focus_ring(crate::dom::RING_SHOWN);
    }
    // …that input a key `key` pressed with `held` (keys.rs bits) at what is focused in realm `realm`: the ring shown there,
    // where it is no shortcut's.
    pub(crate) fn key_pressed(&mut self, realm: i32, key: &[u16], held: u32) {
        let shortcut = held & (crate::keys::CTRL | crate::keys::ALT | crate::keys::META) != 0
            || ["Control", "Alt", "Meta"].iter().any(|m| key.iter().copied().eq(m.encode_utf16()));
        if shortcut {
            return;
        }
        let cur = self.cur();
        self.enter(realm).keyboard_modality();
        self.enter(cur);
    }
}

// What the focusing steps take: an element (a focusable area, or one standing for one) or a document's viewport.
#[derive(Clone, Copy)]
pub(crate) enum Target {
    Element(NodeId),
    Viewport(i32),
}

// Who runs them: the user (a press, a key, the driver's own focusing) — whose focusing gives the system focus to the
// window it is in, as a window manager gives it to the window clicked or typed into — or a script (`focus()`, a dialog's
// or a popover's steps, autofocus, a fragment), which moves the focus within its window and takes no system focus from
// another (Firefox, measured 2026-11-27: an opener's `focus()` of an element of its pop-up leaves the system focus with
// the opener; HTML's window.focus() "may" raise the window, the focusing steps say nothing of it).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum By {
    User,
    // (…by a key that goes to it, Tab or its access key: an `<input>`'s text is selected as it is focused — Chrome, Firefox)
    Key,
    Script,
}

// HTML "focusing steps" for `target`: an element that is no focusable area replaced by the one it stands for (focus.rs
// `focus_target`: a delegating shadow host's, a label's control) — nothing where there is none — a navigable container
// by its content navigable's document (its viewport), then nothing where that is already the currently focused area of
// its top-level traversable ("If new focus target is the currently focused area of a top-level traversable, then
// return"), else the focus update steps from its top-level traversable's current focus chain to the new one. The area
// focused, where the steps ran to their end (None: a script was terminated).
pub(crate) fn focusing_steps(scope: &mut v8::PinScope<'_, '_>, target: Target, by: By) -> Option<Option<Entry>> {
    let (area, asked) = match target {
        Target::Element(el) => {
            let Some(found) = crate::focus::focus_target_of(scope, el)? else { return Some(None) };
            let arena = &crate::dom::dom(scope).arena;
            match crate::focus::child_document_realm(arena, found) {
                Some(child) => (Entry::Viewport(child), Some(found)),
                None => (Entry::Element(found), None),
            }
        },
        Target::Viewport(realm) => (Entry::Viewport(realm), None),
    };
    let arena = &mut crate::dom::dom(scope).arena;
    let Some(realm) = arena.entry_realm(area) else { return Some(None) };
    let top = arena.top_level_realm(realm);
    // (…a script's in a window that has not the system focus — while another has it — that window's own chain)
    let system_chain = arena.focus_chain();
    let system = by != By::Script || system_chain.is_empty() || system_chain.first() == Some(&top);
    let current = if system { arena.currently_focused_area(top) } else { arena.window_focused_area(top) };
    if current == Some(area) {
        // (…a keyboard's re-interaction latches its ring again: `send_keys` to the focused element — a script's focus of
        // it changes nothing of it, Chrome)
        if let (Entry::Element(el), By::User | By::Key) = (area, by) {
            arena.latch_focus_ring(el);
        }
        return Some(Some(area));
    }
    let old = current.map_or_else(Vec::new, |c| arena.focus_chain_of(c));
    let new = arena.focus_chain_of(area);
    focus_update(scope, old, new, Some(area), asked, system, by == By::Key)?;
    // (…a ring or a caret to be shown, or no more: a rendering update, whose look at what is under the pointer finds what a `:focus`
    // rule moved, or the dialog shown — Firefox 162 for any move of the focus, Chrome 159 for all but some, a button's `blur()`,
    // 2026-12-29)
    crate::pointer::owe_look(scope, realm);
    Some(Some(area))
}

// HTML "unfocusing steps" for `el` (`blur()`): a shadow host delegating focus whose shadow tree holds the currently
// focused area is that area; nothing where it is inert or no entry of its top-level traversable's current focus chain;
// else the focusing steps for its document's viewport: a frame an element of which is blurred keeps the focus, on its
// viewport, the next Tab going on in it. (HTML's steps focus the top-level document's viewport, out of every navigable the
// element is in; Chrome 159 and Firefox 162 both keep it in the element's.)
pub(crate) fn unfocusing_steps(scope: &mut v8::PinScope<'_, '_>, el: NodeId) -> Option<()> {
    let arena = &crate::dom::dom(scope).arena;
    let Some(realm) = arena.document_realm_of(el) else { return Some(()) };
    let top = arena.top_level_realm(realm);
    let chain = arena.current_focus_chain(top);
    let mut target = el;
    if let Some(Entry::Element(focused)) = chain.first() {
        let root = arena.get(el).and_then(|n| n.shadow_root);
        if root.is_some_and(|r| arena.get(r).is_some_and(|r| r.shadow_is(crate::dom::SHADOW_DELEGATES_FOCUS)) && arena.shadow_including_ancestor(r, *focused)) {
            target = *focused;
        }
    }
    if arena.is_inert(target) || !chain.contains(&Entry::Element(target)) {
        return Some(());
    }
    focusing_steps(scope, Target::Viewport(realm), By::Script).map(drop)
}

// `el` no more the element being activated (`:active`), where it is: the focus or the key that held it let go of it.
pub(crate) fn deactivate(arena: &mut RealmArena, el: NodeId) {
    let Some(realm) = arena.document_realm_of(el) else { return };
    let cur = arena.cur();
    let arena = arena.enter(realm);
    if arena.active == Some(el) {
        crate::pointer::set_active(arena, None);
    }
    arena.enter(cur);
}

// HTML "focus update steps" from `old` to `new` (`target`: the new focus target, none where the focus leaves the
// top-level traversable for the user agent's own controls):
//
//   "If the last entry in old chain and the last entry in new chain are the same, pop the last entry from old chain and
//   the last entry from new chain and redo this step. For each entry entry in old chain, in order: … If entry is an
//   element, let blur event target be entry. If entry is a Document object, let blur event target be that Document
//   object's relevant global object. … For each entry entry in new chain, in reverse order: If entry is a focusable
//   area, and the focused area of the document is not entry: … Designate entry as the focused area of the document. If
//   entry is an element, let focus event target be entry. If entry is a Document object, let focus event target be that
//   Document object's relevant global object."
//
// An element of the old chain loses its place as its document's focused area BEFORE its blur — `document.activeElement`
// is the body, and `:focus` matches nothing, while its blur and focusout run — a document the focus leaves for another
// of its traversable's included: HTML designates the new chain's areas and says nothing of the old's, and Chrome and
// Firefox both empty them (measured 2026-11-27: an element blurred in a frame leaves the frame's `activeElement` its
// body). Only the system focus leaving the traversable altogether (no new chain) leaves each document its area, as a
// window deactivated keeps its focused element (`window_loses_system_focus`). It makes the steps re-entrant: a listener that moves the focus finds
// nothing to blur again, and its focusing steps own the result (Discourse's ProseMirror alt text: `onBlur → … →
// view.focus()`), the rest of these left unrun; likewise a `focus` listener's own move ends them before `focusin`
// (Chrome, Firefox). The focus chain moves as the first Window is told (`commit`), so `document.hasFocus()` answers for
// the new one in every Window's `blur` and `focus` (Chrome, Firefox); a window that loses the system focus to the new
// one's has what is focused in it, and its Window, blurred then (HTML's "platform-specific conventions"). A script's
// focus in a window without the system focus (`system` false) moves it in that window alone: no Window event, the
// system focus where it was.
//
// Chrome 159 and Firefox 162 both part from the steps over navigables (measured 2026-12-28), and these with them:
//
// - One Window has the focus, that of the document the focused area is in: it hears `blur` as the focus goes into a frame of
//   its document, `focus` as it comes back, and the Windows between the two hear nothing. HTML's hears `blur` only where its
//   document leaves the chain, and each one's joining it hears `focus`. (`document.hasFocus()` is HTML's, every document's
//   on the chain — and so `document.activeElement` in that `blur` is the frame the focus went into, as Chrome has it and
//   the pages that count the clicks into a frame ask; Firefox's is the body still.)
// - A container hears nothing as the focus goes into what it contains, or out of it, and is no event's `relatedTarget`. It
//   does where it is what was focused, `iframe.focus()` (`asked`) from outside it: Chrome's and HTML's, Firefox firing none
//   there either; then it hears its `blur` as well once the focus leaves it (`container_focused`), wherever in it that went
//   meanwhile. (Focused with the focus in it already, it is on both chains: nothing, HTML's and Firefox's.)
fn focus_update(scope: &mut v8::PinScope<'_, '_>, mut old: Vec<Entry>, mut new: Vec<Entry>, target: Option<Entry>, asked: Option<NodeId>, system: bool, by_key: bool) -> Option<()> {
    let arena = &mut crate::dom::dom(scope).arena;
    arena.focus_updates = arena.focus_updates.wrapping_add(1);
    let update = arena.focus_updates;
    let documents = |chain: &[Entry]| chain.iter().filter_map(|e| if let Entry::Document(r) = *e { Some(r) } else { None }).collect();
    let moves = Moves { old_docs: documents(&old), new_docs: documents(&new), system_before: arena.focus_chain(), asked, system };
    while !old.is_empty() && old.last() == new.last() {
        old.pop();
        new.pop();
    }
    let related = |arena: &RealmArena, chain: &[Entry], joining: bool| match *chain.last()? {
        Entry::Element(el) if chain.len() == 1 || moves.hears(arena, el, joining) => Some(el),
        _ => None,
    };
    let (leaving, joining) = (related(arena, &old, false), related(arena, &new, true));
    let (related_blur, related_focus) = (leaving.and(joining), joining.and(leaving));
    let mut committed = false;
    for (k, &entry) in old.iter().enumerate() {
        if k > 0 && !committed {
            committed = true;
            commit(scope, &moves, &new)?;
            // (…a Window's listener moved the focus itself: its focusing steps own the result)
            if crate::dom::dom(scope).arena.focus_updates != update {
                return Some(());
            }
        }
        let Entry::Element(el) = entry else { continue };
        let arena = &mut crate::dom::dom(scope).arena;
        let hears = k == 0 || moves.hears(arena, el, false);
        if let Some(realm) = arena.document_realm_of(el).filter(|_| !moves.new_docs.is_empty()) {
            if arena.realm_state(realm).and_then(|st| st.focus) == Some(el) {
                arena.designate(realm, None);
            }
        }
        // (…nor is it `:active`, pressed or its Space held as it loses the focus: Chrome, Firefox)
        deactivate(arena, el);
        if hears {
            let related = if k + 1 == old.len() { related_blur } else { None };
            fire_focus_event(scope, "focusLost", el, related)?;
            if crate::dom::dom(scope).arena.focus_updates != update {
                return Some(());
            }
        }
    }
    if !committed {
        commit(scope, &moves, &new)?;
        if crate::dom::dom(scope).arena.focus_updates != update {
            return Some(());
        }
    }
    for (k, &entry) in new.iter().enumerate().rev() {
        if k == 0 && system {
            if let Some(&realm) = moves.new_docs.first() {
                tell_window(scope, realm, true)?;
            }
            if crate::dom::dom(scope).arena.focus_updates != update {
                return Some(());
            }
        }
        match entry {
            Entry::Element(el) => {
                let arena = &mut crate::dom::dom(scope).arena;
                let Some(realm) = arena.document_realm_of(el) else { continue };
                arena.designate(realm, Some(el));
                if target == Some(entry) {
                    // (…a text control's `change` armed for its blur, and its ring latched)
                    arena.enter(realm).change_armed(el);
                    arena.latch_focus_ring(el);
                }
                if by_key {
                    arena.enter_text(el);
                }
                let selects = by_key && arena.get(el).is_some_and(|n| n.is_html_named("input") && arena.selection_applies(n, true));
                if k > 0 && !moves.hears(arena, el, true) {
                    continue;
                }
                let related = if k + 1 == new.len() { related_focus } else { None };
                if selects {
                    let control = crate::dom::node_value(scope, Some(el));
                    crate::dom::call_host_step(scope, "selectText", &[control])?;
                }
                fire_focus_event(scope, "focusGained", el, related)?;
                if crate::dom::dom(scope).arena.focus_updates != update {
                    return Some(());
                }
                fire_focus_event(scope, "focusIn", el, related)?;
            },
            Entry::Viewport(realm) => crate::dom::dom(scope).arena.designate(realm, None),
            Entry::Document(_) => {},
        }
        if crate::dom::dom(scope).arena.focus_updates != update {
            return Some(());
        }
    }
    Some(())
}

// The focus update steps' own: the documents of the two chains, innermost first, the system's focus chain before them, the
// container that is what was focused, and whether the system focus moves.
struct Moves {
    old_docs: Vec<i32>,
    new_docs: Vec<i32>,
    system_before: Vec<i32>,
    asked: Option<NodeId>,
    system: bool,
}

impl Moves {
    // Whether container `el` hears the focus come (`joining`) or go: where it is what was focused.
    fn hears(&self, arena: &RealmArena, el: NodeId, joining: bool) -> bool {
        if joining {
            return self.asked == Some(el);
        }
        arena.document_realm_of(el).and_then(|r| arena.realm_state(r)).is_some_and(|st| st.container_focused == Some(el))
    }
}

// The focus chain moved to the new one's documents (navigables.rs `set_focused_realm`; the system focus with it where
// `system`), each container on the way (`new`) its document's focused area, or out of the top-level traversable
// (`lose_system_focus`) — the host told where that moved the chain, and the Window that had the focus blurred, another
// window that lost the system focus too, whose listeners' own moves of the focus in it are none of these steps'.
fn commit(scope: &mut v8::PinScope<'_, '_>, moves: &Moves, new: &[Entry]) -> Option<()> {
    let arena = &mut crate::dom::dom(scope).arena;
    let changed = match moves.new_docs.first() {
        Some(&realm) => arena.set_focused_realm(realm, moves.system),
        None => arena.lose_system_focus(),
    };
    for entry in new.iter().skip(1) {
        let Entry::Element(el) = *entry else { continue };
        let Some(realm) = arena.document_realm_of(el) else { continue };
        arena.designate(realm, Some(el));
        arena.enter(realm).container_focused = moves.asked.filter(|&asked| asked == el);
    }
    let (from, to) = (moves.old_docs.first().copied(), moves.new_docs.first().copied());
    // (…the Windows the focus comes to and by yet to hear of it: where a listener moves it on before, or the frame it is in
    // goes, they never had it)
    if moves.system && to != from {
        for &realm in moves.new_docs.iter().filter(|&&r| Some(r) != from) {
            arena.enter(realm).window_blurred = true;
        }
    }
    if changed {
        let other = moves.system_before.last().copied().filter(|r| !moves.old_docs.contains(r) && !moves.new_docs.contains(r));
        if let Some(realm) = other {
            let (update, chain) = (arena.focus_updates, arena.focus_chain());
            window_loses_system_focus(scope, realm)?;
            let arena = &mut crate::dom::dom(scope).arena;
            if arena.focus_chain() == chain {
                arena.focus_updates = update;
            }
        }
        crate::dom::call_host_step(scope, "focusChanged", &[])?;
    }
    let Some(realm) = from.filter(|_| moves.system && to != from) else { return Some(()) };
    let outer = crate::dom::dom(scope).arena.window_blurring.replace(realm);
    let told = tell_window(scope, realm, false);
    crate::dom::dom(scope).arena.window_blurring = outer;
    told
}

// A window deactivated, realm `realm`'s document the one the focus was in, the focus chain moved from it already
// (`document.hasFocus()` false, `:focus` matching nothing): the element focused loses the focus — its pending `change`, its
// `blur` and `focusout`, no `relatedTarget` — but stays its document's focused area, `document.activeElement` still, and
// then its Window. As the window has the focus back they hear `focus` the other way round, the Window first. (Chrome 159 and
// Firefox 162, 2026-12-28.)
fn window_loses_system_focus(scope: &mut v8::PinScope<'_, '_>, realm: i32) -> Option<()> {
    let arena = &mut crate::dom::dom(scope).arena;
    if let Some(el) = arena.realm_state(realm).and_then(|st| st.focus).filter(|&f| arena.document_realm_of(f) == Some(realm)) {
        deactivate(arena, el);
        fire_focus_event(scope, "focusLost", el, None)?;
    }
    tell_window(scope, realm, false)
}

// Realm `realm`'s Window told that it has the focus, or has it no more, where that is news to it: one whose frame was
// removed with the focus in it hears that it has it back as the focus next moves (Chrome; Firefox as it is removed).
fn tell_window(scope: &mut v8::PinScope<'_, '_>, realm: i32, focused: bool) -> Option<()> {
    let state = crate::dom::dom(scope).arena.enter(realm);
    if state.window_blurred != focused {
        return Some(());
    }
    state.window_blurred = !focused;
    window_focus_event(scope, realm, if focused { "focus" } else { "blur" })
}

fn fire_focus_event(scope: &mut v8::PinScope<'_, '_>, step: &str, el: NodeId, related: Option<NodeId>) -> Option<()> {
    let target = crate::dom::node_value(scope, Some(el));
    let related = crate::dom::node_value(scope, related);
    crate::dom::call_host_step(scope, step, &[target, related]).map(drop)
}
fn window_focus_event(scope: &mut v8::PinScope<'_, '_>, realm: i32, ty: &str) -> Option<()> {
    let realm = v8::Integer::new(scope, realm).into();
    let ty = v8::String::new(scope, ty)?.into();
    crate::dom::call_host_step(scope, "windowFocusEvent", &[realm, ty]).map(drop)
}

// The focus out of realm `realm`'s top-level traversable to the user agent's own controls: sequential navigation past its
// document's last focusable area (HTML §6.6.5: "the user agent should transfer focus to its own controls") — the focus
// update steps from its current focus chain to none — no document keeping its focused area: `document.activeElement` is the
// body from its blur on (Chrome and Firefox; HTML says only which areas a new chain designates).
fn focus_leaves_page(scope: &mut v8::PinScope<'_, '_>, realm: i32) -> Option<()> {
    let arena = &mut crate::dom::dom(scope).arena;
    let old = arena.current_focus_chain(arena.top_level_realm(realm));
    if old.is_empty() {
        return Some(());
    }
    for &entry in &old {
        if let (Entry::Element(_), Some(realm)) = (entry, arena.entry_realm(entry)) {
            arena.designate(realm, None);
        }
    }
    focus_update(scope, old, Vec::new(), None, None, true, false)
}

// HTML "update the rendering"'s focus fixup for realm `realm`'s document: "if the focused area of doc is not a focusable
// area, then run the focusing steps for doc's viewport" — an element hidden, made inert, disabled, given `display: none`
// or `visibility: hidden`, moved into such a subtree. Where its document is not on the focus chain — a frame's the focus
// left, a window without the system focus — that element is no focused one: its viewport takes its place silently, as
// Chrome's (measured 2026-11-27: no events, the page's focus staying where it was) — HTML's focusing steps would take the
// focus into it from wherever it is.
pub(crate) fn focus_fixup(scope: &mut v8::PinScope<'_, '_>, realm: i32) -> Option<()> {
    let arena = &crate::dom::dom(scope).arena;
    let Some(focused) = arena.realm_state(realm).and_then(|st| st.focus).filter(|&f| arena.document_realm_of(f) == Some(realm)) else { return Some(()) };
    if crate::focus::focusable_of(scope, focused)?.unwrap_or(true) {
        return Some(());
    }
    let arena = &mut crate::dom::dom(scope).arena;
    if arena.focus_chain().contains(&realm) {
        focusing_steps(scope, Target::Viewport(realm), By::Script)?;
    } else {
        arena.designate(realm, None);
    }
    // (…no change of the focus an intercepted navigation leaves be: the same step of HTML's)
    crate::dom::dom(scope).arena.enter(realm).focus_moved = false;
    Some(())
}

// HTML "potentially reset the focus" of realm `cid`'s document, as a navigation of it a listener intercepted ends: its autofocus
// delegate focused, else its body — its viewport where that takes no focus — and Tab going on from there.
// (…nothing for one not allowed the focus: `allow_focus_steps`)
pub(crate) fn reset_focus(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Option<()> {
    let arena = &mut crate::dom::dom(scope).arena;
    if !crate::focus::allow_focus_steps(arena, cid) {
        return Some(());
    }
    let doc = arena.realm_document(cid)?;
    let target = match crate::focus::autofocus_delegate_of(scope, doc)? {
        Some(delegate) => Some(delegate),
        None => {
            let arena = &crate::dom::dom(scope).arena;
            arena.body_element(doc).or_else(|| crate::scroll_boxes::document_element(arena, doc))
        }
    };
    focus_or_viewport(scope, cid, target)
}

// "Run the focusing steps for" `target` "with the Document's viewport as the fallback target", as a navigation within realm
// `cid`'s document ends, and the starting point moved to it. (…the viewport of a document the focus is not in taking it from
// none, neither from the page round a frame nor from a frame of the document: Chrome and Firefox both, where the steps as
// HTML writes them would.)
fn focus_or_viewport(scope: &mut v8::PinScope<'_, '_>, cid: i32, target: Option<NodeId>) -> Option<()> {
    let focusable = match target {
        Some(el) => crate::focus::focus_target_of(scope, el)?.is_some(),
        None => false,
    };
    let arena = &crate::dom::dom(scope).arena;
    if let Some(el) = target.filter(|_| focusable) {
        focusing_steps(scope, Target::Element(el), By::Script)?;
    } else if arena.window_focus_chain(arena.top_level_realm(cid)).last() == Some(&cid) {
        focusing_steps(scope, Target::Viewport(cid), By::Script)?;
    }
    crate::dom::dom(scope).arena.enter(cid).focus_start = target.map(crate::focus::StartingPoint::Node);
    Some(())
}

// HTML "flush autofocus candidates" for realm `realm`'s document, a top-level one owed it: its next candidate whose
// document is fully active, of its traversable, with no document of a navigable up from it at a fragment, and which is
// a focusable area or stands for one (HTML "get the focusable area": a delegating shadow host's — no label's control,
// which only `focus()` forwards to), focused — its autofocus processed then; the ones before it dropped. The element
// focused (None: a script was terminated). A candidate whose document has a style sheet blocking scripts is put back,
// the flush ending ("If doc's script-blocking style sheet set is not empty, then return": the currently-best candidate,
// whose document is not ready for autofocusing, tried again next time — script_lists.rs `blocks_scripts`).
fn flush_autofocus_candidates(scope: &mut v8::PinScope<'_, '_>, realm: i32) -> Option<Option<NodeId>> {
    let arena = &mut crate::dom::dom(scope).arena;
    let Some(top) = arena.realm_document(realm) else { return Some(None) };
    if !arena.autofocus.take_pending(top) {
        return Some(None);
    }
    loop {
        let arena = &mut crate::dom::dom(scope).arena;
        let focused = arena.realm_state(realm).is_some_and(|st| st.focus.is_some());
        let Some(el) = arena.autofocus_next(top, focused) else { return Some(None) };
        let Some(own) = arena.document_realm_of(el) else { continue };
        let fully_active = arena.realm_document(own).is_some_and(|d| arena.document_fully_active(d));
        let at_fragment = std::iter::once(own).chain(arena.ancestor_realms(own)).any(|r| arena.realm_document(r).is_some_and(|d| arena.at_fragment(d)));
        if !fully_active || arena.top_level_realm(own) != realm {
            continue;
        }
        if arena.realm_state(own).is_some_and(|st| st.script_lists.blocks_scripts()) {
            arena.autofocus_put_back(top, el);
            return Some(None);
        }
        if at_fragment {
            continue;
        }
        let Some(target) = crate::focus::focusable_area_of(scope, el)? else { continue };
        crate::dom::dom(scope).arena.autofocus_processed(top);
        focusing_steps(scope, Target::Element(target), By::Script)?;
        return Some(Some(target));
    }
}

// HTML "scroll to the fragment"'s focus for realm `cid`'s document, its target element just set: "Run the focusing steps
// for target, with the Document's viewport as the fallback target. Move the sequential focus navigation starting point to
// target." — a link to a fragment taking the focus from the link (Chrome, Firefox).
pub(crate) fn fragment_focus(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Option<()> {
    let arena = &crate::dom::dom(scope).arena;
    let target = arena.target_element_of(cid, arena.realm_document(cid)?)?;
    // (…and what a `:target` rule moved, whatever takes the focus: Chrome 159 and Firefox 162, 2026-12-29)
    crate::pointer::owe_look(scope, cid);
    focus_or_viewport(scope, cid, Some(target))
}

// The element a press on `n` focuses (focus.rs `press_target`), or, where none can take the focus, its document's
// viewport — the focused element losing it, as Chrome's does on a click outside it (a dropdown closing on blur, an input's
// `change`) — and Tab going on from the node pressed (Chrome).
fn press_focus(scope: &mut v8::PinScope<'_, '_>, n: NodeId) -> Option<()> {
    match crate::focus::press_target_of(scope, n)? {
        Some(target) => focusing_steps(scope, Target::Element(target), By::User).map(drop),
        None => {
            let Some(realm) = crate::dom::dom(scope).arena.document_realm_of(n) else { return Some(()) };
            focusing_steps(scope, Target::Viewport(realm), By::User)?;
            // (…and no element the pointer focused: a script's focus after it shows its ring — Chrome and Firefox,
            // `latch_focus_ring`)
            let arena = crate::dom::dom(scope).arena.enter(realm);
            arena.focus_start = Some(crate::focus::StartingPoint::Node(n));
            arena.pointer_modality = false;
            Some(())
        },
    }
}

// HTML §6.6.5 sequential focus navigation from what has the focus in realm `cid`'s traversable — none where that is a
// document's viewport, or the focus is the user agent's — forwards or `reverse`, across navigables (focus.rs
// `focus_navigation`): the element it comes to focused by the focusing steps, keyboard-driven; past the top-level
// document's end the focus out to the user agent's controls, and the starting point unset, so the next Tab comes back
// in at the start (HTML step 7: "unset the sequential focus navigation starting point"; Chrome). Whether the focus moved
// to an element.
fn sequential_navigation(scope: &mut v8::PinScope<'_, '_>, cid: i32, reverse: bool) -> Option<bool> {
    let arena = &crate::dom::dom(scope).arena;
    let top = arena.top_level_realm(cid);
    let from = match arena.currently_focused_area(top) {
        Some(Entry::Element(el)) => Some((arena.document_realm_of(el)?, Some(el))),
        Some(Entry::Viewport(realm)) => Some((realm, None)),
        _ => None,
    };
    let (realm, current) = from.unwrap_or((cid, None));
    match crate::focus::focus_navigation(scope, realm, current, reverse) {
        Some((to_realm, next)) => {
            let arena = &mut crate::dom::dom(scope).arena;
            // (…a label pressed as the user tabs away is let go of, its control with it: Firefox, WPT
            // checkable-active-onblur-with-click)
            if let Some(active) = arena.realm_state(realm).and_then(|st| st.active) {
                deactivate(arena, active);
            }
            // (…a frame with nothing focusable in it a stop as its document, not itself what is focused: Chrome, Firefox)
            let stop = crate::focus::child_document_realm(arena, next).map_or(Target::Element(next), Target::Viewport);
            let area = focus_by_key(scope, to_realm, stop)?;
            // (…a date or time control entered from its end, at its picker's button: Chrome, Firefox)
            let arena = &mut crate::dom::dom(scope).arena;
            if reverse && crate::focus::document_focus(arena, next) == Some(next) {
                arena.enter(to_realm).enter_temporal_from_end(next);
            }
            show_focused(scope, area);
            Some(true)
        },
        None => {
            // (…every document's of the old chain, and the one the navigation began in: none comes back from where it left)
            let mut docs = crate::dom::dom(scope).arena.focus_chain();
            docs.push(cid);
            focus_leaves_page(scope, realm)?;
            for doc in docs {
                crate::dom::dom(scope).arena.enter(doc).focus_start = None;
            }
            Some(false)
        },
    }
}

// The focusing steps for `target`, in realm `realm`, by a key that goes to it: its ring shown.
fn focus_by_key(scope: &mut v8::PinScope<'_, '_>, realm: i32, target: Target) -> Option<Option<Entry>> {
    crate::dom::dom(scope).arena.enter(realm).keyboard_modality();
    focusing_steps(scope, target, By::Key)
}

// `window.focus()` of realm `realm`'s window: HTML "run the focusing steps with current" (its navigable) — its document's
// viewport, taken out of a frame of it that has the focus (Chrome 159, Firefox 162); but where the focus is not within it,
// the element of its own its document kept focused, its viewport where it kept none or the focus was in a frame of it (a
// pop-up's `focus()` from its opener; Chrome 159, Firefox 162, 2026-12-28). (HTML would designate the viewport there too,
// and blur a focused input of a page that calls `window.focus()` on itself, which no browser does.) Nothing in the `blur`
// its Window is told as the focus goes into a frame of it, which keeps the focus (Chrome, Firefox); nor, for the top-level
// window the focus stays within, in the `blur` of any Window (both — a document between the two takes the focus as the
// text has it and Firefox does, Chrome's going on to where it was bound); nor of a window that is closing, in the `blur` of its
// close (both, 2026-12-29).
fn focus_window(scope: &mut v8::PinScope<'_, '_>, realm: i32) -> Option<()> {
    let arena = &mut crate::dom::dom(scope).arena;
    if arena.realm_document(realm).is_none() || arena.window_closing(arena.top_level_realm(realm)) || !crate::focus::allow_focus_steps(arena, realm) {
        return Some(());
    }
    let chain = arena.focus_chain();
    let within = chain.contains(&realm);
    let top = arena.top_level_realm(realm);
    let going = arena.window_blurring.is_some_and(|told| told == realm || (within && realm == top));
    if chain.last() == Some(&realm) || going {
        return Some(());
    }
    let area = if within { Entry::Viewport(realm) } else { arena.own_area(realm) };
    if arena.currently_focused_area(top) == Some(area) {
        return Some(());
    }
    let old = arena.current_focus_chain(top);
    let new = arena.focus_chain_of(area);
    focus_update(scope, old, new, Some(area), None, true, false)?;
    // (…and the look of any move of the focus: `focusing_steps`)
    crate::pointer::owe_look(scope, realm);
    Some(())
}

// The system focus to the window of realm `top`, as the window manager gives it: a pop-up `window.open` made with
// transient activation, as it is made (Chrome: its document has the focus by its load; Firefox: once loaded — and one a
// script opened with none leaves it with the opener, measured 2026-11-27) — the window that had it deactivated
// (`commit`, `window_loses_system_focus`) — and back to the opener's as one that had it closes (navigables.rs
// `discard_window`), its Windows their `focus` and what its document kept its own, as a browser's window regaining the focus
// fires them (WPT document-has-system-focus).
pub(crate) fn window_takes_system_focus(scope: &mut v8::PinScope<'_, '_>, top: i32) -> Option<()> {
    let arena = &crate::dom::dom(scope).arena;
    let area = arena.kept_area(top);
    let new = arena.focus_chain_of(area);
    focus_update(scope, Vec::new(), new, Some(area), None, true, false)
}

// ── the ops ──────────────────────────────────────────────────────────────────────────────────────────────────────────
pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "focusingSteps", focusing_steps_op);
    crate::dom::register(scope, ns, "accessKeyFocus", access_key_focus_op);
    crate::dom::register(scope, ns, "focusMethod", focus_method_op);
    crate::dom::register(scope, ns, "unfocusingSteps", unfocusing_steps_op);
    crate::dom::register(scope, ns, "focusViewport", focus_viewport_op);
    crate::dom::register(scope, ns, "pressFocus", press_focus_op);
    crate::dom::register(scope, ns, "sequentialFocus", sequential_focus_op);
    crate::dom::register(scope, ns, "focusWindow", focus_window_op);
    crate::dom::register(scope, ns, "focusFixup", focus_fixup_op);
    crate::dom::register(scope, ns, "flushAutofocus", flush_autofocus_op);
    crate::dom::register(scope, ns, "windowOpened", window_opened_op);
    crate::dom::register(scope, ns, "systemFocusHere", system_focus_here_op);
    crate::dom::register(scope, ns, "systemFocusAway", system_focus_away_op);
}

// __dom.systemFocusHere() — the window manager's focus given to this realm's window, as the driver switches to it (a
// WebDriver "switch to window" activates it): its Windows their `focus` and what its documents kept theirs, the window
// that had the system focus in this isolate deactivated (`window_takes_system_focus`) — nothing where it has it.
fn system_focus_here_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    if crate::dom::dom(scope).arena.focus_chain().first() != Some(&cid) {
        window_takes_system_focus(scope, cid);
    }
}
// __dom.systemFocusAway() — …and taken from this isolate's windows for a window of another browsing context group (a
// `noopener` pop-up's isolate): the one that has it deactivated (`window_loses_system_focus`), so only one window's
// documents have focus.
fn system_focus_away_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let arena = &mut crate::dom::dom(scope).arena;
    let Some(&realm) = arena.focus_chain().last() else { return };
    if arena.lose_system_focus() && window_loses_system_focus(scope, realm).is_some() {
        crate::dom::call_host_step(scope, "focusChanged", &[]);
    }
}

// __dom.windowOpened(realm, activated, url) -> whether the new window is to run `url`'s script: a new window
// `window.open` made — realm `realm`'s — the system focus's where the script that opened it ran with transient activation
// (`activated`: as `open` began, before the pop-up's own steps consumed it), as a window manager gives it to a window a
// user's gesture opened (`window_takes_system_focus`); and, opened for a `javascript:` URL, to run it in its initial
// about:blank where that is of the calling document's origin (HTML "navigate to a javascript: URL": navigables.rs
// `navigation_verdict`) — the bindings' to run.
fn window_opened_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(realm) = args.get(0).int32_value(scope) else { return };
    if args.get(1).is_true() && crate::dom::dom(scope).arena.focus_chain().first() != Some(&realm) {
        window_takes_system_focus(scope, realm);
    }
    let url = args.get(2).to_rust_string_lossy(scope);
    let cid = crate::dom::realm_id(scope);
    rv.set_bool(url.starts_with("javascript:") && crate::dom::dom(scope).arena.navigation_verdict(cid, realm, &url, false) == "navigate");
}

// What the focusing steps focused (`area`) may be a focusable area no more — a `:focus`-conditioned style took its
// box (`#host:focus { display: none }`): its focus is committed, `getComputedStyle` reads `none` right after `focus()`,
// and the next rendering update's fixup resets it, a frame owed for it.
fn owe_fixup_of(scope: &mut v8::PinScope<'_, '_>, area: Option<Entry>) {
    let Some(Entry::Element(el)) = area else { return };
    let arena = &crate::dom::dom(scope).arena;
    if crate::focus::document_focus(arena, el) != Some(el) || crate::focus::focusable_of(scope, el).flatten() != Some(false) {
        return;
    }
    if let Some(realm) = crate::dom::dom(scope).arena.document_realm_of(el) {
        crate::timers::owe_focus_fixup(scope, realm);
    }
}
// …and so may the element focused in or at `id`, which changed or moved.
pub(crate) fn changed_around(scope: &mut v8::PinScope<'_, '_>, id: NodeId) {
    let arena = &crate::dom::dom(scope).arena;
    let Some(realm) = arena.get(id).map(|n| n.realm) else { return };
    let focus = arena.realm_state(realm).and_then(|st| st.focus);
    if focus.is_some_and(|f| f == id || arena.shadow_including_ancestor(id, f)) {
        crate::timers::owe_focus_fixup(scope, realm);
    }
}

// The element the user's focus went to scrolled into view where it is not, centred: Tab's, a label's control, a control
// whose validity problem is reported — in the documents its frame is in too: Chrome and Firefox alike, where HTML's
// focusing steps scroll nothing. (…not a frame, one lazy loading put off, with no document made yet, among them: both)
fn show_focused(scope: &mut v8::PinScope<'_, '_>, area: Option<Entry>) {
    let Some(Entry::Element(el)) = area else { return };
    if crate::dom::dom(scope).arena.get(el).is_some_and(|n| n.is_frame()) {
        return;
    }
    if let Some(realm) = crate::dom::dom(scope).arena.document_realm_of(el) {
        crate::scroll_into_view::scroll_if_needed(scope, realm, el, false);
    }
}

// __dom.focusingSteps(nid, pointer, shows): HTML's focusing steps for the element — the driver's own focusing, a label's
// activation (`pointer`: a pointer's click, which shows no ring — WPT css/selectors focus-visible-026), a reported
// validity problem, `select()` — which it then `shows`, or not (`show_focused`).
fn focusing_steps_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(el) = crate::dom::nid_arg(scope, &args, 0) else { return };
    if args.get(1).is_true() {
        let arena = &mut crate::dom::dom(scope).arena;
        if let Some(realm) = arena.document_realm_of(el) {
            arena.enter(realm).pointer_modality = true;
        }
    }
    let _ = focus_by_user(scope, el, args.get(2).is_true());
}
// __dom.accessKeyFocus(nid): …for the element whose access key the user pressed, shown.
fn access_key_focus_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(el) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let Some(realm) = crate::dom::dom(scope).arena.document_realm_of(el) else { return };
    let Some(area) = focus_by_key(scope, realm, Target::Element(el)) else { return };
    owe_fixup_of(scope, area);
    show_focused(scope, area);
}
// …of any element the user moves the focus to, the box it is in scrolled to it where it `shows` it (None: a script was
// terminated).
pub(crate) fn focus_by_user(scope: &mut v8::PinScope<'_, '_>, el: NodeId, shows: bool) -> Option<()> {
    let area = focusing_steps(scope, Target::Element(el), By::User)?;
    owe_fixup_of(scope, area);
    if shows {
        show_focused(scope, area);
    }
    Some(())
}

// __dom.focusMethod(nid, focusVisible, preventScroll): HTMLOrSVGOrMathMLElement's `focus(options)` — "If the allow focus
// steps given this's node document return false, then return. Let focusUpdated be the result of running the focusing steps
// for this. If focusUpdated is true, and options["focusVisible"] is true or does not exist but in an
// implementation-defined way the user agent determines it would be best to do so, then indicate focus. If focusUpdated is
// true and options["preventScroll"] is false, then scroll a target into view given this, "auto", "center", and "center""
// (`focusVisible`: 1 true, 0 false, -1 absent, the ring then latched as the focus moved): centred in each box that scrolls it,
// down and across — but not down where it is wholly shown there, or covers it, nor across where any of it is shown, where
// both Chrome 159 and Firefox 162 leave it and the text would centre it all the same. (One shown in part they move down
// otherwise from each other: the text's centre. Firefox takes a sliver of less than a line for none.) An element focused already, or that takes no focus, is neither.
fn focus_method_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(el) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let visible = args.get(1).int32_value(scope).unwrap_or(-1);
    let scrolls = !args.get(2).is_true();
    let arena = &mut crate::dom::dom(scope).arena;
    let Some(realm) = arena.document_realm_of(el) else { return };
    if !crate::focus::allow_focus_steps(arena, realm) {
        return;
    }
    let updates = arena.focus_updates;
    let Some(Some(area)) = focusing_steps(scope, Target::Element(el), By::Script) else { return };
    let arena = &mut crate::dom::dom(scope).arena;
    if arena.focus_updates == updates {
        return;
    }
    if let Entry::Element(focused) = area {
        if let Some(realm) = arena.document_realm_of(focused).filter(|_| visible >= 0 && crate::focus::document_focus(arena, focused) == Some(focused)) {
            arena.enter(realm).set_focus_ring(if visible == 0 { crate::dom::RING_HIDDEN } else { crate::dom::RING_SHOWN });
        }
        owe_fixup_of(scope, Some(area));
    }
    // (…a frame, whose document has the focus, not scrolled to: Chrome 159 and Firefox 162)
    if scrolls && !crate::dom::realm(scope, realm).get(el).is_some_and(|n| n.is_frame()) {
        crate::scroll_into_view::scroll_focused(scope, realm, el);
    }
}

// __dom.unfocusingSteps(nid): HTMLOrSVGElement's `blur()` (`unfocusing_steps`).
fn unfocusing_steps_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(el) = crate::dom::nid_arg(scope, &args, 0) else { return };
    unfocusing_steps(scope, el);
}

// __dom.focusViewport(nid): the focusing steps for the viewport of the document the node is in — the driver's keys sent
// to a document's body or root, which focus no element.
fn focus_viewport_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(n) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let Some(realm) = crate::dom::dom(scope).arena.document_realm_of(n) else { return };
    focusing_steps(scope, Target::Viewport(realm), By::User);
}

// __dom.pressFocus(nid): what a pointer's press on the node focuses (`press_focus`) — pointer-driven, its ring hidden.
fn press_focus_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(n) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let arena = &mut crate::dom::dom(scope).arena;
    let Some(realm) = arena.document_realm_of(n) else { return };
    arena.enter(realm).pointer_modality = true;
    press_focus(scope, n);
}

// __dom.sequentialFocus(reverse) -> whether Tab (Shift+Tab, `reverse`) moved the focus to an element
// (`sequential_navigation`), from this realm's traversable.
fn sequential_focus_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let reverse = args.get(0).is_true();
    let cid = crate::dom::realm_id(scope);
    if let Some(moved) = sequential_navigation(scope, cid, reverse) {
        rv.set_bool(moved);
    }
}

// __dom.focusWindow(): the Window's `focus()` (`focus_window`).
fn focus_window_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    focus_window(scope, cid);
}

// __dom.focusFixup(): the rendering update's focus fixup for this realm's document (`focus_fixup`).
fn focus_fixup_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    focus_fixup(scope, cid);
}

// __dom.flushAutofocus(): the rendering update's "flush autofocus candidates" for this realm's document, where it is a
// top-level one owed it (`flush_autofocus_candidates`) — the element it focused scrolled into view where it is not, as
// Chrome and Firefox do (WPT autofocus update-the-rendering: its `scroll` before the frame's animation frame callbacks),
// where HTML runs only the focusing steps.
fn flush_autofocus_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let focused = flush_autofocus_candidates(scope, cid).flatten();
    show_focused(scope, focused.map(Entry::Element));
}

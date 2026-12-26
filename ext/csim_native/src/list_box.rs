// What a user does to a `<select>`'s options, by the pointer in a list box and by the keyboard in either kind: which
// options a press, a drag or a key selects and deselects — the select's `input` and `change` the caller's to fire, where
// that changed any. HTML leaves the gestures to the user agent ("either through a click, or through a menu command, or
// any other mechanism"); these are the ones Chrome and Firefox share, and Chrome's where the two part (real input,
// 2026-12-23): a press selects its option alone, with Control held toggles it, with Shift held selects from the anchor to
// it, and a drag of it goes on to what the pointer is over; an arrow, Page Up / Down, Home and End move to an option that
// can be picked and select it alone — in a `multiple` list box Shift selects from the anchor to it, and Control moves
// there and selects nothing, Space then toggling what is there. A list box of `appearance: base-select` takes no part:
// its options are elements of the page's, each picked by its own click.

use rustc_hash::{FxHashMap, FxHashSet};

use crate::dom::{NodeId, RealmArena, STATE_SELECTED, STATE_SELECTED_DIRTY, STATE_USER_INTERACTED};
use crate::keys::{is_units, ALT, CTRL, META, SHIFT};

// A `multiple` list box's selection in the making: the option it extends from and the one it extends to, the options that
// were selected as it was anchored — which one that goes back gives up nothing but what it took — whether it selects or
// deselects, and whether Control moved it off what is selected, to an option Space toggles. Kept by the select from its
// first gesture to a script's own selection of one option alone (`forget`), and let go of with it; a select with none
// extends from its first selected option.
#[derive(Default)]
struct Extent {
    anchor: Option<NodeId>,
    end: Option<NodeId>,
    selected: FxHashSet<NodeId>,
    selecting: bool,
    roaming: bool,
}

#[derive(Default)]
pub(crate) struct ListBoxes(FxHashMap<NodeId, Extent>);

impl ListBoxes {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub(crate) fn forget(&mut self, select: NodeId) {
        self.0.remove(&select);
    }
}

// How a press in a list box selects: its option alone, toggled, or the options from the anchor to it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Press {
    Alone,
    Toggle,
    Extend,
}

// Where a key goes among a select's options.
#[derive(Clone, Copy, PartialEq)]
enum Move {
    Next,
    Previous,
    PageDown,
    PageUp,
    First,
    Last,
}

// How many rows Page Up and Page Down move a closed drop-down's pick (Chrome; Firefox 20).
const DROP_DOWN_PAGE: isize = 3;

impl RealmArena {
    // …of selects freed with their realm.
    pub(crate) fn forget_freed_list_boxes(&mut self) {
        let mut kept = std::mem::take(&mut self.list_boxes.0);
        kept.retain(|&select, _| self.get(select).is_some());
        self.list_boxes.0 = kept;
    }

    fn has_base_appearance(&self, select: NodeId) -> bool {
        crate::style::primary_style(self, select).is_some_and(|css| crate::pickers::is_base(&css))
    }
    // The select a user picks `option` in: none where the option can't be picked, or its select is disabled.
    pub(crate) fn pickable_select(&self, option: NodeId) -> Option<NodeId> {
        self.option_select(option).filter(|&s| !self.option_disabled(option) && !self.is_actually_disabled(s))
    }
    // …at an element click of it, `aimed` at an option that could be picked as the click began — a select the page disables
    // or an option it disables meanwhile no matter (ChromeDriver, geckodriver).
    pub(crate) fn aimed_select(&self, option: NodeId) -> Option<NodeId> {
        self.option_select(option).filter(|&s| !self.offers_elements(s))
    }
    // …and at a click on it: a list box of base appearance's options.
    pub(crate) fn base_select_of(&self, option: NodeId) -> Option<NodeId> {
        self.pickable_select(option).filter(|&s| self.is_list_box(s) && self.has_base_appearance(s))
    }
    // Whether the options of `select` are boxes of the page's, each of them pressed as any element is: a list box of base
    // appearance's, and a customizable select's while its picker is open.
    fn offers_elements(&self, select: NodeId) -> bool {
        if self.is_list_box(select) { self.has_base_appearance(select) } else { self.open_picker_of(select).is_some() }
    }
    // The option a list box's press at `target` is on, and the list box: none where it can't be picked.
    pub(crate) fn pressed_option(&self, target: NodeId) -> Option<(NodeId, NodeId)> {
        let option = self.html_ancestor(target, "option", true)?;
        self.pickable_select(option).filter(|&s| self.is_list_box(s) && !self.has_base_appearance(s)).map(|select| (select, option))
    }
    // What an element click of `option` is played at (WebDriver "element click": an option's container element for its
    // select): the select of a drop-down, whose options have no box, the option itself in a list box or an open picker. None
    // where the pick is no click's: in a select not rendered, or a list box of base appearance, or of an option that isn't
    // shown.
    pub(crate) fn option_click_target(&self, option: NodeId) -> Option<NodeId> {
        let select = self.option_select(option)?;
        let list_box = self.is_list_box(select);
        if list_box && self.has_base_appearance(select) {
            return None;
        }
        let target = if list_box || self.open_picker_of(select).is_some() { option } else { select };
        Some(target).filter(|&t| crate::geometry::rendered_box(self, t).is_some())
    }

    fn is_multiple(&self, select: NodeId) -> bool {
        self.get(select).is_some_and(|n| n.plain_attr("multiple").is_some())
    }
    fn is_selected_option(&self, option: NodeId) -> bool {
        self.option_initialised(option) & STATE_SELECTED != 0
    }
    pub(crate) fn picked_options(&self, select: NodeId) -> Vec<NodeId> {
        self.list_of_options(select).into_iter().filter(|&o| self.is_selected_option(o)).collect()
    }
    // Which options a gesture passes over: a disabled one, and one not rendered — all of a select not rendered itself
    // are taken, the driver's own pick reaching one.
    fn takes_picks(&self, select: NodeId) -> impl Fn(NodeId) -> bool + '_ {
        let shown = |id: NodeId| crate::style::primary_style(self, id).is_some_and(|css| !css.get_box().clone_display().is_none());
        let rendered = shown(select);
        // (…one of a customizable select's hidden too, which can't take the focus: Chrome)
        let customizable = self.picker_of(select).is_some();
        let hidden = move |id: NodeId| customizable && crate::style::primary_style(self, id).is_some_and(|css| css.get_inherited_box().visibility != style::computed_values::visibility::T::Visible);
        move |option| !self.option_disabled(option) && (!rendered || shown(option) && !hidden(option))
    }

    // The select's extent as a gesture takes it up, of options still its own; the gesture puts it back (`extend`).
    fn extent(&mut self, select: NodeId) -> Extent {
        let mut extent = self.list_boxes.0.remove(&select).unwrap_or_default();
        let own = |o: &NodeId| self.option_select(*o) == Some(select);
        extent.anchor = extent.anchor.filter(own);
        extent.end = extent.end.filter(own);
        if extent.anchor.is_none() || extent.end.is_none() {
            let first = self.picked_options(select).first().copied();
            if extent.anchor.is_none() {
                // (…the rest selected by no gesture, which one that extends from it keeps none of: Firefox, and Chrome where
                // the page was parsed with them selected)
                extent.anchor = first;
                extent.selected.clear();
            }
            extent.end = extent.end.or(first);
        }
        extent
    }
    // The options from the extent's anchor to its end selected, or deselected; of the rest, those selected as it was
    // anchored alone — none, `alone`. The options whose selectedness that changed.
    fn extend(&mut self, select: NodeId, extent: Extent, alone: bool) -> Vec<NodeId> {
        let options = self.list_of_options(select);
        let at = |o: Option<NodeId>| options.iter().position(|&p| Some(p) == o);
        let range = match (at(extent.anchor), at(extent.end)) {
            (Some(a), Some(b)) => a.min(b)..a.max(b) + 1,
            _ => 0..0,
        };
        let states = {
            let takes = self.takes_picks(select);
            let own = options.iter().enumerate().filter(|&(_, &o)| takes(o));
            own.map(|(i, &o)| {
                let on = if range.contains(&i) { extent.selecting } else { !alone && extent.selected.contains(&o) };
                (o, self.picked_state(o, on))
            })
            .collect()
        };
        self.list_boxes.0.insert(select, extent);
        self.apply_option_states(states)
    }
    // `option` picked alone by a gesture a later one extends from.
    fn pick_alone(&mut self, select: NodeId, option: NodeId) -> Vec<NodeId> {
        let changed = self.select_option(select, |_, _, o| o == option);
        self.list_boxes.0.insert(select, Extent { anchor: Some(option), end: Some(option), selecting: true, ..Extent::default() });
        changed
    }
    fn picked_state(&self, option: NodeId, on: bool) -> u32 {
        (self.option_initialised(option) & !STATE_SELECTED) | STATE_SELECTED_DIRTY | if on { STATE_SELECTED } else { 0 }
    }

    // How a press in `select` selects with the modifier keys `held` (Meta is no Control but on a Mac: Chrome and Firefox on
    // Linux select the option alone) — a `multiple` one of display size 1 as the picker Chrome makes of it does, each press
    // toggling its option, where Firefox's is a list box of a row.
    pub(crate) fn press_with(&self, select: NodeId, held: u32) -> Press {
        if held & SHIFT != 0 {
            Press::Extend
        } else if held & CTRL != 0 || self.select_display_size(select) == 1 {
            Press::Toggle
        } else {
            Press::Alone
        }
    }
    // A press on `option` in the list box `select`.
    pub(crate) fn press_option(&mut self, select: NodeId, option: NodeId, press: Press) -> Vec<NodeId> {
        if !self.is_multiple(select) {
            return self.select_option(select, |_, _, o| o == option);
        }
        let mut extent = self.extent(select);
        match press {
            Press::Extend if extent.anchor.is_some() => {
                extent.selecting = true;
                extent.end = Some(option);
                self.extend(select, extent, true)
            }
            Press::Alone | Press::Extend => self.pick_alone(select, option),
            Press::Toggle => {
                extent.selecting = !self.is_selected_option(option);
                (extent.anchor, extent.end) = (Some(option), Some(option));
                extent.selected = self.picked_options(select).into_iter().collect();
                self.extend(select, extent, false)
            }
        }
    }
    // …dragged to `option`: a single select's pick follows the pointer, a multiple one's extends to it.
    pub(crate) fn drag_to_option(&mut self, select: NodeId, option: NodeId) -> Vec<NodeId> {
        if !self.is_multiple(select) {
            return if self.option_disabled(option) { Vec::new() } else { self.select_option(select, |_, _, o| o == option) };
        }
        let mut extent = self.extent(select);
        extent.end = Some(option);
        self.extend(select, extent, false)
    }

    // The items of the select's list — its options, and a None for a row that is none: an optgroup's label, an hr — which
    // a page is counted in.
    fn list_items(&self, select: NodeId) -> Vec<Option<NodeId>> {
        let mut out = Vec::new();
        self.find_item(select, false, &mut |item, option| {
            out.push(option.then_some(item));
            false
        });
        out
    }
    // The option a move from `from` (none: from outside the list) goes to: none where there is none to go to.
    fn moved(&self, select: NodeId, from: Option<NodeId>, to: Move, page: isize) -> Option<NodeId> {
        let items = self.list_items(select);
        let takes = self.takes_picks(select);
        let last = items.len() as isize - 1;
        let from = from.and_then(|f| items.iter().position(|&i| i == Some(f))).map(|i| i as isize);
        // (…the first that can be picked from the `at`th on, forward or back)
        let forward = |at: isize| items.iter().skip(at.max(0) as usize).flatten().copied().find(|&o| takes(o));
        let back = |at: isize| items[..(at.min(last) + 1).max(0) as usize].iter().rev().flatten().copied().find(|&o| takes(o));
        let start = from.unwrap_or(-1);
        match to {
            Move::Next => forward(start + 1),
            Move::Previous => back(from.map_or(last, |f| f - 1)),
            Move::PageDown => forward(start + page).or_else(|| back(last)),
            Move::PageUp => back(start - page).or_else(|| forward(0)),
            Move::First => forward(0),
            Move::Last => back(last),
        }
    }

    // The option a key moves the focus of a customizable select's picker to from `option` in it.
    pub(crate) fn option_moved(&self, select: NodeId, option: NodeId, key: &[u16]) -> Option<NodeId> {
        match self.move_of(select, key)? {
            to @ (Move::PageDown | Move::PageUp) => {
                let takes = self.takes_picks(select);
                let options: Vec<NodeId> = self.list_items(select).into_iter().flatten().filter(|&o| takes(o)).collect();
                self.picker_page(select, option, &options, to == Move::PageDown)
            }
            to => self.moved(select, Some(option), to, 0),
        }
    }

    // Does a key of `select`'s own act on it: where its keydown, or its keypress, was not canceled (`option_key`)?
    pub(crate) fn takes_option_key(&self, select: NodeId, key: &[u16], held: u32) -> bool {
        if !self.get(select).is_some_and(|n| n.is_html_named("select")) || self.is_actually_disabled(select) {
            return false;
        }
        if !self.is_list_box(select) {
            // (…none of a customizable one's, whose picker its keys open: pickers.rs `picker_key` — or the browser's own, which
            // is not modelled, where only the select is of base appearance: Chrome)
            if self.picker_of(select).is_some() {
                return false;
            }
            // (…with a modifier key held none: Alt and an arrow open its picker, and the rest do nothing — Chrome)
            return held & (CTRL | META | ALT | SHIFT) == 0 && self.move_of(select, key).is_some();
        }
        let is = |name: &str| is_units(key, name);
        self.move_of(select, key).is_some()
            || (self.is_multiple(select)
                && ((is(" ") && (held & CTRL != 0 || self.list_boxes.0.get(&select).is_some_and(|e| e.roaming)))
                    || ((is("a") || is("A")) && held & CTRL != 0 && held & SHIFT == 0)))
    }
    // Where a key moves: a list box's arrows along its block axis, a drop-down's either, a customizable one's in its picker
    // along its block axis and down and up whatever that is (Chrome).
    fn move_of(&self, select: NodeId, key: &[u16]) -> Option<Move> {
        let is = |name: &str| is_units(key, name);
        let (down, up, left, right) = (is("ArrowDown"), is("ArrowUp"), is("ArrowLeft"), is("ArrowRight"));
        if down || up || left || right {
            let picker = self.base_picker_of(select).is_some();
            if !self.is_list_box(select) && !picker {
                return Some(if down || right { Move::Next } else { Move::Previous });
            }
            if picker && (down || up) {
                return Some(if down { Move::Next } else { Move::Previous });
            }
            let mode = crate::style::primary_style(self, select).map(|css| css.writing_mode);
            let (next, previous) = match mode.filter(|m| m.is_vertical()) {
                None => (down, up),
                Some(m) if m.is_vertical_lr() => (right, left),
                Some(_) => (left, right),
            };
            return if next { Some(Move::Next) } else { previous.then_some(Move::Previous) };
        }
        [("PageDown", Move::PageDown), ("PageUp", Move::PageUp), ("Home", Move::First), ("End", Move::Last)].into_iter().find(|(name, _)| is(name)).map(|m| m.1)
    }
    // …what it does: the options whose selectedness it changed, and the option to show in the list box.
    pub(crate) fn option_key(&mut self, select: NodeId, key: &[u16], held: u32) -> (Vec<NodeId>, Option<NodeId>) {
        let first = self.picked_options(select).first().copied();
        let to = self.move_of(select, key);
        if !self.is_list_box(select) {
            // (…back from none selected, nowhere: Chrome)
            let backward = matches!(to, Some(Move::Previous | Move::PageUp));
            let picked = to.filter(|_| !backward || first.is_some()).and_then(|to| self.moved(select, first, to, DROP_DOWN_PAGE));
            return (picked.map_or(Vec::new(), |option| self.select_option(select, |_, _, o| o == option)), None);
        }
        // (…a page a row short of the box's, so a row of it stays in view)
        let page = self.select_display_size(select) as isize - 1;
        if !self.is_multiple(select) {
            let Some(option) = to.and_then(|to| self.moved(select, first, to, page)) else { return (Vec::new(), None) };
            return (self.select_option(select, |_, _, o| o == option), Some(option));
        }
        let mut extent = self.extent(select);
        let option = match to {
            Some(to) => self.moved(select, extent.end, to, page),
            None if is_units(key, " ") => extent.end,
            None => self.moved(select, None, Move::Last, page),
        };
        let Some(option) = option else {
            self.list_boxes.0.insert(select, extent);
            return (Vec::new(), None);
        };
        let changed = if to.is_none() && is_units(key, " ") {
            self.list_boxes.0.insert(select, extent);
            self.press_option(select, option, Press::Toggle)
        } else {
            extent.end = Some(option);
            if to.is_none() {
                // (…all of it: Control + A)
                extent.anchor = self.moved(select, None, Move::First, page);
                extent.selecting = true;
                self.extend(select, extent, true)
            } else {
                extent.roaming = held & CTRL != 0;
                let extending = held & SHIFT != 0;
                if extent.roaming && !extending {
                    self.list_boxes.0.insert(select, extent);
                    Vec::new()
                } else if extending && extent.anchor.is_some() {
                    extent.selecting = true;
                    self.extend(select, extent, false)
                } else {
                    self.pick_alone(select, option)
                }
            }
        };
        (changed, Some(option))
    }

    // A click on `option`, a driver's element click or one on an option of a select of base appearance, an element of the
    // page's: picked, or toggled in a `multiple` one — no gesture of a list box's, which a later one would extend from.
    pub(crate) fn click_option(&mut self, select: NodeId, option: NodeId) -> Vec<NodeId> {
        if !self.is_multiple(select) {
            return self.select_option(select, |_, _, o| o == option);
        }
        let toggled = self.picked_state(option, !self.is_selected_option(option));
        self.apply_option_states(vec![(option, toggled)])
    }

    // An option selected, which its list box shows once it is laid out (`options_to_reveal`): a script's selection, or
    // its `selected` attribute's — where the user's gestures scroll the box is theirs (`picked_by_user`).
    pub(crate) fn reveal_option(&mut self, option: NodeId) {
        if !self.user_picks && self.option_reveals.last() != Some(&option) {
            self.option_reveals.push(option);
        }
    }
    pub(crate) fn picked_by_user<T>(&mut self, pick: impl FnOnce(&mut Self) -> T) -> T {
        self.user_picks = true;
        let picked = pick(self);
        self.user_picks = false;
        picked
    }
    // The list boxes the options selected since the last layout are in, each with the option it shows: the first it has
    // selected (Chrome; Firefox the last a script selected), or, of none any more, the one last selected (both, measured
    // 2026-12-24). An option not in the document waits for its insertion, and another realm's document's for that one's
    // layout; one in a select not rendered is shown no more (both). (…shown by the layout a script's read forces too,
    // where the engines show it as they next render: `scrollTop` read in the script that selected it is the old one
    // there, and one it writes is scrolled over.)
    pub(crate) fn options_to_reveal(&mut self) -> Vec<(NodeId, NodeId)> {
        let mut out: Vec<(NodeId, NodeId)> = Vec::new();
        let mut waiting = Vec::new();
        for option in std::mem::take(&mut self.option_reveals).into_iter().rev() {
            let Some(realm) = self.get(option).map(|n| n.realm) else { continue };
            if realm != self.cur() || !self.is_connected(option) {
                waiting.push(option);
                continue;
            }
            let Some(select) = self.option_select(option).filter(|&s| self.is_list_box(s) && out.iter().all(|&(shown, _)| shown != s)) else { continue };
            let first = self.selected_options(select, true).first().map(|&(_, o)| o);
            out.push((select, first.unwrap_or(option)));
        }
        waiting.reverse();
        self.option_reveals = waiting;
        out
    }

    // The user's interaction with a select noted (`:user-valid`), as its update notifications are sent (HTML "send select
    // update notifications": "Set element's user validity to true").
    pub(crate) fn note_user_picked(&mut self, select: NodeId) {
        if let Some(had) = self.get(select).map(|n| n.state).filter(|s| s & STATE_USER_INTERACTED == 0) {
            self.set_state(select, had | STATE_USER_INTERACTED);
        }
    }
}

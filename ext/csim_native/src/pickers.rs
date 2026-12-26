// A customizable `<select>` (HTML §15.5.16, `appearance: base-select`): a drop-down of base appearance, which renders as a
// shadow tree of the browser's — a slot its first child goes to where that is a `<button>`, and the box of its options, its
// `::picker(select)`, where the rest of its children go. No tree of the page's shows either, so there is no shadow root
// here: the picker is a generated box of the select's (`dom::PICKER`), an element to the style engine and to the layout,
// whose parent is the select; and the button and the picker are what the select has assigned to it, and the rest what the
// picker has, as nodes are to a slot (`NodeData::assigned`) — which is what the flat tree is read from everywhere.
//
// A select has its picker for as long as it is of base appearance, which its style alone says: the style engine notes each
// select it comes to whose picker is to be made or let go of (`note_select`), and `settle` does, between two flushes — the
// second of them styling what the first had no picker to style in.

use style::properties::ComputedValues;
use style::values::computed::Appearance;

use crate::dom::{dom, NodeId, NodeKind, RealmArena, PICKER, STATE_POPOVER_OPEN};
use crate::style::{primary_style, StyleEngine};
use crate::walk::Side;

// Is `style` a select's or a picker's of base appearance?
pub(crate) fn is_base(style: &ComputedValues) -> bool {
    matches!(style.get_box().clone_appearance(), Appearance::BaseSelect | Appearance::Base)
}

impl RealmArena {
    // The picker of `select`, where it is rendered as a customizable drop-down.
    pub(crate) fn picker_of(&self, select: NodeId) -> Option<NodeId> {
        self.get(select)?.pseudo_box(PICKER)
    }
    // …where that is of base appearance too, so that its options are the page's to style and its user's to pick in it, and no
    // native one.
    pub(crate) fn base_picker_of(&self, select: NodeId) -> Option<NodeId> {
        self.picker_of(select).filter(|&p| primary_style(self, p).is_some_and(|s| is_base(&s)))
    }
    // …where it is showing, the options in it boxes of the page's: whatever its style is now, or none, a flush or the
    // select's removal closing it.
    pub(crate) fn open_picker_of(&self, select: NodeId) -> Option<NodeId> {
        self.picker_of(select).filter(|&p| self.shows(p))
    }
    // The select whose picker a press at `target`, the viewport point (`x`, `y`), opens or closes: one of a base picker
    // `target` is in, but in the picker — whose own box, what is in none of its elements, answers as the select.
    pub(crate) fn pressed_select(&self, target: NodeId, (x, y): (f64, f64)) -> Option<NodeId> {
        std::iter::successors(Some(target), |&n| crate::geometry::flat_parent(self, n))
            .take_while(|&n| self.get(n).is_some_and(|n| !n.is_picker()))
            .find(|&n| self.base_picker_of(n).is_some())
            .filter(|&s| !self.is_actually_disabled(s))
            .filter(|&s| {
                let shown = self.open_picker_of(s).and_then(|p| crate::geometry::rendered_box(self, p));
                !shown.is_some_and(|[l, t, w, h]| x >= l && x < l + w && y >= t && y < t + h)
            })
    }
    // …and the one in whose open picker `node` is, with the option it is in there: the option a user picks.
    pub(crate) fn picker_option(&self, node: NodeId) -> Option<(NodeId, NodeId)> {
        let option = self.html_ancestor(node, "option", true)?;
        self.pickable_select(option).filter(|&s| self.open_picker_of(s).is_some()).map(|select| (select, option))
    }
    // The style engine styled the select `id` as `style` has it: whether its picker is to be made, or let go of.
    pub(crate) fn note_select(&self, id: NodeId, style: &ComputedValues) {
        if self.customizable(id, style) != self.picker_of(id).is_some() {
            self.unsettled_selects.borrow_mut().push(id);
        }
    }
    // …and the picker `id`: whether it is to be closed, showing with no base appearance left.
    pub(crate) fn note_picker(&self, id: NodeId, style: &ComputedValues) {
        if self.shows(id) && !is_base(style) {
            self.unsettled_selects.borrow_mut().extend(self.get(id).and_then(|n| n.generated_of).map(|(select, _)| select));
        }
    }
    fn shows(&self, picker: NodeId) -> bool {
        self.get(picker).is_some_and(|n| n.state & STATE_POPOVER_OPEN != 0)
    }
    fn customizable(&self, select: NodeId, style: &ComputedValues) -> bool {
        is_base(style) && !self.is_list_box(select)
    }

    // The children of `select`, a customizable one, assigned to its button's slot and to its picker, as they are now: whether
    // that changed what either had.
    pub(crate) fn assign_picker(&mut self, engine: Option<&mut StyleEngine>, select: NodeId) {
        let Some((node, picker)) = self.get(select).and_then(|n| Some((n, n.pseudo_box(PICKER)?))) else { return };
        let first = node.children.iter().copied().find(|&c| self.is_element(c));
        let button = first.filter(|&c| self.get(c).is_some_and(|n| n.is_html_named("button")));
        let slottable = |c: NodeId| self.get(c).is_some_and(|n| matches!(n.kind, NodeKind::Element | NodeKind::Text));
        let rest: Vec<NodeId> = node.children.iter().copied().filter(|&c| Some(c) != button && slottable(c)).collect();
        let own: Vec<NodeId> = button.into_iter().chain([picker]).collect();
        self.assign_as_slot(engine, vec![(select, own), (picker, rest)]);
    }
    // …and each of `slots` given the nodes with it, the style engine told of what came to one or left it.
    fn assign_as_slot(&mut self, engine: Option<&mut StyleEngine>, slots: Vec<(NodeId, Vec<NodeId>)>) {
        let (changed, moved) = self.reassign(slots);
        if let Some(engine) = engine {
            moved.iter().for_each(|&n| engine.node_left(self, n));
            changed.iter().for_each(|&slot| engine.slot_assignment_changed(self, slot));
        }
        changed.iter().for_each(|&slot| self.note_restyled(slot));
    }
    fn make_picker(&mut self, engine: &mut StyleEngine, select: NodeId) {
        self.link_generated(select, PICKER);
        self.inert_sources = true;
        self.assign_picker(Some(engine), select);
    }
    fn drop_picker(&mut self, engine: &mut StyleEngine, select: NodeId, picker: NodeId) {
        self.hide_popover_quietly(picker);
        self.assign_as_slot(Some(engine), vec![(picker, Vec::new()), (select, Vec::new())]);
        self.unlink_generated(select, PICKER);
    }
}

// The pickers the last flush found to be made or let go of so: whether there was any, and the document is to be flushed
// again.
pub(crate) fn settle(engine: &mut StyleEngine, arena: &mut RealmArena) -> bool {
    if arena.unsettled_selects.get_mut().is_empty() {
        return false;
    }
    let mut settled = false;
    for select in std::mem::take(arena.unsettled_selects.get_mut()) {
        let Some(style) = primary_style(arena, select) else { continue };
        match (arena.customizable(select, &style), arena.picker_of(select)) {
            (true, None) => arena.make_picker(engine, select),
            (false, Some(picker)) => arena.drop_picker(engine, select, picker),
            (true, Some(picker)) if arena.shows(picker) && arena.base_picker_of(select).is_none() => arena.hide_popover_quietly(picker),
            _ => continue,
        }
        settled = true;
    }
    settled
}
// The document styled, every picker its styles ask for in its place (`StyleEngine::flush`).
pub(crate) fn flush(engine: &mut StyleEngine, arena: &mut RealmArena, now: f64) {
    engine.flush(arena, now);
    while settle(engine, arena) {
        engine.flush(arena, now);
    }
}

// ── Its user's: the picker opened and closed ─────────────────────────────────────────────────────────────────────────

// HTML "open the picker" of `select` (§4.10.7), its picker's popover shown and the focus given its selected option — else
// the first one that can be picked — for the user to move from there (Chrome; HTML leaves which has the focus to the user
// agent), and back to the select from it as it closes. (None: a script was terminated.)
pub(crate) fn open_picker(scope: &mut v8::PinScope<'_, '_>, select: NodeId) -> Option<()> {
    use crate::close_watchers::OrTerminated;
    let arena = &dom(scope).arena;
    let Some(picker) = arena.base_picker_of(select).filter(|_| !arena.is_actually_disabled(select)) else { return Some(()) };
    crate::popovers::show_popover(scope, picker, false, Some(select)).or_terminated()?;
    let arena = &mut dom(scope).arena;
    if arena.open_picker_of(select).is_none() {
        return Some(());
    }
    arena.previously_focused.insert(picker, select);
    let options = arena.picked_options(select).into_iter().chain(arena.list_of_options(select));
    let options: Vec<NodeId> = options.filter(|&o| !arena.option_disabled(o)).collect();
    // (…one the page hides, a placeholder, taking none)
    for option in options {
        if crate::focus::focusable_of(scope, option)? == Some(true) {
            return focus_option(scope, option);
        }
    }
    Some(())
}
// HTML "focus another option": the user's, which its picker scrolls to.
fn focus_option(scope: &mut v8::PinScope<'_, '_>, option: NodeId) -> Option<()> {
    crate::focus_update::focus_by_user(scope, option, true)
}
// …and closed, the focus back at it.
pub(crate) fn close_picker(scope: &mut v8::PinScope<'_, '_>, select: NodeId) -> Option<()> {
    use crate::close_watchers::OrTerminated;
    let Some(picker) = dom(scope).arena.open_picker_of(select) else { return Some(()) };
    crate::popovers::hide_popover(scope, picker, true, true, false, None).or_terminated()
}
// A press on `select`: its picker opened — the ring of the option that takes the focus not shown, but where the select's was
// (Chrome) — or closed, and the select focused then, as where a listener of the press left it no picker. Whether it opened.
pub(crate) fn press(scope: &mut v8::PinScope<'_, '_>, select: NodeId) -> Option<bool> {
    let closes = dom(scope).arena.open_picker_of(select).is_some();
    if closes {
        close_picker(scope, select)?;
    }
    let cid = dom(scope).arena.document_realm_of(select)?;
    crate::rendered::with_engine_in(scope, cid, |engine, arena, now| engine.flush(arena, now));
    let arena = dom(scope).arena.enter(cid);
    let shows_ring = arena.is_focus_visible(select);
    arena.pointer_modality |= !shows_ring;
    if closes || arena.base_picker_of(select).is_none() {
        crate::focus_update::focus_by_user(scope, select, false)?;
        return Some(false);
    }
    open_picker(scope, select)?;
    Some(dom(scope).arena.open_picker_of(select).is_some())
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "openPicker", open_op);
    crate::dom::register(scope, ns, "closePicker", close_op);
    crate::dom::register(scope, ns, "focusOption", focus_op);
}
// __dom.focusOption(option)
fn focus_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if let Some(option) = crate::node_handle::nid_of(scope, args.get(0)) {
        let _ = focus_option(scope, option);
    }
}
// __dom.openPicker(select), of any but a customizable one nothing / __dom.closePicker(select)
fn open_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if let Some(select) = crate::node_handle::nid_of(scope, args.get(0)) {
        let _ = open_picker(scope, select);
    }
}
fn close_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if let Some(select) = crate::node_handle::nid_of(scope, args.get(0)) {
        let _ = close_picker(scope, select);
    }
}

// What a key pressed at `at` does to a customizable select's picker (Chrome's keys: HTML leaves them to the user agent).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Key {
    // Closed: Space, Enter or an arrow opens it.
    Open(NodeId),
    // Open, the focus on an option: Enter or Space picks that, Tab closes it, and an arrow, Home, End or a page moves the
    // focus to another one — with none there it does nothing, and scrolls nothing.
    Pick(NodeId, NodeId),
    Close(NodeId),
    Focus(NodeId),
    Stay,
}
impl RealmArena {
    pub(crate) fn picker_key(&self, at: NodeId, key: &[u16], held: u32) -> Option<Key> {
        use crate::keys::{is_units, ALT, CTRL, META, SHIFT};
        let is = |name: &str| is_units(key, name);
        let arrow = is("ArrowDown") || is("ArrowUp") || is("ArrowLeft") || is("ArrowRight");
        if self.base_picker_of(at).is_some() {
            let opens = arrow || is("Enter") || (is(" ") && held & (CTRL | META | ALT) == 0);
            return (opens && self.open_picker_of(at).is_none() && !self.is_actually_disabled(at)).then_some(Key::Open(at));
        }
        let (select, option) = self.picker_option(at).filter(|&(_, o)| o == at)?;
        if is("Tab") && held & (CTRL | META | ALT) == 0 {
            return Some(Key::Close(select));
        }
        if held & (CTRL | META | ALT | SHIFT) != 0 {
            return None;
        }
        if is("Enter") || is(" ") {
            return Some(Key::Pick(select, option));
        }
        let moves = arrow || ["Home", "End", "PageUp", "PageDown"].iter().any(|name| is(name));
        moves.then(|| self.option_moved(select, option, key).filter(|&to| to != option).map_or(Key::Stay, Key::Focus))
    }
    // The one of `options` Page Up or Page Down moves the focus to from `option` in the picker of `select`: the first or the
    // last that shows whole, else a page away, the farthest that would show whole with it (Chrome).
    pub(crate) fn picker_page(&self, select: NodeId, option: NodeId, options: &[NodeId], forward: bool) -> Option<NodeId> {
        let picker = self.open_picker_of(select)?;
        let across = is_across(crate::walk::flow_sides(&*primary_style(self, picker)?)[1]);
        let extent = |[x, y, w, h]: [f64; 4]| if across { (x, w) } else { (y, h) };
        let (edge, page) = extent(crate::geometry::client_box(self, picker)?);
        let top = extent(crate::geometry::rendered_box(self, picker)?).0 + edge;
        let (at, size) = extent(crate::geometry::rendered_box(self, option)?);
        // (…whether an option shows whole, and whether it would with `option`)
        let place = |o: NodeId| crate::geometry::rendered_box(self, o).map(extent);
        let shows = |&o: &NodeId| place(o).is_some_and(|(start, length)| start >= top && start + length <= top + page);
        let near = |&o: &NodeId| place(o).is_some_and(|(start, length)| (start + length).max(at + size) - start.min(at) <= page);
        let from = options.iter().position(|&o| o == option)?;
        let ahead: Vec<NodeId> = if forward { options[from + 1..].to_vec() } else { options[..from].iter().rev().copied().collect() };
        let shown = ahead.iter().copied().take_while(shows).last();
        shown.or_else(|| ahead.iter().copied().take_while(near).last()).or_else(|| ahead.first().copied())
    }
}

// ── Its place ────────────────────────────────────────────────────────────────────────────────────────────────────────

// Where an open picker is placed: beside its select, as HTML's sheet has it — `position-area: self-block-end
// span-self-inline-end`, `position-try-order: most-block-size`, `position-try-fallbacks` the three other corners. No page's
// anchor positioning is modelled, so the layout is told the area and where in it the picker sits: found of the select's
// box, which a pass has to lay out first, and of the picker's own size, which the next one does (`place_pickers`).
#[derive(Clone)]
pub(crate) struct Place {
    // The rect of the viewport it is laid out in, the sides of that it is at (each axis's), and what an `auto` minimum
    // inline size is, its select's.
    pub(crate) area: [f64; 4],
    pub(crate) at: [Side; 2],
    pub(crate) min_inline: f64,
    found_of: FoundOf,
    // The corners in the order they are tried, the one being tried — past them, none it fits — and the size the picker had
    // as it was settled.
    corners: Vec<Corner>,
    tried: usize,
    settled: Option<[f64; 2]>,
}
// The block side and the inline side of its select a picker is at, which reaches from there to the viewport's edge.
type Corner = [Side; 2];
// What a place is found of: the select's box on the viewport, the viewport and whether the page's blocks are laid out
// across it, and the sides the picker flows between.
#[derive(Clone, PartialEq)]
struct FoundOf {
    anchor: [f64; 4],
    viewport: [f64; 2],
    vertical: bool,
    flow: [Side; 4],
}
impl Place {
    // (`kept`: the corner it was at till its select moved, or it changed its own size, which it keeps for as long as it fits
    // there: CSS Anchor Positioning 1's "last successful position option")
    fn new(found_of: FoundOf, kept: Option<Corner>) -> Place {
        let min_inline = found_of.anchor[if is_across(found_of.flow[0]) { 3 } else { 2 }];
        let mut place = Place { area: [0.0; 4], at: [Side::Left, Side::Top], min_inline, found_of, corners: Vec::new(), tried: 0, settled: None };
        place.corners = kept.into_iter().chain(place.by_room()).collect();
        place.try_corner(0);
        place
    }
    // The corners, the roomiest in the page's block axis first (Chrome: a vertical select's is at its block-end however
    // little room there is).
    fn by_room(&self) -> [Corner; 4] {
        let [block_start, block_end, inline_start, inline_end] = self.found_of.flow;
        let mut corners = [self.declared(), [block_start, inline_start], [block_end, inline_end], [block_start, inline_end]];
        let room = |corner: &Corner| self.area_at(*corner).0[if self.found_of.vertical { 2 } else { 3 }];
        corners.sort_by(|a, b| room(b).total_cmp(&room(a)));
        corners
    }
    // …and the one its sheet declares: at the select's block-end, and reaching to the inline end from its inline start.
    fn declared(&self) -> Corner {
        [self.found_of.flow[1], self.found_of.flow[2]]
    }
    // The corner it is settled at, where it fits that.
    fn fits(&self) -> Option<Corner> {
        self.corners.get(self.tried).copied().filter(|_| self.settled.is_some())
    }
    // The select's start and size along an axis, and the viewport's size.
    fn along(&self, across: bool) -> (f64, f64, f64) {
        let FoundOf { anchor: [x, y, w, h], viewport: [vw, vh], .. } = self.found_of;
        if across { (x, w, vw) } else { (y, h, vh) }
    }
    // The area at a corner, and the sides of it the picker is at.
    fn area_at(&self, [block, inline]: Corner) -> ([f64; 4], [Side; 2]) {
        // (…a select off the viewport reaching from there: CSS Anchor Positioning 1 §3.1)
        let beside = {
            let (start, size, limit) = self.along(is_across(block));
            if is_far(block) { (start + size, limit.max(start + size), opposite(block)) } else { (start.min(0.0), start, opposite(block)) }
        };
        let over = {
            let (start, size, limit) = self.along(is_across(inline));
            if is_far(inline) { (start.min(0.0), start + size, inline) } else { (start, limit.max(start + size), inline) }
        };
        let ((left, right, x), (top, bottom, y)) = if is_across(block) { (beside, over) } else { (over, beside) };
        ([left, top, right - left, bottom - top], [x, y])
    }
    fn try_corner(&mut self, corner: usize) {
        (self.area, self.at) = self.area_at(self.corners.get(corner).copied().unwrap_or(self.declared()));
        self.tried = corner;
    }
    // The picker laid out in the area, its margin box as large as `size`: whether it is to be laid out again, at another
    // corner — the first it overflows in neither axis — or, where there is none, at the declared one, moved along each axis
    // it overflows to stay in the viewport (CSS Anchor Positioning 1 §4.2).
    fn fitted(&mut self, size: [f64; 2]) -> bool {
        const EPSILON: f64 = 0.01;
        if self.settled.is_some_and(|settled| settled == size) {
            return false;
        }
        let kept = self.fits();
        if self.settled.take().is_some() {
            *self = Place::new(self.found_of.clone(), kept);
            // (…a corner it keeps the one it was laid out at just now)
            if kept.is_none() {
                return true;
            }
        }
        let over = |axis: usize| size[axis] > self.area[axis + 2] + EPSILON;
        let overflows = [over(0), over(1)];
        let none = self.corners.len();
        if self.tried > none || overflows == [false, false] {
            self.settled = Some(size);
            return false;
        }
        if self.tried < none {
            self.try_corner(self.tried + 1);
            return true;
        }
        for axis in (0..2).filter(|&axis| overflows[axis]) {
            let (start, room, full) = (self.area[axis], self.area[axis + 2], self.found_of.viewport[axis]);
            let near = if is_far(self.at[axis]) { start + room - size[axis] } else { start };
            (self.area[axis], self.area[axis + 2]) = (near.min(full - size[axis]).max(0.0), size[axis]);
        }
        self.tried = none + 1;
        true
    }
}

fn is_across(side: Side) -> bool {
    matches!(side, Side::Left | Side::Right)
}
fn is_far(side: Side) -> bool {
    matches!(side, Side::Right | Side::Bottom)
}
fn opposite(side: Side) -> Side {
    match side {
        Side::Left => Side::Right,
        Side::Right => Side::Left,
        Side::Top => Side::Bottom,
        Side::Bottom => Side::Top,
    }
}

impl RealmArena {
    pub(crate) fn picker_place(&self, picker: NodeId) -> Option<&Place> {
        self.picker_places.get(&picker).filter(|_| self.in_top_layer(picker))
    }
    // The open pickers put beside their selects as the last pass laid both out: whether any is to be laid out again there.
    pub(crate) fn place_pickers(&mut self) -> bool {
        if self.picker_places.is_empty() && !self.open_pickers().any(|_| true) {
            return false;
        }
        let open: Vec<NodeId> = self.open_pickers().collect();
        self.picker_places.retain(|p, _| open.contains(p));
        let mut moved = false;
        for picker in open {
            let Some((select, _)) = self.get(picker).and_then(|n| n.generated_of) else { continue };
            let (Some(anchor), Some(css)) = (crate::geometry::rendered_box(self, select), primary_style(self, picker)) else { continue };
            let Some([.., w, h]) = crate::geometry::own_box(self, picker) else { continue };
            let margins = crate::geometry::declared_edges(self, picker).unwrap_or_default();
            let vertical = self.layout_root.is_some_and(|root| crate::writing_modes::is_vertical(crate::walk::principal_wm(self, root)));
            let found_of = FoundOf { anchor, viewport: self.viewport, vertical, flow: crate::walk::flow_sides(&css) };
            let again = match self.picker_places.get_mut(&picker) {
                Some(place) if place.found_of == found_of => place.fitted([w + margins[1] + margins[3], h + margins[0] + margins[2]]),
                place => {
                    let kept = place.filter(|place| place.found_of.flow == found_of.flow).and_then(|place| place.fits());
                    self.picker_places.insert(picker, Place::new(found_of, kept));
                    true
                }
            };
            if again {
                self.note_restyled(picker);
                moved = true;
            }
        }
        moved
    }
    fn open_pickers(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.top_layer.iter().copied().filter(|&p| self.get(p).is_some_and(|n| n.is_picker()))
    }
    // Something of the document scrolled: an open picker goes with its select.
    pub(crate) fn pickers_scrolled(&self) {
        self.open_pickers().for_each(|p| self.note_restyled(p));
    }
}

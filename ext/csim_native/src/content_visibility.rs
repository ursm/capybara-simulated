// `content-visibility: auto` (CSS Containment 2 §4) and the last remembered size (CSS Sizing 4 §5.2): which of the boxes that
// may skip their contents do, and the size each element was when it last showed them.
//
// An `auto` box skips its contents while it is not RELEVANT TO THE USER: nowhere near the viewport, and neither it nor
// anything in it focused, selected, in the top layer or captured in a view transition. How near it is is determined at each
// rendering update, on the layout of that update, and takes effect at the next one — but the first time, which does at once,
// the page laid out again before its resize observations (§4.4, "update content relevancy for a document"; Chrome 159 —
// Firefox 162 has the next update start with it). The focus, the selection and the top layer tell at once, by a script's next
// read (both engines, but for what leaves the top layer, at the next update: both).
//
// What is skipped is styled and laid out all the same, as it always was here, so what a script or a driver reads of it is what
// a browser lays out as it is asked: the box alone has the size it has with nothing in it, and what it holds is not painted,
// hit, observed or in an `innerText`.

use std::cell::{Cell, RefCell};

use rustc_hash::FxHashSet;
use style::computed_values::content_visibility::T as Value;
use style::properties::ComputedValues;
use style::values::computed::ContainIntrinsicSize;

use crate::dom::{realm, realm_id, NodeId, RealmArena, RealmState};
use crate::geometry::{flat_ancestors, flat_ancestry, flat_inclusive_ancestor, flat_parent};
use crate::observation_list::ObservationList;
use crate::observations::CONTENT_VISIBILITY;

// How far from the viewport a box is still near it, by the viewport's size: Chrome's, which css-contain-2 leaves to the user
// agent ("a margin of 50% is suggested as a reasonable default": Firefox's).
const MARGIN: f64 = 1.5;

// How many times an update lays the page out for what the last layout showed: boxes in boxes, each seen for the first time.
const MOST_ROUNDS: usize = 32;

// An element that is `auto`, or was and is told apart by it still, or remembers a size.
#[derive(Default)]
pub(crate) struct Known {
    auto: bool,
    // Whether it was near the viewport as last determined: not at all yet, nor since it was last out of the document.
    near: Option<bool>,
    // …and as it has taken effect.
    seen: bool,
    // Whether the focus, the selection or the top layer has it, or something in it.
    held: bool,
    // Whether its page was last told it skips its contents.
    told: Option<bool>,
    // The axes it remembers its size in, `[inline, block]`, and what it was.
    remembers: [bool; 2],
    size: [Option<f64>; 2],
}
impl Known {
    fn relevant(&self) -> bool {
        self.seen || self.held
    }
}

#[derive(Default)]
pub(crate) struct ContentVisibility {
    // In the order they were first styled.
    known: RefCell<ObservationList<Known>>,
    // Whether any element was ever styled to skip its contents, always or away from the viewport.
    skipping: Cell<bool>,
    // Whether the document is drawn as it is, with no rendering update to tell what is near a viewport: an SVG image's.
    shows_all: bool,
    // The elements styled since that was last taken in (`RealmArena::settle_content`): the style of one a transition starts for
    // is not its last until then.
    restyled: RefCell<Vec<NodeId>>,
    // What has left the top layer since the last update, which has it until then (HTML's "request an element to be removed from
    // the top layer") — or the parent of what was removed with it.
    left: RefCell<Vec<NodeId>>,
    // …and the tree it was last looked at in.
    held_in: Cell<Option<u32>>,
    // The range selected in the document, as last looked at.
    selected: Cell<Option<Range>>,
    // The layout generation the last update left (observations.rs `due`).
    last_generation: Option<u32>,
}
type Range = [(NodeId, u32); 2];

impl ContentVisibility {
    pub(crate) fn any(&self) -> bool {
        !self.known.borrow().is_empty()
    }
    // Its document gives way to another.
    pub(crate) fn reset(&mut self) {
        *self = ContentVisibility { shows_all: self.shows_all, ..Default::default() };
    }
    pub(crate) fn may_skip(&self) -> bool {
        self.skipping.get()
    }
    pub(crate) fn show_all(&mut self) {
        self.shows_all = true;
    }
    pub(crate) fn forget(&mut self, id: NodeId) {
        self.known.get_mut().remove(id);
    }
    // `id` was styled, with `style` (none: it is not displayed, and stays as it was).
    pub(crate) fn styled(&self, id: NodeId, style: Option<&ComputedValues>) {
        let Some(style) = style.filter(|s| !s.get_box().clone_display().is_none()) else { return };
        let visible = style.get_box().content_visibility == Value::Visible;
        if !visible {
            self.skipping.set(true);
        }
        if !visible || remembers(style) != [false; 2] || self.any() && self.known.borrow().contains(id) {
            self.restyled.borrow_mut().push(id);
        }
    }
    // …which it is known by from now on: whether it was not before, and whether it has just become `auto`. One no longer to
    // remember its size in an axis forgets it at once (both engines, where the text waits for the resize observations).
    fn settle(&self, id: NodeId, style: &ComputedValues) -> [bool; 2] {
        let mut all = self.known.borrow_mut();
        let visibility = style.get_box().content_visibility;
        let remembers = remembers(style);
        let new = !all.contains(id);
        if new {
            if visibility != Value::Auto && remembers == [false; 2] {
                return [false; 2];
            }
            all.push(id, Known::default());
        }
        let Some(known) = all.get_mut(id) else { return [false; 2] };
        // (…one hidden is as if it had never been shown: both)
        if visibility == Value::Hidden {
            *known = Known { size: known.size, ..Known::default() };
        }
        let auto = visibility == Value::Auto;
        let became = auto && !std::mem::replace(&mut known.auto, auto);
        known.auto = auto;
        known.remembers = remembers;
        for (size, _) in known.size.iter_mut().zip(remembers).filter(|(_, remembers)| !remembers) {
            *size = None;
        }
        [new, became]
    }
    // `id` was taken out of its tree, and nothing in it is focused or in the top layer any more: how near the viewport it is is
    // determined anew where it is put back. Whether it remembers a size, which it forgets at the next update if it is not put
    // back by then.
    pub(crate) fn removed(&mut self, id: NodeId) -> bool {
        self.known.get_mut().get_mut(id).is_some_and(|known| {
            (known.near, known.held) = (None, false);
            known.size != [None; 2]
        })
    }
    // What is known of `id`, whose document is another realm's now…
    pub(crate) fn give_up(&mut self, id: NodeId) -> Option<Known> {
        self.known.get_mut().remove(id)
    }
    // …which knows it as `known`.
    pub(crate) fn take_over(&mut self, id: NodeId, known: Known) {
        self.skipping.set(true);
        self.known.get_mut().push(id, known);
    }
    // Whether `id`, `auto`, is relevant to the user.
    fn relevant(&self, id: NodeId) -> bool {
        self.shows_all || self.known.borrow().get(id).is_some_and(Known::relevant)
    }
    // The size `id`, of `style`, remembers of its contents, `[width, height]`, in the axes it does.
    fn remembered(&self, id: NodeId, style: &ComputedValues) -> [Option<f64>; 2] {
        let zoom = f64::from(style.effective_zoom.value());
        let size = self.known.borrow().get(id).map_or([None; 2], |known| known.size);
        turned(style, size).map(|size| size.map(|size| size * zoom))
    }
}
// `[inline, block]` of a box of `style` as `[width, height]`, and the other way round.
fn turned<T>(style: &ComputedValues, [a, b]: [T; 2]) -> [T; 2] {
    if style.writing_mode.is_vertical() { [b, a] } else { [a, b] }
}

// The axes an element of `style` remembers its size in, `[inline, block]`: those its `contain-intrinsic-size` has `auto` in, and
// both where its `content-visibility` is (both engines and the WPT, where the text asks for the keyword).
fn remembers(style: &ComputedValues) -> [bool; 2] {
    let position = style.get_position();
    let auto = |size: &ContainIntrinsicSize| {
        is_auto(style) || matches!(size, ContainIntrinsicSize::AutoLength(_) | ContainIntrinsicSize::AutoNone)
    };
    turned(style, [auto(&position.contain_intrinsic_width), auto(&position.contain_intrinsic_height)])
}
pub(crate) fn is_auto(style: &ComputedValues) -> bool {
    style.get_box().content_visibility == Value::Auto
}
// …and the size element `id` has for its contents, `[width, height]`, while it skips them, where it remembers one.
pub(crate) fn size_skipped(arena: &RealmArena, id: NodeId, style: &ComputedValues) -> [Option<f64>; 2] {
    if skips(arena, id, style) { arena.content_visibility.remembered(id, style) } else { [None; 2] }
}

// Whether element `id`, of `style`, skips its contents: `content-visibility` hides them, or is `auto` and they are not relevant
// to the user.
pub(crate) fn skips(arena: &RealmArena, id: NodeId, style: &ComputedValues) -> bool {
    may_skip(arena, id, style) && (style.get_box().content_visibility == Value::Hidden || !arena.content_visibility.relevant(id))
}
// Whether `id` is in contents a box around it skips.
pub(crate) fn in_skipped_contents(arena: &RealmArena, id: NodeId) -> bool {
    arena.content_visibility.may_skip() && flat_ancestors(arena, id).any(|at| crate::rendered::skips(arena, at))
}
// …that `other` is not in.
pub(crate) fn skipped_apart(arena: &RealmArena, id: NodeId, other: NodeId) -> bool {
    arena.content_visibility.may_skip()
        && flat_ancestors(arena, id)
            .find(|&at| crate::rendered::skips(arena, at))
            .is_some_and(|around| !flat_inclusive_ancestor(arena, around, other))
}
// Whether element `id` hides its contents, whatever the user looks at: `content-visibility: hidden` (a `hidden=until-found`'s,
// in the UA sheet), whose contents are in no tab order and no driver's text, where those an `auto` box skips are.
pub(crate) fn hides(arena: &RealmArena, id: NodeId, style: &ComputedValues) -> bool {
    style.get_box().content_visibility == Value::Hidden && may_skip(arena, id, style)
}
// …and whether `id`, in the top layer, is in contents hidden so: it has no box at all (css-contain-2 §4 "skips its contents";
// Chrome — Firefox lays it out, and neither paints nor hits it).
pub(crate) fn hidden_from_top_layer(arena: &RealmArena, id: NodeId) -> bool {
    arena.content_visibility.may_skip()
        && arena.in_top_layer(id)
        && flat_ancestors(arena, id).any(|at| crate::rendered::hides_contents(arena, at))
}
// …or may, wherever the user looks: a box that can take size containment, which is what `content-visibility` applies to.
pub(crate) fn may_skip(arena: &RealmArena, id: NodeId, style: &ComputedValues) -> bool {
    let b = style.get_box();
    b.content_visibility != Value::Visible && arena.is_element(id) && crate::geometry::takes_size_containment(arena, id, &b.clone_display())
}

impl RealmState {
    // The next rendering update is to see to the content visibility of the document.
    pub(crate) fn owe_content_visibility(&self) {
        self.note_observers();
        self.owe_observations(CONTENT_VISIBILITY);
    }
}
impl RealmArena {
    // The `auto` elements that have a box `content-visibility` applies to.
    fn auto_elements(&self) -> Vec<NodeId> {
        let known = self.content_visibility.known.borrow();
        let autos = known.iter().filter(|(_, _, known)| known.auto).map(|(_, id, _)| id);
        autos.filter(|&id| crate::style::primary_style(self, id).is_some_and(|style| may_skip(self, id, &style))).collect()
    }
    // …of which how near the viewport is told: not those in contents that are hidden, which nobody sees wherever they are, and
    // whose page is told nothing of them (Chrome, Firefox).
    fn watched_elements(&self) -> Vec<NodeId> {
        let mut ids = self.auto_elements();
        ids.retain(|&id| !flat_ancestors(self, id).any(|at| crate::rendered::hides_contents(self, at)));
        ids
    }
    // What `change` makes of each of `ids`, laid out again where it starts or stops skipping its contents: whether any does.
    fn change_known(&self, ids: &[NodeId], mut change: impl FnMut(NodeId, &mut Known)) -> bool {
        let mut turned = Vec::new();
        for &id in ids {
            let mut all = self.content_visibility.known.borrow_mut();
            let Some(known) = all.get_mut(id) else { continue };
            let was = known.relevant();
            change(id, known);
            if known.relevant() != was {
                turned.push(id);
            }
        }
        turned.iter().for_each(|&id| self.note_restyled(id));
        !turned.is_empty()
    }
    // The focus, the selection or the top layer moved: what it has now is relevant to the user, and what it had is no more.
    pub(crate) fn hold_content(&self) {
        if self.content_visibility.any() {
            self.hold(&self.auto_elements());
            self.owe_content_visibility();
        }
    }
    // …`id` leaving the top layer.
    pub(crate) fn release_content(&self, id: NodeId) {
        if self.content_visibility.any() {
            self.content_visibility.left.borrow_mut().push(id);
            self.owe_content_visibility();
        }
    }
    // What the page's last restyle and the changes to its tree make of its boxes: those `content-visibility` applies to, and
    // what the focus, the selection and the top layer hold, that put in another place or a box in its way made `auto`.
    pub(crate) fn settle_content(&self) {
        let watched = &self.content_visibility;
        let mut unheld = false;
        for id in watched.restyled.take() {
            let Some(style) = crate::style::primary_style(self, id) else { continue };
            let [new, became] = watched.settle(id, &style);
            if new {
                self.owe_content_visibility();
            }
            unheld |= became;
        }
        if !watched.any() {
            return;
        }
        let tree = self.generations.get(crate::dom::GEN_SETTLE);
        let moved = watched.held_in.replace(Some(tree)) != Some(tree);
        if unheld || moved {
            self.hold(&self.auto_elements());
        }
    }
    // Whether any of `ids` starts or stops skipping its contents, by what holds them now.
    fn hold(&self, ids: &[NodeId]) -> bool {
        let holders = self.content_holders();
        let selected = self.content_visibility.selected.get();
        self.change_known(ids, |id, known| known.held = holders.contains(&id) || selected.is_some_and(|range| self.selects(id, range)))
    }
    // The elements the focus or the top layer is in, that a view transition shows something of, or that a box shown elsewhere
    // is placed by something in (css-anchor-position-1 §2.5; Chrome, Firefox not yet).
    fn content_holders(&self) -> FxHashSet<NodeId> {
        let left = self.content_visibility.left.borrow();
        // (…a frame being focused by what is in it, or itself, which shows nothing: Firefox — Chrome where it is itself)
        let focus = self.focus.filter(|&id| !self.get(id).is_some_and(|n| n.is_frame()));
        let holding = focus.into_iter().chain(self.top_layer.iter().copied()).chain(left.iter().copied()).chain(self.shown_in_transition());
        let mut holders: FxHashSet<_> = holding.flat_map(|at| flat_ancestry(self, at)).collect();
        for (placed, anchor) in self.anchors.targets() {
            if !in_skipped_contents(self, placed) {
                let block = self.get(placed).and_then(|n| n.containing_block);
                holders.extend(flat_ancestry(self, anchor).take_while(|&at| block.is_none_or(|block| !flat_inclusive_ancestor(self, at, block))));
            }
        }
        holders
    }
    // Whether `id` or anything in it is selected by `range`: a caret in it too.
    fn selects(&self, id: NodeId, [start, end]: Range) -> bool {
        if flat_inclusive_ancestor(self, id, start.0) || flat_inclusive_ancestor(self, id, end.0) {
            return true;
        }
        // (…or the host of the shadow tree it is in)
        let host = |&at: &NodeId| self.get(self.root_of(at)).and_then(|root| root.host);
        let root = self.root_of(start.0);
        std::iter::successors(Some(id), host).find(|&at| self.root_of(at) == root).is_some_and(|at| crate::rendered::intersects(self, at, (start, end), None))
    }
    // The size of each element that is to remember it, and that shows its contents, itself shown (CSS Sizing 4 §5.2.1) — none for
    // one that is out of the document by now, where the text has it keep the last (both engines and the WPT).
    fn remember_sizes(&self) {
        for (_, id, known) in self.content_visibility.known.borrow_mut().iter_mut() {
            if !self.is_connected(id) {
                known.size = [None; 2];
            }
        }
        let ids: Vec<_> = self.content_visibility.known.borrow().iter().filter(|(_, _, known)| known.remembers != [false; 2]).map(|(_, id, _)| id).collect();
        let kept = crate::clip_path::Clips::default();
        for id in ids {
            let Some(style) = crate::style::primary_style(self, id).filter(|style| !skips(self, id, style)) else { continue };
            let Some([_, _, width, height, ..]) = crate::geometry::observed_sizes(self, id).filter(|_| !self.in_skipped_contents(id, &kept)) else { continue };
            if let Some(known) = self.content_visibility.known.borrow_mut().get_mut(id) {
                let now = turned(&style, [width, height]);
                known.size = [0, 1].map(|axis| known.remembers[axis].then_some(now[axis]));
            }
        }
    }
}

// Document `doc`'s selection moved, to `range`: `hold_content`, its page told.
pub(crate) fn hold_selection(scope: &mut v8::PinScope<'_, '_>, doc: NodeId, range: Option<Range>) {
    let Some(cid) = crate::dom::dom(scope).arena.get(doc).map(|doc| doc.realm) else { return };
    let arena = realm(scope, cid);
    if arena.content_visibility.any() {
        arena.content_visibility.selected.set(range);
        arena.hold_content();
        crate::observations::owe(scope, cid, CONTENT_VISIBILITY);
        tell(scope, cid);
    }
}
// …and `id` is to be scrolled to: what skips it shown first, and the page laid out with it (both engines, where css-contain-2
// §4.4 has the size the box has skipping it; for the box itself, the text's and Firefox's, Chrome shows its contents too).
pub(crate) fn open_around(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) {
    let around = flat_parent(realm(scope, cid), id);
    open(scope, cid, id, around);
}
// …`id` the target of a fragment, whose own contents are too (both).
pub(crate) fn open_target(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) {
    open(scope, cid, id, Some(id));
}
fn open(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, from: Option<NodeId>) {
    let arena = realm(scope, cid);
    if !arena.content_visibility.any() {
        return;
    }
    let around: Vec<_> = from.into_iter().flat_map(|at| flat_ancestry(arena, at)).collect();
    let around: Vec<_> = arena.auto_elements().into_iter().filter(|id| around.contains(id)).collect();
    let opened = arena.change_known(&around, |_, known| (known.near, known.seen) = (Some(true), true));
    if opened {
        crate::observations::owe(scope, cid, CONTENT_VISIBILITY);
        tell(scope, cid);
        let _ = crate::walk_ops::lay_out_for(scope, cid, id);
    }
}

// __dom.updateContentVisibility(selection) — the rendering update's "update content relevancy for a document" (css-contain-2
// §4.2), `selection` the state of the document's: what the last update determined takes effect, and how near the viewport each
// `auto` box is is determined on the layout that leaves — for the first time, to take effect at once, the page laid out again
// for the boxes in those; then the sizes to be remembered are.
fn update_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    if !crate::observations::due(scope, cid, CONTENT_VISIBILITY, |st| &mut st.content_visibility.last_generation) {
        return;
    }
    let (_, range) = crate::selection::caret_points(scope, cid, args.get(0));
    let arena = realm(scope, cid);
    arena.content_visibility.selected.set(range);
    arena.content_visibility.left.borrow_mut().clear();
    let mut ids = arena.watched_elements();
    arena.change_known(&ids, |_, known| known.seen = known.near.unwrap_or(known.seen));
    arena.hold(&ids);
    let framed = arena.live_container(cid).is_some() && !ids.is_empty();
    arena.note_foreign(cid, crate::foreign_observations::CONTENT_VISIBILITY, framed);
    for _ in 0..MOST_ROUNDS {
        crate::geometry::lay_out_documents_around(scope, cid, ids.clone());
        // (…a box placed by what is in one, by that layout)
        let held = realm(scope, cid).hold(&ids);
        let kept = crate::clip_path::Clips::default();
        let near: Vec<bool> = ids.iter().map(|&id| crate::intersection::is_near_viewport(scope, id, MARGIN, &kept)).collect();
        let mut near = near.into_iter();
        let arena = realm(scope, cid);
        let shown = arena.change_known(&ids, |_, known| {
            let near = near.next().unwrap_or(false);
            if known.near.replace(near).is_none() {
                known.seen = near;
            }
        });
        if !shown && !held {
            break;
        }
        // (…and any in those that had no box before)
        ids = arena.watched_elements();
    }
    let arena = realm(scope, cid);
    arena.remember_sizes();
    // (…what that determined to take effect at the next, of those looked at: one that has lost its box meanwhile never does)
    let owed = {
        let known = arena.content_visibility.known.borrow();
        ids.iter().filter_map(|&id| known.get(id)).any(|known| known.near.is_some_and(|near| near != known.seen))
    };
    if owed {
        crate::observations::owe(scope, cid, CONTENT_VISIBILITY);
    }
    tell(scope, cid);
}

// Realm `cid`'s page told of each `auto` box that has started or stopped skipping its contents since it was last told, a task
// each (css-contain-2 §4.3) — and of one first looked at, whichever it does (both engines and the WPT).
fn tell(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    let changes: Vec<_> = realm(scope, cid).content_visibility.known.borrow_mut().iter_mut().filter_map(|(_, id, known)| {
        let skips = !known.relevant();
        let asked = known.auto && (known.near.is_some() || !skips) && known.told != Some(skips);
        asked.then(|| (id, *known.told.insert(skips)))
    }).collect();
    for (id, skips) in changes {
        let Some(fire) = crate::dom::host_step(scope, "fireContentVisibilityChange") else { return };
        let element = crate::dom::node_value(scope, Some(id));
        let skips = v8::Boolean::new(scope, skips).into();
        crate::timers::queue_task_at(scope, cid, fire, &[element, skips]);
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "updateContentVisibility", update_op);
    crate::dom::register(scope, ns, "inSkippedContents", in_skipped_contents_op);
}

// __dom.inSkippedContents(nid) -> whether the element is in contents a box around it skips, `auto` or hidden.
fn in_skipped_contents_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    let skipped = crate::rendered::with_engine_in(scope, cid, |engine, arena, now| {
        engine.flush(arena, now);
        in_skipped_contents(arena, id)
    });
    rv.set_bool(skipped == Some(true));
}

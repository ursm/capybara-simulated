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
// What is skipped is styled, and not painted, hit, observed or in an `innerText`: the box has the size it has with nothing in
// it, and is laid out so (`leaves_out`) until something asks for the layout of what it holds — a script or the driver that
// measures a node in it, or a read that may need any of the page's boxes (walk_ops.rs `lay_out_realm`) — which lays that out
// for as long as it is skipped (css-contain-2 §4: a user agent "should avoid as much layout/rendering work as possible").

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;

use rustc_hash::{FxHashMap, FxHashSet};
use style::computed_values::content_visibility::T as Value;
use style::properties::ComputedValues;
use style::values::computed::ContainIntrinsicSize;

use crate::dom::{realm, realm_id, NodeId, RealmArena, RealmState};
use crate::geometry::{flat_ancestors, flat_ancestry, flat_children, flat_inclusive_ancestor, flat_parent, unskipped_scroll_size};
use crate::observation_list::ObservationList;
use crate::observations::CONTENT_VISIBILITY;

// How far from the viewport a box is still near it, by the viewport's size: Chrome's, which css-contain-2 leaves to the user
// agent ("a margin of 50% is suggested as a reasonable default": Firefox's).
const MARGIN: f64 = 1.5;

// How many times an update lays the page out for what the last layout showed: boxes in boxes, each seen for the first time.
const MOST_ROUNDS: usize = 32;

// How many boxes have their skipped contents laid out one by one, each a layout of its own, before the next that is asked for
// lays out those of every box: a script that measures something in each card of a list.
const MOST_OPENED: usize = 8;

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
    // Whether the next update has something to see to whatever the last one looked at, and what that was.
    asked: Cell<bool>,
    looked: Option<Looked>,
    // The elements known, as the last update left them, and what they are in: a box among these moves one as it moves.
    around: FxHashSet<NodeId>,
    // The boxes a script has measured something in while they skipped it, by the innermost of them around that, each with its
    // scrollable overflow region's size as it was then (`RealmArena::measure_skipped`).
    measured: RefCell<FxHashMap<NodeId, Measured>>,
    // The boxes whose skipped contents are laid out, something having asked for them, those the last layout left the contents of
    // out, and whether the next is to lay out more.
    opened: RefCell<FxHashSet<NodeId>>,
    left_out: RefCell<FxHashSet<NodeId>>,
    asked_for: Cell<bool>,
}
type Range = [(NodeId, u32); 2];
// Which skipped contents are asked for (`RealmArena::ask_for_contents`).
#[derive(Clone, Copy)]
pub(crate) enum Contents<'a> {
    // All there are,
    All,
    // …those any of these is in,
    Around(&'a [NodeId]),
    // …those and, of each that scrolls to them, its own,
    Scrollers(&'a [NodeId]),
    // …or, of one, its own and those of what is in it.
    Within(NodeId),
}

// What tells of a rendering update that its boxes are where the last one looked at them: the changes that may have moved one
// (scroll_stirs.rs), how far the page is scrolled, the faces its text is set in and its viewport — but amid a view transition,
// which shows them as it goes.
#[derive(PartialEq)]
struct Looked {
    stirs: u64,
    scrolled: u32,
    fonts: u64,
    viewport: [f64; 2],
    in_transition: bool,
}
struct Measured {
    size: [f64; 4],
    // …the boxes it was measured on (dom.rs `boxes_epoch`), and the size of its own.
    boxes: u64,
    own: [f64; 2],
}

// What a range selects, asked of many boxes: what its ends are in, and, where it is not a caret, those two ends.
struct Selection {
    holders: FxHashSet<NodeId>,
    ends: Option<[End; 2]>,
}
// An end of a range as the flat tree has it: at `node`, all of which is in the range or, not `whole`, none of what is in it; and the
// place of the child towards it in each node it is in.
struct End {
    node: NodeId,
    whole: bool,
    places: FxHashMap<NodeId, usize>,
}
impl End {
    // The end at `offset` in `node`: before its child there, or, where the range `closes`, after the one before that — or the
    // nearest that is shown somewhere, of a shadow host's.
    fn of(arena: &RealmArena, (node, offset): (NodeId, u32), closes: bool) -> End {
        // (…a shadow root's in its host)
        let shown = arena.get(node).and_then(|n| n.host).filter(|_| !arena.is_element(node)).unwrap_or(node);
        let children = arena.get(node).map_or(&[][..], |n| &n.children);
        let (before, after) = children.split_at((offset as usize).min(children.len()));
        let child = |id: &&NodeId| flat_parent(arena, **id).is_some();
        let (at, selects) = if closes { (before.iter().rev().find(child), !before.is_empty()) } else { (after.iter().find(child), !after.is_empty()) };
        let node = at.copied().unwrap_or(shown);
        let ancestry: Vec<_> = flat_ancestry(arena, node).collect();
        let places = ancestry.windows(2).map(|pair| (pair[1], flat_place(arena, pair[1], pair[0]))).collect();
        End { node, whole: selects || children.is_empty(), places }
    }
    // Where `id` is against it: Equal in `node`, None where they are in no one tree.
    fn place_of(&self, arena: &RealmArena, id: NodeId) -> Option<Ordering> {
        let mut child = None;
        for at in flat_ancestry(arena, id) {
            if at == self.node {
                return Some(Ordering::Equal);
            }
            if let (Some(theirs), Some(child)) = (self.places.get(&at), child) {
                return Some(flat_place(arena, at, child).cmp(theirs));
            }
            child = Some(at);
        }
        None
    }
}
// `child`'s place among the children `parent` has in the flat tree: last where it is none it lists, a `<details>`'s contents.
fn flat_place(arena: &RealmArena, parent: NodeId, child: NodeId) -> usize {
    let Some(node) = arena.get(parent) else { return 0 };
    if node.shadow_root.is_none() && node.assigned.is_empty() && arena.parent_of(child) == Some(parent) {
        return arena.child_index(child);
    }
    flat_children(arena, node).iter().position(|&c| c == child).unwrap_or(usize::MAX)
}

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
        self.measured.get_mut().remove(&id);
        self.opened.get_mut().remove(&id);
    }
    // Whether the page is to be laid out again for contents asked for since it was (`RealmArena::ask_for_contents`).
    pub(crate) fn take_asked_for(&self) -> bool {
        self.asked_for.take()
    }
    // The boxes the layout there is left the contents of out.
    pub(crate) fn keep_left_out(&self, boxes: impl Iterator<Item = NodeId>) {
        let mut left_out = self.left_out.borrow_mut();
        left_out.clear();
        if self.may_skip() {
            left_out.extend(boxes);
        }
    }
    // Whether one of its elements is box `id` or in it.
    pub(crate) fn is_around(&self, id: NodeId) -> bool {
        self.around.contains(&id)
    }
    // Something an SVG draws by moved, which no layout sees: a `clip-path` may be of it.
    pub(crate) fn drawing_moved(&self) {
        if self.any() {
            self.asked.set(true);
        }
    }
    // Box `id` was turned alone, which no layout sees (scroll_stirs.rs `Restyled::Turned`).
    pub(crate) fn turned(&self, id: NodeId) {
        if self.is_around(id) {
            self.asked.set(true);
        }
    }
    // The scrollable overflow region's size of box `id`, which skips its contents, where a script has measured something in them.
    pub(crate) fn measured(&self, id: NodeId) -> Option<[f64; 4]> {
        self.measured.borrow().get(&id).map(|measured| measured.size)
    }
    // `id` was styled, with `style` (none: it is not displayed, and stays as it was, but for what was measured in it).
    pub(crate) fn styled(&self, id: NodeId, style: Option<&ComputedValues>) {
        let Some(style) = style.filter(|s| !s.get_box().clone_display().is_none()) else {
            self.measured.borrow_mut().remove(&id);
            return;
        };
        let visible = style.get_box().content_visibility == Value::Visible;
        if !visible {
            self.skipping.set(true);
        }
        if !visible || remembers(style) != [false; 2] || self.any() && self.known.borrow().contains(id) {
            self.restyled.borrow_mut().push(id);
        }
    }
    // …which it is known by from now on: whether the next update is to look at it, and whether it has just become `auto`. One no
    // longer to remember its size in an axis forgets it at once (both engines, where the text waits for the resize observations).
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
        [new || auto && known.near.is_none(), became]
    }
    // `id` was taken out of its tree, and nothing in it is focused or in the top layer any more: how near the viewport it is is
    // determined anew where it is put back. Whether it remembers a size, which it forgets at the next update if it is not put
    // back by then.
    pub(crate) fn removed(&mut self, id: NodeId) -> bool {
        self.measured.get_mut().remove(&id);
        self.known.get_mut().get_mut(id).is_some_and(|known| {
            (known.near, known.held) = (None, false);
            known.size != [None; 2]
        })
    }
    // What is known of `id`, whose document is another realm's now…
    pub(crate) fn give_up(&mut self, id: NodeId) -> Option<Known> {
        self.measured.get_mut().remove(&id);
        self.opened.get_mut().remove(&id);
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
        let [inline, block] = self.known.borrow().get(id).map_or([None; 2], |known| known.size);
        // (…as `style` has it, which is not known yet amid container queries being settled)
        let remembers = remembers(style);
        turned(style, [inline.filter(|_| remembers[0]), block.filter(|_| remembers[1])]).map(|size| size.map(|size| size * zoom))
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
// …and whether a layout leaves what it holds out: nothing has asked for that. (Not what a control or a replaced element is made
// of, which its own box is laid out by, nor of a snap container, which goes to rest by it.)
pub(crate) fn leaves_out(arena: &RealmArena, id: NodeId, style: &ComputedValues) -> bool {
    skips(arena, id, style)
        && !arena.content_visibility.opened.borrow().contains(&id)
        && !crate::scroll_snap::snaps(style, true)
        && arena.get(id).is_some_and(|n| !crate::walk::replaced_or_control(arena, id, n) && !crate::walk::widget_tag(n.rendering_tag()))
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
        self.content_visibility.asked.set(true);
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
    // The focus, the selection or the top layer moved: what it has now is relevant to the user, and what it had is no more. Whether
    // that shows or skips anything.
    pub(crate) fn hold_content(&self) -> bool {
        let turned = self.content_visibility.any() && self.hold(&self.auto_elements());
        if turned {
            self.owe_content_visibility();
        }
        turned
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
            let [unseen, became] = watched.settle(id, &style);
            if unseen || became {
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
            self.hold_content();
        }
    }
    // Whether any of `ids` starts or stops skipping its contents, by what holds them now.
    fn hold(&self, ids: &[NodeId]) -> bool {
        let holders = self.content_holders();
        let selected = self.content_visibility.selected.get().map(|range| self.selection(range));
        self.change_known(ids, |id, known| known.held = holders.contains(&id) || selected.as_ref().is_some_and(|selected| self.selects(id, selected)))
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
    fn selection(&self, [start, end]: Range) -> Selection {
        let ends = (start != end).then(|| [End::of(self, start, false), End::of(self, end, true)]);
        let mut holders: FxHashSet<_> = [start.0, end.0].into_iter().flat_map(|at| flat_ancestry(self, at)).collect();
        for end in ends.iter().flatten().filter(|end| end.whole) {
            holders.extend(flat_ancestry(self, end.node));
        }
        Selection { holders, ends }
    }
    // Whether `id` or anything in it is selected: a caret in it too.
    fn selects(&self, id: NodeId, selection: &Selection) -> bool {
        let within = |end: &End, side: Ordering| end.place_of(self, id).is_some_and(|at| at == side || end.whole && at == Ordering::Equal);
        selection.holders.contains(&id)
            || selection.ends.as_ref().is_some_and(|[start, end]| within(start, Ordering::Greater) && within(end, Ordering::Less))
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
    // The contents a box around `read` skips were laid out for a script to measure `read`: the scrollable overflow region of the
    // innermost such box holds them from now on — as they are, until something in them is measured anew (Chrome; Firefox keeps
    // the first for as long as they are skipped) — though nothing around it does.
    pub(crate) fn measure_skipped(&self, read: NodeId) {
        if !self.content_visibility.may_skip() {
            return;
        }
        // (…by what the layout made of each, asked at every read)
        let plain = |at: NodeId| self.get(at).and_then(|n| crate::geometry::laid(self, n)).is_some_and(|b| b.traits & crate::layout::TRAIT_SKIPS == 0);
        let Some(around) = flat_ancestors(self, read).find(|&at| !plain(at) && crate::rendered::skips(self, at)) else { return };
        let boxes = self.boxes_epoch.get();
        if self.content_visibility.measured.borrow().get(&around).is_some_and(|measured| measured.boxes == boxes) {
            return;
        }
        if let (Some(size), Some(own)) = (unskipped_scroll_size(self, around), self.own_size(around)) {
            self.content_visibility.measured.borrow_mut().insert(around, Measured { size, boxes, own });
        }
    }
    // …laid out again: of those that skip some contents still, in a box of the size it had (Chrome; Firefox keeps some of another
    // width) that does not scroll to them.
    pub(crate) fn keep_measured(&self) {
        self.content_visibility.measured.borrow_mut().retain(|&id, measured| {
            self.own_size(id) == Some(measured.own) && crate::rendered::skips(self, id) && !crate::geometry::box_children(self, id).is_empty()
        });
    }
    // The boxes the last layout left the contents of out that `asked` asks for…
    fn left_out_of(&self, asked: Contents<'_>) -> Vec<NodeId> {
        let left_out = self.content_visibility.left_out.borrow();
        if left_out.is_empty() {
            return Vec::new();
        }
        let is_left_out = |at: &NodeId| left_out.contains(at);
        match asked {
            Contents::All => left_out.iter().copied().collect(),
            Contents::Around(ids) => ids.iter().flat_map(|&id| flat_ancestors(self, id)).filter(is_left_out).collect(),
            Contents::Scrollers(ids) => {
                let holds = |id| flat_ancestry(self, id).filter(move |&at| at != id || self.own_size(id).is_none());
                ids.iter().flat_map(|&id| holds(id)).filter(is_left_out).collect()
            }
            Contents::Within(id) => left_out.iter().copied().filter(|&at| flat_inclusive_ancestor(self, id, at)).collect(),
        }
    }
    // …whether it did any.
    pub(crate) fn lacks(&self, asked: Contents<'_>) -> bool {
        !self.left_out_of(asked).is_empty()
    }
    // The skipped contents `asked` are to be laid out, where the last layout left them out: whether it did.
    pub(crate) fn ask_for_contents(&self, asked: Contents<'_>) -> bool {
        let mut wanted = self.left_out_of(asked);
        if wanted.is_empty() {
            return false;
        }
        // (…with those of any box in them that what is asked for is in too)
        let around = self.skipping_around(asked);
        let many = self.content_visibility.opened.borrow().len() + wanted.len() + around.len() > MOST_OPENED;
        if many {
            wanted = self.left_out_of(Contents::All);
        }
        // (…and, asked for whole, with those of every box in them, each of which would take a layout of its own to be found)
        if many || matches!(asked, Contents::All | Contents::Within(_)) {
            wanted = wanted.into_iter().flat_map(|id| self.skipping_in(id)).collect();
        }
        wanted.extend(around);
        self.open_contents(wanted);
        true
    }
    // The boxes in box `id`, itself among them, that skip their contents.
    fn skipping_in(&self, id: NodeId) -> Vec<NodeId> {
        let (mut out, mut todo) = (Vec::new(), vec![id]);
        while let Some(at) = todo.pop() {
            if crate::rendered::skips(self, at) {
                out.push(at);
            }
            todo.extend(self.get(at).into_iter().flat_map(|n| flat_children(self, n)));
        }
        out
    }
    // …those of the boxes around it that skip them, before a layout.
    pub(crate) fn open_around(&self, asked: Contents<'_>) {
        self.open_contents(self.skipping_around(asked));
    }
    fn skipping_around(&self, asked: Contents<'_>) -> Vec<NodeId> {
        let (Contents::Around(ids) | Contents::Scrollers(ids)) = asked else { return Vec::new() };
        ids.iter().flat_map(|&id| flat_ancestors(self, id)).filter(|&at| crate::rendered::skips(self, at)).collect()
    }
    fn open_contents(&self, boxes: Vec<NodeId>) {
        for id in boxes {
            self.content_visibility.left_out.borrow_mut().remove(&id);
            if self.content_visibility.opened.borrow_mut().insert(id) {
                self.stamp(id);
                self.content_visibility.asked_for.set(true);
            }
        }
    }
    // …before a layout: those of boxes that skip them no longer are nobody's, and those are laid out in every layout that hold
    // what a layout settles: a scroller and the anchor it holds, a snap container, a box placed by an anchor, an option or a caret to
    // be shown.
    pub(crate) fn renew_opened(&self) {
        let watched = &self.content_visibility;
        if !watched.may_skip() {
            return;
        }
        watched.opened.borrow_mut().retain(|&id| crate::rendered::skips(self, id));
        let scrollers = self.scrolled_nodes.iter().copied().chain(self.scroll_snaps.containers());
        let revealed = self.option_reveals.iter().copied().chain(self.caret_reveals.iter().map(|reveal| reveal.root()));
        let settled = scrollers.chain(revealed).chain(self.anchors.placed());
        let anchors = self.scroll_anchors.nodes().flat_map(|id| flat_ancestors(self, id));
        let around: Vec<_> = settled.flat_map(|id| flat_ancestry(self, id)).chain(anchors).filter(|&at| crate::rendered::skips(self, at)).collect();
        if !around.is_empty() {
            self.open_contents(around);
            watched.asked_for.set(false);
        }
    }
    // The size of box `id`, where it has one that is no scroll container.
    fn own_size(&self, id: NodeId) -> Option<[f64; 2]> {
        let b = crate::geometry::laid(self, self.get(id)?)?;
        (b.clip & crate::layout::CLIP_SCROLLS == 0).then_some([b.w, b.h])
    }
    // The elements known and all they are in.
    fn around_known(&self) -> FxHashSet<NodeId> {
        let mut around = FxHashSet::default();
        for (_, id, _) in self.content_visibility.known.borrow().iter() {
            for at in flat_ancestry(self, id) {
                if !around.insert(at) {
                    break;
                }
            }
        }
        around
    }
}

// Document `doc`'s selection moved, to `range`: `hold_content`, its page told.
pub(crate) fn hold_selection(scope: &mut v8::PinScope<'_, '_>, doc: NodeId, range: Option<Range>) {
    let Some(cid) = crate::dom::dom(scope).arena.get(doc).map(|doc| doc.realm) else { return };
    let arena = realm(scope, cid);
    arena.content_visibility.selected.set(range);
    if arena.hold_content() {
        crate::timers::wake(scope);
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
        ask(scope, cid);
        tell(scope, cid);
        let _ = crate::walk_ops::lay_out_for(scope, cid, id);
    }
}

// The next rendering update is to look at realm `cid`'s boxes, moved or not.
fn ask(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    realm(scope, cid).owe_content_visibility();
    crate::timers::wake(scope);
}
fn look(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Looked {
    let fonts = crate::font_resolve::generation(scope, cid);
    let arena = realm(scope, cid);
    Looked { stirs: arena.stirs.seen(), scrolled: arena.generations.get(crate::dom::GEN_SCROLL), fonts, viewport: arena.viewport, in_transition: arena.view_transition.is_some() }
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
    let now = look(scope, cid);
    let arena = realm(scope, cid);
    let watched = &mut arena.content_visibility;
    // (…nothing moved since the last update looked: the boxes of a frame go with the documents around it too)
    let still = watched.looked.as_ref() == Some(&now) && watched.selected.get() == range && !watched.asked.get();
    if still && !now.in_transition && arena.live_container(cid).is_none() {
        return;
    }
    let watched = &mut arena.content_visibility;
    watched.asked.set(false);
    watched.selected.set(range);
    watched.left.borrow_mut().clear();
    let mut ids = arena.watched_elements();
    arena.change_known(&ids, |_, known| known.seen = known.near.unwrap_or(known.seen));
    arena.hold(&ids);
    let framed = arena.live_container(cid).is_some() && !ids.is_empty();
    arena.note_foreign(cid, crate::foreign_observations::CONTENT_VISIBILITY, framed);
    let mut judged = Vec::new();
    for _ in 0..MOST_ROUNDS {
        crate::geometry::lay_out_documents_around(scope, cid, ids.clone());
        // (…a box placed by what is in one, by that layout)
        let held = realm(scope, cid).hold(&ids);
        let kept = crate::clip_path::Clips::default();
        // (…those in what another skips not until that is shown, and laid out so)
        let arena = realm(scope, cid);
        judged.clone_from(&ids);
        judged.retain(|&id| !arena.in_skipped_contents(id, &kept) && !(held && arena.lacks(Contents::Around(&[id]))));
        let near: Vec<bool> = judged.iter().map(|&id| crate::intersection::is_near_viewport(scope, id, MARGIN, &kept)).collect();
        let mut near = near.into_iter();
        let shown = realm(scope, cid).change_known(&judged, |_, known| {
            let near = near.next().unwrap_or(false);
            if known.near.replace(near).is_none() {
                known.seen = near;
            }
        });
        if !shown && !held {
            break;
        }
        // (…and any in those that had no box before)
        ids = realm(scope, cid).watched_elements();
    }
    let arena = realm(scope, cid);
    arena.remember_sizes();
    arena.content_visibility.around = arena.around_known();
    // (…what that determined to take effect at the next, of those looked at: one that has lost its box meanwhile never does)
    let owed = {
        let known = arena.content_visibility.known.borrow();
        judged.iter().filter_map(|&id| known.get(id)).any(|known| known.near.is_some_and(|near| near != known.seen))
    };
    if owed {
        ask(scope, cid);
    }
    let looked = look(scope, cid);
    realm(scope, cid).content_visibility.looked = Some(looked);
    tell(scope, cid);
}

// Realm `cid`'s page told of each `auto` box that has started or stopped skipping its contents since it was last told, a task
// each (css-contain-2 §4.3) — and of one first looked at, whichever it does (both engines and the WPT), or skipped with what it is
// in before it was (Firefox; Chrome tells nothing of that). One update's in the order of the document, whatever made them: the
// text has none, nor has Firefox one that holds from page to page, and Chrome's goes by the cause.
fn tell(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    let arena = realm(scope, cid);
    let mut changes: Vec<_> = arena.content_visibility.known.borrow().iter().filter_map(|(_, id, known)| {
        let skips = !known.relevant();
        let unseen = known.near.is_none() && skips;
        (known.auto && known.told != Some(skips) && (!unseen || known.told.is_some())).then_some((id, skips, unseen))
    }).collect();
    changes.retain(|&(id, _, unseen)| !unseen || in_skipped_contents(arena, id));
    for &(id, skips, _) in &changes {
        if let Some(known) = arena.content_visibility.known.get_mut().get_mut(id) {
            known.told = Some(skips);
        }
    }
    for (id, skips, _) in changes {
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

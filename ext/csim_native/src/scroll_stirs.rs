// What a rendering update lays a page out for where some box of it is scrolled (observations.rs `show_post_layout`) or skips its
// contents away from the viewport (content_visibility.rs): a change since the last layout that may move a scroller — shorten
// what it scrolls, or move its anchor — or a box that skips. Any change a layout walk reads is taken for one (dom.rs
// `stamp_change`), but those that are known to move none:
//
// - in a subtree that has no box, of a `display: none` element — a `<title>`, a `<script>` — or out of the document;
// - in a box fixed to the viewport, which nothing scrolls to (geometry.rs `extent`): where no box in it is scrolled, or in the
//   top layer and the page's to scroll to, or skips its contents, and nothing outside it is numbered or quoted by what is in
//   it (`pinned`);
// - of an `opacity`, a `z-index` or what a `filter` does;
// - of a transform, which moves the box it is on where it is drawn alone: the range is measured again on the boxes there
//   are (`Turned`).
//
// The last two are most of what an animation does, at every frame of it. The next layout is owed all of them the same. And where
// nothing scrolls or skips, no update asks, and any change is taken for one that does.

use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::{Cell, RefCell};
use style::computed_values::position::T as Position;
use style::properties::ComputedValues;

use crate::deep_stack::on_deep_stack;
use crate::dom::{NodeId, NodeKind, RealmArena};
use crate::geometry::{box_children, box_style, flat_inclusive_ancestor, has_transform, is_boxless, is_fixed, laid, reach, scroll_range, scroll_shift, scrolls_with_page, takes_transforms, transform_chain, transformed_rect};
use crate::scroll_into_view::scrollport;

// The changes that may move a scroller, counted: each realm's layouts have seen them up to one (`RealmState::scrolls_settled`).
// `fresh` while no layout has begun since the last, which another would add nothing to.
#[derive(Default)]
pub(crate) struct Stirs {
    count: Cell<u64>,
    fresh: Cell<bool>,
}
impl Stirs {
    pub(crate) fn seen(&self) -> u64 {
        self.fresh.set(false);
        self.count.get()
    }
    pub(crate) fn since(&self, seen: u64) -> bool {
        self.count.get() != seen
    }
}

// What the updates since the last layout know of the boxes turned alone, all of it of the boxes that layout made: the next one
// starts it afresh (walk_ops.rs `pass`).
#[derive(Default)]
pub(crate) struct Turned {
    // The boxes whose transform alone was changed since the last update.
    pub(crate) moved: RefCell<FxHashSet<NodeId>>,
    // …the range each scroller was last found to have with those of the updates since that layout as they were, and whether
    // each of them was well inside it: its end is another box's, and stays where it is for as long as it is so.
    ranges: Vec<(NodeId, [[f64; 2]; 2])>,
    inside: FxHashMap<NodeId, bool>,
}

// What a restyle made of an element's values, for its scrollers.
pub(crate) enum Restyled {
    Still,
    Turned,
    Moved,
}
impl Restyled {
    pub(crate) fn of(was: &ComputedValues, is: &ComputedValues) -> Restyled {
        let filters = |s: &ComputedValues| !s.get_effects().filter.0.is_empty();
        if crate::style::laid_out_change(was, is) || filters(was) != filters(is) {
            Restyled::Moved
        } else if was.get_box() != is.get_box() {
            Restyled::Turned
        } else {
            Restyled::Still
        }
    }
}

impl RealmArena {
    // Node `id` changed: what is in it, or what it says.
    pub(crate) fn stir(&self, id: NodeId) {
        self.stir_unless(|| self.moves_no_scroller(Some(id)));
    }
    // …element `id` was restyled, its boxes' values `was` and now `is`. (Asked of those alone: it is being styled.)
    pub(crate) fn stir_restyled(&self, id: NodeId, was: Option<&ComputedValues>, is: Option<&ComputedValues>) {
        self.stir_unless(|| {
            let both = |holds: fn(&ComputedValues) -> bool| was.is_some_and(holds) && is.is_some_and(holds);
            both(|s| s.get_box().clone_display().is_none())
                || both(|s| s.get_box().clone_position() == Position::Fixed) && self.pinned(id)
                || self.moves_no_scroller(self.around(id))
        });
    }
    fn stir_unless(&self, still: impl FnOnce() -> bool) {
        if self.stirs.fresh.get() || (self.settles_scrollers() || self.content_visibility.any()) && still() {
            return;
        }
        self.stirs.fresh.set(true);
        self.stirs.count.set(self.stirs.count.get() + 1);
    }
    fn around(&self, id: NodeId) -> Option<NodeId> {
        self.get(id).and_then(|n| n.parent.or(n.host))
    }
    // Whether nothing in `at` moves a scroller. (Asked amid the anchors' settling too: by the cascade's styles.)
    fn moves_no_scroller(&self, mut at: Option<NodeId>) -> bool {
        while let Some(id) = at {
            let Some(node) = self.get(id) else { return false };
            match node.kind {
                NodeKind::Document => return false,
                NodeKind::Element => match crate::style::cascaded_style(self, id) {
                    Some(s) if s.get_box().clone_display().is_none() || s.get_box().clone_position() == Position::Fixed && self.pinned(id) => return true,
                    // (…one with no style is in a subtree that has no box, or was put in the document since it was last
                    // styled, a change of what it was put in)
                    None if node.generated_of.is_none() => return true,
                    _ => {}
                },
                _ => {}
            }
            at = self.around(id);
        }
        true
    }
    // Whether `id` was laid out fixed to the viewport, and what is in it is seen of nothing that scrolls: none of it is scrolled
    // or skips its contents, nor in the top layer and not fixed itself, which the page scrolls to (a menu, a modal dialog), and
    // no text outside reads the counters or the quotes it may have a part in.
    fn pinned(&self, id: NodeId) -> bool {
        let fixed = |id: NodeId| self.get(id).and_then(|n| laid(self, n)).is_some_and(is_fixed);
        let within = |n: NodeId| flat_inclusive_ancestor(self, id, n);
        fixed(id)
            && !self.scrolled_nodes.iter().any(|&s| within(s))
            && !self.content_visibility.is_around(id)
            && !self.top_layer.iter().any(|&t| !fixed(t) && within(t))
            && !self.counted.borrow().as_ref().is_some_and(|counted| counted.texts.keys().any(|&(of, _)| !within(of)))
    }
}

// Whether the boxes turned since the last update need a layout: one with a transform that was laid out with none — or, with none
// any more, holds the positioned boxes in it no longer.
pub(crate) fn turned_out(arena: &RealmArena) -> bool {
    arena.turned.moved.borrow().iter().any(|&id| {
        // (…a transform being nothing to an inline box, nor to an element with none)
        let Some(style) = box_style(arena, id).filter(|s| !is_boxless(arena, id, s) && takes_transforms(arena, id, s)) else { return false };
        let transforms = has_transform(style.get_box());
        let laid_so = arena.get(id).and_then(|n| laid(arena, n)).map_or(arena.transform_laid, |b| b.traits & crate::layout::TRAIT_TRANSFORMS != 0);
        transforms != laid_so && (transforms || holds_positioned(arena, id))
    })
}
fn holds_positioned(arena: &RealmArena, id: NodeId) -> bool {
    let mut todo = box_children(arena, id);
    while let Some(c) = todo.pop() {
        if arena.get(c).and_then(|n| laid(arena, n)).is_some_and(|b| b.out_of_flow != 0) {
            return true;
        }
        todo.extend(box_children(arena, c));
    }
    false
}

// The scrollers to clamp for the boxes turned since the last update: none where each was inside what they scroll, and is.
pub(crate) fn scrollers_turned(arena: &mut RealmArena) -> Vec<NodeId> {
    let mut turned = std::mem::take(&mut arena.turned);
    let moved = turned.moved.take();
    let mut still = !turned.ranges.is_empty();
    for &id in &moved {
        let now = inside(arena, id, &turned.ranges);
        still &= turned.inside.insert(id, now) == Some(true) && now;
    }
    let mut scrollers = Vec::new();
    if !still && !moved.is_empty() {
        scrollers = arena.scrolled_nodes.iter().copied().filter(|&s| !arena.waiting_scrollers.holds(s)).collect();
        turned.ranges = scrollers.iter().filter_map(|&s| Some((s, scroll_range(arena, s)?))).collect();
        for (&id, within) in &mut turned.inside {
            *within = inside(arena, id, &turned.ranges);
        }
    }
    arena.turned = turned;
    scrollers
}
// Whether box `id`, with what is in it, is drawn short of the ends of each scroller it is in: by a pixel at least of those there is
// a range to.
fn inside(arena: &RealmArena, id: NodeId, ranges: &[(NodeId, [[f64; 2]; 2])]) -> bool {
    let Some([l, t, r, b]) = on_deep_stack(|| reach(arena, id)) else { return true };
    let [sx, sy] = scroll_shift(arena, id);
    let laid = [l - sx, t - sy, r - l, b - t];
    let [x, y, w, h] = transform_chain(arena, id).map_or(laid, |chain| transformed_rect(&chain, laid));
    ranges.iter().all(|&(s, range)| {
        let root = Some(s) == arena.layout_root;
        if if root { !scrolls_with_page(arena, id) } else { !flat_inclusive_ancestor(arena, s, id) } {
            return true;
        }
        let Some(port) = scrollport(arena, s, root).filter(|_| root || transform_chain(arena, s).is_none()) else { return false };
        [(x, w), (y, h)].into_iter().enumerate().all(|(axis, (start, size))| {
            // (…from where the scrollport is with nothing scrolled, in which nothing makes a range)
            let start = start - port[axis] + crate::scroll_boxes::shown_offset(arena, s, axis);
            let (end, shown) = (start + size, port[axis + 2]);
            let [min, max] = range[axis];
            (end <= shown || end + 1.0 < shown + max) && (start >= 0.0 || min == 0.0 || start - 1.0 > min)
        })
    })
}

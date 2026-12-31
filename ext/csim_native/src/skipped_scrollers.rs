// The scrollers in contents nobody sees — skipped ones (a closed `<details>`'s, a `content-visibility: hidden` box's), or a
// `content-visibility: auto` box's far from the viewport. Chrome and Firefox lay those out as they are shown, or as a script
// asks for the geometry of something in them; the layout here has them all along, so what it would do to a scroller there
// waits until then: the clamp of its offset to its range (geometry.rs `clamp_scrolls`), its adjustment by its anchor
// (scroll_anchoring.rs) and the way back to its snap position (scroll_snap.rs), by the last of the layouts it waited
// through. (Firefox 162 drops the adjustment of an anchor in a closed `<details>`, where Chrome 159 makes it as it opens.)

use rustc_hash::{FxHashMap, FxHashSet};
use style::computed_values::content_visibility::T as ContentVisibility;

use crate::dom::{NodeId, RealmArena};
use crate::geometry::{flat_inclusive_ancestor, flat_parent, rendered_box};

// …of a realm's last layout, each with the innermost box that hides it: those scrolled, and the snap containers.
#[derive(Default)]
pub(crate) struct Waiting {
    scrollers: Vec<(NodeId, NodeId)>,
    held: FxHashSet<NodeId>,
    hiders: FxHashSet<NodeId>,
    // Whether any is hidden for being far away alone, which a scroll may bring into sight with nothing laid out anew.
    far: bool,
}
impl Waiting {
    pub(crate) fn of(arena: &RealmArena) -> Waiting {
        let mut waiting = Waiting::default();
        waiting.hidden_of(arena, arena.scrolled_nodes.iter().copied().chain(arena.scroll_snaps.containers()));
        waiting
    }
    // `scrollers` that are hidden made to wait, once each, and the others told.
    fn hidden_of(&mut self, arena: &RealmArena, scrollers: impl Iterator<Item = NodeId>) -> Vec<NodeId> {
        let mut hiders = Hiders { hides, known: FxHashMap::default() };
        let mut shown = Vec::new();
        for scroller in scrollers {
            match hiders.of(arena, scroller) {
                None => shown.push(scroller),
                Some(hider) => {
                    if self.held.insert(scroller) {
                        self.scrollers.push((scroller, hider));
                        self.far |= self.hiders.insert(hider) && !crate::rendered::skips(arena, hider);
                    }
                }
            }
        }
        shown
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.scrollers.is_empty()
    }
    pub(crate) fn any_far(&self) -> bool {
        self.far
    }
    pub(crate) fn holds(&self, scroller: NodeId) -> bool {
        self.held.contains(&scroller)
    }
    // Those that wait no more as something of `read`'s geometry is asked for: in the contents `read` is in too. Asked at every
    // read, so by what is around `read` alone.
    pub(crate) fn read(&mut self, arena: &RealmArena, read: NodeId) -> Vec<NodeId> {
        if self.is_empty() {
            return Vec::new();
        }
        let around = |&id: &NodeId| flat_parent(arena, id);
        let asked: Vec<_> = std::iter::successors(around(&read), around).filter(|id| self.hiders.remove(id)).collect();
        if asked.is_empty() {
            return Vec::new();
        }
        let read: Vec<_> = self.scrollers.extract_if(.., |(_, hider)| asked.contains(hider)).map(|(scroller, _)| scroller).collect();
        for scroller in &read {
            self.held.remove(scroller);
        }
        read
    }
    // …and those shown by now.
    pub(crate) fn shown(&mut self, arena: &RealmArena) -> Vec<NodeId> {
        let waited = std::mem::take(self).scrollers;
        self.hidden_of(arena, waited.into_iter().map(|(scroller, _)| scroller))
    }
}

// The innermost box that hides each node asked of, if any does, the answers kept for what is around several.
pub(crate) struct Hiders {
    hides: fn(&RealmArena, NodeId) -> bool,
    known: FxHashMap<NodeId, Option<NodeId>>,
}
impl Hiders {
    // …or may, wherever the next layout puts it.
    pub(crate) fn that_may() -> Hiders {
        Hiders { hides: may_hide, known: FxHashMap::default() }
    }
    pub(crate) fn of(&mut self, arena: &RealmArena, id: NodeId) -> Option<NodeId> {
        let mut passed = Vec::new();
        let mut at = flat_parent(arena, id);
        let hider = loop {
            let Some(around) = at else { break None };
            if let Some(&known) = self.known.get(&around) {
                break known;
            }
            passed.push(around);
            if (self.hides)(arena, around) {
                break Some(around);
            }
            at = flat_parent(arena, around);
        };
        self.known.extend(passed.into_iter().map(|id| (id, hider)));
        hider
    }
}

// Whether nobody sees the contents of box `id`.
fn hides(arena: &RealmArena, id: NodeId) -> bool {
    may_hide(arena, id) && (crate::style::primary_style(arena, id).is_some_and(|style| crate::style::skips_contents(&style)) || !near(arena, id))
}
// …or may, as its style is: a `content-visibility: auto` box's near the viewport are seen.
fn may_hide(arena: &RealmArena, id: NodeId) -> bool {
    let Some(style) = crate::style::primary_style(arena, id) else { return false };
    crate::style::skips_contents(&style)
        || style.get_box().content_visibility == ContentVisibility::Auto && crate::style::takes_size_containment(&style.get_box().clone_display())
}
// Whether box `id` is within half a viewport of the viewport (Firefox's margin; Chrome's is one and a half, which css-contain-2
// leaves to the UA), or holds the focus.
fn near(arena: &RealmArena, id: NodeId) -> bool {
    let port = arena.layout_root.and_then(|root| crate::scroll_into_view::scrollport(arena, root, true));
    let (Some([x, y, w, h]), Some([_, _, vw, vh])) = (rendered_box(arena, id), port) else { return true };
    let within = |at: f64, size: f64, port: f64| at <= port * 1.5 && at + size >= -port * 0.5;
    within(x, w, vw) && within(y, h, vh) || arena.focus.is_some_and(|f| flat_inclusive_ancestor(arena, id, f))
}

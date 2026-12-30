// The scrollers whose move waits: a snap container to be brought back to its snap position (scroll_snap.rs), a scroller to
// be adjusted by its anchor (scroll_anchoring.rs), in contents nobody sees — skipped ones (a closed `<details>`'s, a
// `content-visibility: hidden` box's), or a `content-visibility: auto` box's far from the viewport. Chrome and Firefox lay
// those out, and move what is in them, as they are shown, or as a script asks for the geometry of something in them; the
// layout here has them all along, so what it would move is kept until then. (Firefox 162 drops the adjustment of an anchor in
// a closed `<details>`, where Chrome 159 makes it as it opens.)

use rustc_hash::{FxHashMap, FxHashSet};
use style::computed_values::content_visibility::T as ContentVisibility;

use crate::dom::{NodeId, RealmArena};
use crate::geometry::{flat_inclusive_ancestor, flat_parent, rendered_box};

// …of a realm's last layout, each with the innermost box that hides it.
#[derive(Default)]
pub(crate) struct Waiting {
    scrollers: Vec<(NodeId, NodeId)>,
    hiders: FxHashSet<NodeId>,
}
impl Waiting {
    pub(crate) fn wait(&mut self, scroller: NodeId, hider: NodeId) {
        self.scrollers.push((scroller, hider));
        self.hiders.insert(hider);
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.scrollers.is_empty()
    }
    pub(crate) fn scrollers(&self) -> FxHashSet<NodeId> {
        self.scrollers.iter().map(|&(scroller, _)| scroller).collect()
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
        self.scrollers.extract_if(.., |(_, hider)| asked.contains(hider)).map(|(scroller, _)| scroller).collect()
    }
    // …and those shown by now.
    pub(crate) fn shown(&mut self, arena: &RealmArena) -> Vec<NodeId> {
        let mut hiders = Hiders::default();
        let mut shown = Vec::new();
        for (scroller, _) in std::mem::take(self).scrollers {
            match hiders.of(arena, scroller) {
                Some(hider) => self.wait(scroller, hider),
                None => shown.push(scroller),
            }
        }
        shown
    }
}

// The innermost box that hides each node asked of, if any does, the answers kept for what is around several.
#[derive(Default)]
pub(crate) struct Hiders(FxHashMap<NodeId, Option<NodeId>>);
impl Hiders {
    pub(crate) fn of(&mut self, arena: &RealmArena, id: NodeId) -> Option<NodeId> {
        let mut passed = Vec::new();
        let mut at = flat_parent(arena, id);
        let hider = loop {
            let Some(around) = at else { break None };
            if let Some(&known) = self.0.get(&around) {
                break known;
            }
            passed.push(around);
            if hides(arena, around) {
                break Some(around);
            }
            at = flat_parent(arena, around);
        };
        self.0.extend(passed.into_iter().map(|id| (id, hider)));
        hider
    }
}

// Whether nobody sees the contents of box `id`.
fn hides(arena: &RealmArena, id: NodeId) -> bool {
    let Some(style) = crate::style::primary_style(arena, id) else { return false };
    crate::style::skips_contents(&style)
        || style.get_box().content_visibility == ContentVisibility::Auto
            && crate::style::takes_size_containment(&style.get_box().clone_display())
            && !near(arena, id)
}
// Whether box `id` is within half a viewport of the viewport (Firefox's margin; Chrome's is one and a half, which css-contain-2
// leaves to the UA), or holds the focus.
fn near(arena: &RealmArena, id: NodeId) -> bool {
    let port = arena.layout_root.and_then(|root| crate::scroll_into_view::scrollport(arena, root, true));
    let (Some([x, y, w, h]), Some([_, _, vw, vh])) = (rendered_box(arena, id), port) else { return true };
    let within = |at: f64, size: f64, port: f64| at <= port * 1.5 && at + size >= -port * 0.5;
    within(x, w, vw) && within(y, h, vh) || arena.focus.is_some_and(|f| flat_inclusive_ancestor(arena, id, f))
}

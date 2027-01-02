// What leaves the page as it is shown no more, but not at once (CSS Positioned Layout 4 §3, css-display-4 §2.9): an element
// whose `overlay` transitions keeps its place in the top layer it is out of, and one whose `display` comes to `none` and
// transitions is shown until that ends — but inert, as good as gone for a click or the focus.

use style::computed_values::overlay::T as Overlay;
use style::properties::{LonghandId, OwnedPropertyDeclarationId};

use crate::dom::{NodeId, RealmArena, STATE_LEAVING_TOP_LAYER, STATE_TOP_LAYER};
use crate::style::{primary_style, StyleEngine};

impl RealmArena {
    // Whether `id`, which is to leave the top layer, may stay there for a while: rendered, as it was last styled.
    pub(crate) fn may_linger(&self, id: NodeId) -> bool {
        self.is_connected(id) && primary_style(self, id).is_some_and(|style| !style.get_box().clone_display().is_none())
    }
    // "Process top layer removals" (§3.2), as soon as the styles are known: of those to leave, what has no box or whose
    // `overlay` is `none`. Whether any left.
    pub(crate) fn settle_top_layer(&mut self) -> bool {
        let lingers = |&id: &NodeId| self.may_linger(id) && primary_style(self, id).is_some_and(|style| style.get_box().clone_overlay() == Overlay::Auto);
        let leaving = self.top_layer.iter().copied().filter(|&id| self.has_state(id, STATE_LEAVING_TOP_LAYER));
        let left: Vec<NodeId> = leaving.filter(|id| !lingers(id)).collect();
        for &id in &left {
            let bits = self.get(id).map_or(0, |n| n.state);
            self.set_state(id, bits & !STATE_LEAVING_TOP_LAYER);
        }
        !left.is_empty()
    }
    // Whether `id` is in the top layer, or still is.
    pub(crate) fn is_layered(&self, id: NodeId) -> bool {
        self.has_state(id, STATE_TOP_LAYER | STATE_LEAVING_TOP_LAYER)
    }
}

impl StyleEngine {
    // The elements an animation or a transition alone shows: `display: none` without them (`RealmState::shown_by_animation`).
    pub(crate) fn note_shown_by_animation(&self, arena: &RealmArena) {
        let display = OwnedPropertyDeclarationId::Longhand(LonghandId::Display);
        let animates = |e: &&crate::animations::Effect| e.computed.as_ref().is_some_and(|c| c.properties.iter().any(|(p, ..)| *p == display));
        let targets = self.web_animations.effects.values().filter(animates).filter_map(|e| e.target.as_ref()).filter(|t| t.pseudo.is_none());
        let hidden = |style: &style::properties::ComputedValues| style.get_box().clone_display().is_none();
        let shown = targets.filter(|t| primary_style(arena, t.node).is_some_and(|style| !hidden(&style) && hidden(&self.base_style(arena, t, &style))));
        let shown = shown.map(|t| t.node).collect();
        arena.shown_by_animation.replace(shown);
    }
}

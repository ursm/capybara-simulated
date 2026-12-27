// CSS Anchor Positioning 1: the absolutely positioned boxes placed by where other boxes, their ANCHORS, are.
//
// What such a box is laid out as hangs on where the layout put its anchors, and an `anchor()` is a length of its computed
// style (§3.2: "resolves at computed value time (using style & layout interleaving)"). So a pass lays the box out as it was
// last resolved, and `settle` resolves it again off the geometry the pass left: where that says something else, the
// document is laid out again, until none does. The cascade's own style of the box is never touched. What it is RESOLVED to
// — one of its position options applied (§6), its anchor functions the lengths they come to — is another style beside it,
// which `style::primary_style` and `style::generated_style` answer with, so the walk, the geometry, the painter and
// `getComputedStyle` read one style; and what no style says, the area it is laid out in and how it is aligned there, is its
// `Place`, for the layout.
//
// The walk names the boxes (`note`), as it comes to each out-of-flow one, and the style engine the elements with an
// `anchor-name` (`note_styled`). A page with none of either pays a look at an empty map.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use rustc_hash::{FxHashMap, FxHashSet};
use style::computed_value_flags::ComputedValueFlags;
use style::computed_values::visibility::T as Visibility;
use style::data::ElementStyles;
use style::logical_geometry::{PhysicalAxis, PhysicalSide, WritingMode};
use style::properties::{ComputedValues, LonghandId, NonCustomPropertyId, StyleBuilder};
use style::rule_tree::CascadeLevel;
use style::selector_map::PrecomputedHashSet;
use style::servo_arc::Arc;
use style::stylesheets::CssRuleType;
use style::values::computed::anchor::AnchorResolver;
use style::values::computed::position::{AnchorSide, Inset, PositionArea, PositionTryOrder, PositionVisibility};
use style::values::computed::{Length, LengthPercentage};
use style::values::generics::length::{AnchorSizeKeyword, GenericMargin};
use style::values::generics::position::{AnchorSideKeyword, TreeScoped};
use style::values::specified::align::AlignFlags;
use style::values::specified::position::{PositionAnchorKeyword, PositionAreaTrack, PositionTryFallbacksItem};
use style::values::DashedIdent;
use style::Atom;

use crate::dom::{NodeId, RealmArena};
use crate::geometry::{self, box_style};
use crate::style::{boxless, layout_relevant_change, StyleEngine};
use crate::walk::Side;

// The realm's anchors and the boxes placed by them.
#[derive(Default)]
pub(crate) struct Anchors {
    // The elements that had an `anchor-name` when they were last styled, their own or their `::before`'s or `::after`'s.
    named: RefCell<FxHashSet<NodeId>>,
    // Whether any element was styled with an `anchor-scope`, once ever.
    scoped: Cell<bool>,
    // …and whether any was as a box anchors place, once ever: what a rendering update looks at (`show`).
    styled: Cell<bool>,
    // The boxes placed by an anchor, None for one the walk came to since the last settling.
    boxes: RefCell<FxHashMap<NodeId, Option<Rc<Anchored>>>>,
    // The elements and generated boxes in them that inherit what they were resolved to.
    heirs: RefCell<FxHashMap<NodeId, Heir>>,
    // …of which boxes some are hidden (`position-visibility`).
    hides: Cell<bool>,
    // Whether what they are resolved from may have moved since they were: a pass, the top layer, a rendering update.
    stale: Cell<bool>,
    // Whether that was a pass of a page something moved in, not one a settling asked for or a painter.
    laid_anew: Cell<bool>,
    // Whether it is a rendering update that resolves them, where each is carried on to where its anchor has scrolled.
    updating: Cell<bool>,
    // How many passes the settling going on has asked for.
    rounds: Cell<u32>,
}

// A box as it was last resolved.
#[derive(Clone)]
struct Anchored {
    // The style it is resolved from (`base_style`), and that with its position option applied.
    base: Arc<ComputedValues>,
    option: usize,
    styled: Arc<ComputedValues>,
    resolved: Resolved,
    trial: Trial,
    // Whether it fits in that where it is laid out.
    fits: bool,
    // The option the last rendering update that found it to fit in one showed it in (§6.5.1.1 "last successful position
    // option") — before the one it has, where that was shown since.
    shown: Option<usize>,
    is_shown: Cell<bool>,
    // How far the scrolling of its default anchor has carried it since it was placed, as a scroll shift (§3.3 "default scroll
    // shift"): as of the last rendering update, or the last time it was laid out elsewhere (Chrome and Firefox).
    shift: [f64; 2],
    // Whether its `position-visibility` hides it.
    hidden: bool,
}

// What takes a property that is not inherited by itself — `height: inherit` — from a box placed by an anchor, or from another
// such heir: the property's computed value there, the length its anchor functions or its position option came to (Chrome;
// Firefox has the cascade's).
struct Heir {
    // The cascade's style of it, the resolved one of its parent, and what the one's rules come to under the other.
    base: Arc<ComputedValues>,
    parent: Arc<ComputedValues>,
    used: Arc<ComputedValues>,
}

// What a position option comes to where its anchors are.
#[derive(Clone)]
struct Resolved {
    used: Arc<ComputedValues>,
    place: Option<Place>,
    // Its default anchor box, and the remembered scroll offset of every box it is placed by (§3.3).
    anchor: Option<NodeId>,
    remembered: Vec<(NodeId, [f64; 2])>,
    // The axes it compensates for the scrolling of its default anchor in.
    compensates: [bool; 2],
    // Its inset-modified containing block, `[left, top, right, bottom]` in the page as it is laid out.
    room: [f64; 4],
    // Whether it refers to a default anchor box it has not.
    dangling: bool,
}

// Where a box is laid out, which its style does not say, in physical coordinates from the corner of its containing block.
#[derive(Clone, Copy)]
pub(crate) struct Place {
    // The area it is laid out in, `[x, y, width, height]`: what its insets are from and its percentages of.
    area: [f64; 4],
    // …and the one it is kept in, where it overflows that: its containing block's as it was.
    bounds: [f64; 4],
    // The middle of its default anchor box, where it is centred on that; NaN in an axis it is not.
    middle: [f64; 2],
    // How it is aligned across and down, where its `justify-self` and `align-self` leave it to the `position-area`.
    pub(crate) toward: [Option<Toward>; 2],
}
impl Place {
    // …as the layout reads it (layout.rs `Input::place_start`).
    pub(crate) fn figures(&self) -> [f64; crate::layout::PLACE_LEN] {
        let ([x, y, w, h], [bx, by, bw, bh], [mx, my]) = (self.area, self.bounds, self.middle);
        [x, y, w, h, bx, by, bw, bh, mx, my]
    }
    // Whether it is `other`, a middle that is none being none.
    fn is(&self, other: &Place) -> bool {
        self.toward == other.toward && self.figures().iter().zip(other.figures()).all(|(a, b)| *a == b || a.is_nan() && b.is_nan())
    }
}
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Toward {
    // An edge of the area — `alone`, whatever it overflows, for the one inset of that axis it has.
    Edge { side: Side, alone: bool },
    Center,
    Anchor,
}

// How far the choice among a box's position options has come.
#[derive(Clone, PartialEq)]
enum Trial {
    // It is being laid out in one after the other: those left, the next one last.
    Trying(Vec<usize>),
    // It has the first it fits in, or fits in none: chosen where all of this was — None until it is laid out there, or for
    // one with nothing to choose from.
    Chosen(Option<Tried>),
    // It still fits in the one it was last shown in, whatever the others come to.
    Kept,
}
// Where an option was chosen: the box's margin box, and what it has there and in each option there is — from the corner of
// its containing block, with which they may all move.
type Tried = ([f64; 4], [f64; 4], Vec<Option<Reach>>);
// The room a box has in a position option, and the style that says how much of it it takes.
#[derive(Clone)]
struct Reach {
    room: [f64; 4],
    used: Arc<ComputedValues>,
}
impl PartialEq for Reach {
    fn eq(&self, other: &Reach) -> bool {
        self.room == other.room && self.used.get_position() == other.used.get_position() && self.used.get_margin() == other.used.get_margin()
    }
}

// The slack a box is said to fit with: what a sum of layout figures may be off by.
const EPSILON: f64 = 0.02;
// How many passes one settling may ask for, beside the one each box of a chain of anchors takes: more than any page's options
// do, and an end to boxes that never come to rest.
const MOST_ROUNDS: u32 = 200;

const SIDES: [PhysicalSide; 4] = [PhysicalSide::Top, PhysicalSide::Right, PhysicalSide::Bottom, PhysicalSide::Left];

impl Anchors {
    // The style `id` is resolved to, a box placed by an anchor or an heir of one, `base` being the cascade's of it.
    #[inline]
    pub(crate) fn resolved_style(&self, id: NodeId, base: Arc<ComputedValues>) -> Arc<ComputedValues> {
        let base = self.inherited(id, base);
        match self.get(id) {
            Some(anchored) if Arc::ptr_eq(&anchored.base, &base) => anchored.resolved.used.clone(),
            _ => base,
        }
    }
    // …and the one that is resolved from: the cascade's, or an heir's.
    fn inherited(&self, id: NodeId, base: Arc<ComputedValues>) -> Arc<ComputedValues> {
        match self.heirs.borrow().get(&id) {
            Some(heir) if Arc::ptr_eq(&heir.base, &base) => heir.used.clone(),
            _ => base,
        }
    }
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.boxes.borrow().is_empty()
    }
    fn get(&self, id: NodeId) -> Option<Rc<Anchored>> {
        self.boxes.borrow().get(&id).cloned().flatten()
    }
    // Whether its `position-visibility` hides box `id`, and all it holds: "force-hidden", whatever its `visibility` says —
    // which `getComputedStyle` and `innerText` are told nothing of (Chrome and Firefox).
    pub(crate) fn hides(&self, id: NodeId) -> bool {
        self.hides.get() && self.get(id).is_some_and(|b| b.hidden)
    }
    fn most_rounds(&self) -> u32 {
        MOST_ROUNDS + self.boxes.borrow().len() as u32
    }
    pub(crate) fn place(&self, id: NodeId) -> Option<Place> {
        self.get(id)?.resolved.place
    }
    // An element is styled as `styles` have it, its own and its `::before`'s and `::after`'s.
    pub(crate) fn note_styled<'s>(&self, id: NodeId, styles: impl Iterator<Item = &'s Arc<ComputedValues>>) {
        for style in styles {
            let b = style.get_box();
            if !b.anchor_name.value.0.is_empty() {
                self.named.borrow_mut().insert(id);
            }
            if !b.anchor_scope.is_none() {
                self.scoped.set(true);
            }
            if is_anchored(style) {
                self.styled.set(true);
            }
        }
    }
    pub(crate) fn has_styled(&self) -> bool {
        self.styled.get()
    }
    // The walk has come to box `id`, out of flow and of the cascaded or resolved style `style`.
    pub(crate) fn note(&self, id: NodeId, style: &ComputedValues) {
        if !self.boxes.borrow().contains_key(&id) && is_anchored(style) {
            self.boxes.borrow_mut().insert(id, None);
            self.stale.set(true);
        }
    }
    // A pass laid the document out — one in which something `moved`, or for a painter alone.
    pub(crate) fn laid_out(&self, moved: bool) {
        self.laid_anew.set(moved && self.rounds.get() == 0);
        self.moved();
    }
    // …or something came into its top layer or left it, or an `<svg>` draws otherwise.
    pub(crate) fn moved(&self) {
        self.stale.set(!self.is_empty());
    }
    pub(crate) fn forget(&mut self, id: NodeId) {
        if !self.is_empty() {
            self.boxes.get_mut().remove(&id);
        }
        if !self.heirs.get_mut().is_empty() {
            self.heirs.get_mut().remove(&id);
        }
        if !self.named.get_mut().is_empty() {
            self.named.get_mut().remove(&id);
        }
    }
}

// Whether a box of `style` is an absolutely positioned one placed by an anchor, tried in other positions, or hidden for either.
pub(crate) fn is_anchored(style: &ComputedValues) -> bool {
    let pos = style.get_position();
    style.get_box().clone_position().is_absolutely_positioned()
        && (!pos.position_area.is_none()
            || !matches!(pos.position_anchor.value, PositionAnchorKeyword::Normal | PositionAnchorKeyword::None)
            || !pos.position_try_fallbacks.value.is_none()
            || pos.position_visibility.contains(PositionVisibility::NO_OVERFLOW)
            || [pos.align_self.0, pos.justify_self.0].iter().any(|a| a.value() == AlignFlags::ANCHOR_CENTER)
            || has_anchor_function(style))
}
// The style `style` computes to where it has anchor functions and no layout is to resolve them, a box's of no `position` they
// work in: each its fallback.
pub(crate) fn unplaced(engine: &StyleEngine, style: &Arc<ComputedValues>) -> Option<Arc<ComputedValues>> {
    let placed = style.get_box().clone_position().is_absolutely_positioned();
    (!placed && has_anchor_function(style)).then(|| with_functions(engine, style, &Unresolvable, [false; 2]))
}
// …and those the cascade gave an element and its pseudo-elements.
pub(crate) fn resolve_unplaced(engine: &StyleEngine, styles: &mut ElementStyles) {
    if let Some(resolved) = styles.primary.as_ref().and_then(|style| unplaced(engine, style)) {
        styles.primary = Some(resolved);
    }
    if !styles.pseudos.is_empty() {
        for pseudo in &crate::walk::PSEUDOS {
            if let Some(resolved) = styles.pseudos.get(pseudo).and_then(|style| unplaced(engine, style)) {
                styles.pseudos.set(pseudo, resolved);
            }
        }
    }
}
fn has_anchor_function(style: &ComputedValues) -> bool {
    let (pos, margin) = (style.get_position(), style.get_margin());
    insets(style).iter().any(|i| i.has_anchor_function())
        || [&pos.width, &pos.height, &pos.min_width, &pos.min_height].iter().any(|s| s.has_anchor_function())
        || [&pos.max_width, &pos.max_height].iter().any(|s| s.has_anchor_function())
        || [&margin.margin_top, &margin.margin_right, &margin.margin_bottom, &margin.margin_left].iter().any(|m| m.has_anchor_function())
}
fn insets(style: &ComputedValues) -> [&Inset; 4] {
    let pos = style.get_position();
    [&pos.top, &pos.right, &pos.bottom, &pos.left]
}

// The anchor functions of a style no layout resolves: each comes to its fallback.
struct Unresolvable;
impl AnchorResolver for Unresolvable {
    fn offset(&self, _: &TreeScoped<DashedIdent>, _: &AnchorSide, _: PhysicalSide) -> Option<Length> {
        None
    }
    fn size(&self, _: &TreeScoped<DashedIdent>, _: AnchorSizeKeyword, _: PhysicalAxis) -> Option<Length> {
        None
    }
}
// `style`, an element's or a pseudo-element's, with no anchor function of it left: as a box placed by an anchor was resolved,
// or as one of none has them.
pub(crate) fn computed_values(engine: &StyleEngine, style: Arc<ComputedValues>) -> Arc<ComputedValues> {
    if has_anchor_function(&style) { with_functions(engine, &style, &Unresolvable, [false; 2]) } else { style }
}
// Whether the computed value of `longhand` is the layout's to say for a box placed by an anchor: an "accepted @position-try
// property" (§6.4).
pub(crate) fn is_position_try_property(longhand: LonghandId) -> bool {
    NonCustomPropertyId::from(longhand).allowed_in_rule(CssRuleType::PositionTry.into())
}

// `style` with its anchor functions what `resolver` makes of them — one it makes nothing of its property's initial value
// ("invalid at computed-value time") — and the `auto` insets and margins of the axes `zeroes` 0 (§3.1, §4.2).
fn with_functions(engine: &StyleEngine, style: &Arc<ComputedValues>, resolver: &dyn AnchorResolver, zeroes: [bool; 2]) -> Arc<ComputedValues> {
    use style::values::computed::{Margin, MaxSize, Size};
    let zero = || LengthPercentage::new_length(Length::new(0.0));
    let axis_of = |side: PhysicalSide| usize::from(matches!(side, PhysicalSide::Top | PhysicalSide::Bottom));
    let axis = |side| [PhysicalAxis::Horizontal, PhysicalAxis::Vertical][axis_of(side)];
    let pos = style.get_position();
    let margin = style.get_margin();
    let mut sides = insets(style).into_iter().zip(SIDES).map(|(inset, side)| match inset.resolve_anchors(side, resolver).unwrap_or(Inset::Auto) {
        Inset::Auto if zeroes[axis_of(side)] => Inset::LengthPercentage(zero()),
        inset => inset,
    });
    let [top, right, bottom, left] = std::array::from_fn(|_| sides.next().expect("a side"));
    let mut margins = [&margin.margin_top, &margin.margin_right, &margin.margin_bottom, &margin.margin_left].into_iter().zip(SIDES).map(|(m, side)| {
        match m.resolve_anchors(axis(side), resolver).unwrap_or(GenericMargin::LengthPercentage(zero())) {
            Margin::Auto if zeroes[axis_of(side)] => Margin::LengthPercentage(zero()),
            m => m,
        }
    });
    let [margin_top, margin_right, margin_bottom, margin_left] = std::array::from_fn(|_| margins.next().expect("a side"));
    let size = |s: &Size, axis| s.resolve_anchors(axis, resolver).unwrap_or(Size::Auto);
    let most = |s: &MaxSize, axis| s.resolve_anchors(axis, resolver).unwrap_or(MaxSize::None);
    let (across, down) = (PhysicalAxis::Horizontal, PhysicalAxis::Vertical);
    let sizes = [size(&pos.width, across), size(&pos.height, down), size(&pos.min_width, across), size(&pos.min_height, down)];
    let bounds = [most(&pos.max_width, across), most(&pos.max_height, down)];
    let mut b = StyleBuilder::for_derived_style(engine.device(), None, style, None);
    b.rules = style.rules.clone();
    let p = b.mutate_position();
    [p.top, p.right, p.bottom, p.left] = [top, right, bottom, left];
    [p.width, p.height, p.min_width, p.min_height] = sizes;
    [p.max_width, p.max_height] = bounds;
    let m = b.mutate_margin();
    [m.margin_top, m.margin_right, m.margin_bottom, m.margin_left] = [margin_top, margin_right, margin_bottom, margin_left];
    b.build()
}

// ── the target anchor element ──────────────────────────────────────────────────────────────────────────────────────

// The shadow root of the tree a name declared at cascade level `level` for box `id` is of, None for the document's.
fn scope_root(engine: &StyleEngine, arena: &RealmArena, id: NodeId, level: CascadeLevel) -> Option<NodeId> {
    engine.scope_root(arena, geometry::originating_element(arena, id), level)
}

// Where a box is in flat tree order: which child each element on the way down to it is, a `::before` ahead of all of them and
// an `::after` behind.
fn flat_path(arena: &RealmArena, mut id: NodeId) -> Vec<usize> {
    let mut path = Vec::new();
    while let (Some(node), Some(parent)) = (arena.get(id), geometry::flat_parent(arena, id)) {
        let children = arena.get(parent).map_or(&[][..], |p| geometry::flat_children(arena, p));
        path.push(match node.generated_of {
            Some((_, which)) if usize::from(which) == crate::dom::AFTER => usize::MAX,
            Some((_, which)) if !crate::dom::is_element_backed(usize::from(which)) => 0,
            _ => children.iter().position(|&c| c == id).map_or(0, |at| at + 1),
        });
        id = parent;
    }
    path.reverse();
    path
}

// A look for anchors, of the boxes of one settling: the named ones by their name, the tree it is of and the element its
// scope ends at (`anchor-scope`), in tree order.
struct Finder<'a> {
    engine: &'a StyleEngine,
    arena: &'a RealmArena,
    named: FxHashMap<(Atom, Option<NodeId>, Option<NodeId>), Vec<NodeId>>,
}
impl<'a> Finder<'a> {
    fn new(engine: &'a StyleEngine, arena: &'a RealmArena) -> Self {
        let mut finder = Finder { engine, arena, named: FxHashMap::default() };
        let mut found = Vec::new();
        arena.anchors.named.borrow_mut().retain(|&id| {
            let mut names = false;
            let pseudos = [crate::dom::BEFORE, crate::dom::AFTER].into_iter().filter_map(|which| arena.get(id)?.pseudo_box(which));
            for of in std::iter::once(id).chain(pseudos) {
                if let Some(style) = box_style(arena, of).filter(|s| !s.get_box().anchor_name.value.0.is_empty()) {
                    names = true;
                    found.push((of, style));
                }
            }
            names
        });
        if found.len() > 1 {
            found.sort_by_cached_key(|&(id, _)| flat_path(arena, id));
        }
        for (id, style) in found {
            let anchor_name = &style.get_box().anchor_name;
            let tree = scope_root(engine, arena, id, anchor_name.scope);
            for name in anchor_name.value.0.iter() {
                let scope = finder.scope_around(Some(id), &name.0, tree);
                finder.named.entry((name.0.clone(), tree, scope)).or_default().push(id);
            }
        }
        finder
    }
    // The nearest element from `at` up whose `anchor-scope` ends the scope of the name `name` of the tree `tree`.
    fn scope_around(&self, mut at: Option<NodeId>, name: &Atom, tree: Option<NodeId>) -> Option<NodeId> {
        if !self.arena.anchors.scoped.get() {
            return None;
        }
        while let Some(id) = at {
            let scopes = box_style(self.arena, id).is_some_and(|style| {
                let scope = &style.get_box().anchor_scope;
                !scope.is_none() && scope.value.contains(name) && scope_root(self.engine, self.arena, id, scope.scope) == tree
            });
            if scopes {
                return Some(id);
            }
            at = geometry::flat_parent(self.arena, id);
        }
        None
    }
    // The target anchor element of box `of` for the name `name`: the last box of that name in tree order that it may be
    // placed by, of the tree the name is written for. (The text has its nearest ancestor of that name go first, and a name of
    // a tree around that one do as well; neither Chrome nor Firefox does either.)
    fn find(&self, of: NodeId, name: &TreeScoped<DashedIdent>) -> Option<NodeId> {
        if self.named.is_empty() {
            return None;
        }
        let tree = scope_root(self.engine, self.arena, of, name.scope);
        let scope = self.scope_around(geometry::flat_parent(self.arena, of), &name.value.0, tree);
        let boxes = self.named.get(&(name.value.0.clone(), tree, scope))?;
        boxes.iter().rev().copied().find(|&id| self.is_acceptable(id, of))
    }
    // The implicit anchor element of box `of` (§2.4.1): the element a pseudo-element is of, a customizable select's picker's
    // among them, or a popover's invoker (HTML: "the implicit anchor element for an element being shown as a popover").
    fn implicit(&self, of: NodeId) -> Option<NodeId> {
        let origin = self.arena.get(of)?.generated_of.map(|(origin, _)| origin);
        origin.or_else(|| self.arena.popovers.trigger_of(of)).filter(|&id| self.is_acceptable(id, of))
    }
    // Whether box `of` may be placed by `anchor`, which is laid out before it (§2.3 "acceptable anchor element").
    fn is_acceptable(&self, anchor: NodeId, of: NodeId) -> bool {
        let arena = self.arena;
        let boxed = |id: NodeId| arena.get(id).is_some_and(|n| geometry::laid(arena, n).is_some() || geometry::laid_frags(arena, n).is_some_and(|f| !f.is_empty()));
        if anchor == of || !(boxed(anchor) || crate::svg_geometry::outer_svg(arena, anchor).is_some()) {
            return false;
        }
        // (…the box around it, or it itself, that `of`'s containing block is the containing block of)
        let Some(node) = arena.get(of) else { return false };
        let block = node.containing_block;
        let mut at = anchor;
        let positioned = loop {
            let Some(n) = arena.get(at) else { return false };
            let positioned = geometry::laid(arena, n).is_some_and(|b| b.out_of_flow != 0);
            let within = if positioned { n.containing_block } else { geometry::spanned_columns(arena, at).or_else(|| crate::hit_test::box_parent_or_inline(arena, at)) };
            if within == block {
                break positioned;
            }
            let Some(within) = within else { return false };
            at = within;
        };
        let layer = |id| self.top_layer_around(id);
        let (its, own) = (layer(at), layer(of));
        let before = match (its, own) {
            (None, Some(_)) => true,
            _ if its != own => its.zip(own).is_some_and(|(its, own)| its < own),
            _ => !positioned || flat_path(arena, at) < flat_path(arena, of),
        };
        before && self.skipped_around(anchor).is_none_or(|by| self.is_within(of, by))
    }
    fn top_layer_around(&self, mut id: NodeId) -> Option<usize> {
        loop {
            if self.arena.in_top_layer(id) {
                return self.arena.top_layer_place(id);
            }
            id = geometry::flat_parent(self.arena, id)?;
        }
    }
    // The nearest element whose skipped contents `id` is in.
    fn skipped_around(&self, mut id: NodeId) -> Option<NodeId> {
        while let Some(around) = geometry::flat_parent(self.arena, id) {
            if crate::rendered::skips(self.arena, around) {
                return Some(around);
            }
            id = around;
        }
        None
    }
    fn is_within(&self, mut id: NodeId, around: NodeId) -> bool {
        while id != around {
            let Some(up) = geometry::flat_parent(self.arena, id) else { return false };
            id = up;
        }
        true
    }
}

// ── a position option, resolved ────────────────────────────────────────────────────────────────────────────────────

// A box's containing block, before any `position-area`: itself, None for the viewport or the initial one; the corner of its
// padding box, or of the area of a grid the box is in; all of that, or of what it scrolls; that, whatever area of a grid the
// box is in, which it is kept in; that padding box; and its writing mode.
struct ContainingBlock {
    id: Option<NodeId>,
    corner: [f64; 2],
    rect: [f64; 4],
    bounds: [f64; 4],
    padding: [f64; 4],
    wm: WritingMode,
    sides: [Side; 4],
}
fn containing_block(arena: &RealmArena, id: NodeId, scrollable: bool) -> Option<ContainingBlock> {
    let node = arena.get(id)?;
    let b = geometry::laid(arena, node)?;
    let around = node.containing_block;
    let style = match around.filter(|&cb| Some(cb) != arena.layout_root) {
        Some(cb) => box_style(arena, cb)?,
        None => crate::walk::principal_style(arena, arena.layout_root?)?,
    };
    let padding = match around {
        Some(cb) => geometry::padding_rect(arena, cb)?,
        None => [0.0, 0.0, arena.viewport[0], arena.viewport[1]],
    };
    let corner = b.area.map_or([padding[0], padding[1]], |[x, y, ..]| [padding[0] + x, padding[1] + y]);
    let scrolled = match around {
        _ if !scrollable => None,
        Some(cb) => geometry::scrollable_block(arena, cb),
        None if geometry::is_fixed(b) => None,
        None => arena.layout_root.map(|root| geometry::root_scroll_seed(arena, root)),
    };
    let bounds = scrolled.unwrap_or(padding);
    let rect = b.area.map_or(bounds, |[_, _, w, h]| [corner[0], corner[1], w, h]);
    Some(ContainingBlock { id: around, corner, rect, bounds, padding, wm: style.writing_mode, sides: crate::walk::flow_sides(&style) })
}

struct Resolver<'a> {
    finder: &'a Finder<'a>,
    of: NodeId,
    own: [Side; 4],
    own_wm: WritingMode,
    block: &'a ContainingBlock,
    // The area the insets are from.
    area: [f64; 4],
    anchor: Option<NodeId>,
    // The remembered scroll offsets of the boxes it follows the scrolling of (`follows`): those it was given, and those it took
    // as it came to a box.
    remembered: RefCell<Vec<(NodeId, [f64; 2])>>,
    // …and those of the boxes it placed the box by, across and down.
    used: RefCell<[Vec<NodeId>; 2]>,
    dangling: Cell<bool>,
}
impl Resolver<'_> {
    fn target(&self, name: &TreeScoped<DashedIdent>) -> Option<NodeId> {
        if name.value.is_empty() {
            self.dangling.set(self.dangling.get() || self.anchor.is_none());
            return self.anchor;
        }
        self.finder.find(self.of, name)
    }
    // Whether the box follows the scrolling of `id`: its default anchor box, or one the same box scrolls.
    fn follows(&self, id: NodeId) -> bool {
        let scroller = |id| geometry::scroller_around(self.finder.arena, id);
        self.anchor.is_some_and(|anchor| id == anchor || scroller(id) == scroller(anchor))
    }
    // Box `id` in the coordinates its containing block's contents are laid out in, moved by its remembered scroll offset. One
    // the box does not follow is where it is with nothing scrolled (Chrome and Firefox, where the text has its offset
    // remembered as well).
    fn rect(&self, id: NodeId) -> Option<[f64; 4]> {
        let arena = self.finder.arena;
        let current = scroll_offset(arena, id, self.of);
        let known = self.remembered.borrow().iter().find(|(of, _)| *of == id).map(|&(_, offset)| offset);
        let remembered = known.unwrap_or_else(|| {
            if !self.follows(id) {
                return [0.0; 2];
            }
            self.remembered.borrow_mut().push((id, current));
            current
        });
        let [x, y, w, h] = geometry::box_within(arena, id, self.of, self.block.id)?;
        Some([x + current[0] - remembered[0], y + current[1] - remembered[1], w, h])
    }
}
impl AnchorResolver for Resolver<'_> {
    fn offset(&self, name: &TreeScoped<DashedIdent>, side: &AnchorSide, property: PhysicalSide) -> Option<Length> {
        let id = self.target(name)?;
        let [x, y, w, h] = self.rect(id)?;
        let down = matches!(property, PhysicalSide::Top | PhysicalSide::Bottom);
        self.used.borrow_mut()[usize::from(down)].push(id);
        let far = matches!(property, PhysicalSide::Right | PhysicalSide::Bottom);
        let from_far = |sides| starts_far(sides, down);
        let (keyword, along) = match side {
            AnchorSide::Keyword(AnchorSideKeyword::Center) => (AnchorSideKeyword::Start, 0.5),
            AnchorSide::Keyword(keyword) => (*keyword, 0.0),
            AnchorSide::Percentage(p) => (AnchorSideKeyword::Start, f64::from(p.0)),
        };
        let end = match keyword {
            AnchorSideKeyword::Inside => far,
            AnchorSideKeyword::Outside => !far,
            AnchorSideKeyword::Top | AnchorSideKeyword::Left => false,
            AnchorSideKeyword::Bottom | AnchorSideKeyword::Right => true,
            AnchorSideKeyword::Start | AnchorSideKeyword::Center => from_far(&self.block.sides),
            AnchorSideKeyword::End => !from_far(&self.block.sides),
            AnchorSideKeyword::SelfStart => from_far(&self.own),
            AnchorSideKeyword::SelfEnd => !from_far(&self.own),
        };
        let ([start, size], [from, room]) = if down { ([y, h], [self.area[1], self.area[3]]) } else { ([x, w], [self.area[0], self.area[2]]) };
        let along = if end { 1.0 - along } else { along };
        let at = start + size * along;
        Some(Length::new(if far { from + room - at } else { at - from } as f32))
    }
    fn size(&self, name: &TreeScoped<DashedIdent>, size: AnchorSizeKeyword, property: PhysicalAxis) -> Option<Length> {
        let [_, _, w, h] = self.rect(self.target(name)?)?;
        let across = |wm: WritingMode, inline: bool| wm.is_horizontal() == inline;
        let across = match size {
            AnchorSizeKeyword::None => property == PhysicalAxis::Horizontal,
            AnchorSizeKeyword::Width => true,
            AnchorSizeKeyword::Height => false,
            AnchorSizeKeyword::Block => across(self.block.wm, false),
            AnchorSizeKeyword::Inline => across(self.block.wm, true),
            AnchorSizeKeyword::SelfBlock => across(self.own_wm, false),
            AnchorSizeKeyword::SelfInline => across(self.own_wm, true),
        };
        Some(Length::new(if across { w } else { h } as f32))
    }
}

// Whether an axis, the vertical one where it is `down`, starts from the right or the bottom in a flow of sides `sides`
// (`walk::flow_sides`).
fn starts_far(sides: &[Side; 4], down: bool) -> bool {
    let across = matches!(sides[0], Side::Left | Side::Right);
    matches!(if across == down { sides[2] } else { sides[0] }, Side::Right | Side::Bottom)
}

// The scroll offset of anchor `id` for box `of`: what every scroll container around it, up to `of`'s containing block, has
// carried it by, and the sticking of what sticks (§3.3).
fn scroll_offset(arena: &RealmArena, id: NodeId, of: NodeId) -> [f64; 2] {
    let [x, y] = geometry::scroll_shift(arena, id);
    let [bx, by] = geometry::shift_around(arena, of);
    [x - bx, y - by]
}

// The tracks a `position-area` selects of the axis from `near` to `far` with an anchor between `start` and `end` (§3.1.1), and
// the edge — or the anchor — a box is aligned towards in them by default (§4.1).
fn tracks(track: PositionAreaTrack, [near, far]: [f64; 2], [start, end]: [f64; 2], sides: [Side; 2]) -> ([f64; 2], Toward) {
    let (near, far) = (near.min(start), far.max(end));
    let edge = |side| Toward::Edge { side, alone: false };
    match track {
        PositionAreaTrack::Start => ([near, start], edge(sides[1])),
        PositionAreaTrack::SpanStart => ([near, end], edge(sides[1])),
        PositionAreaTrack::Center => ([start, end], Toward::Center),
        PositionAreaTrack::SpanEnd => ([start, far], edge(sides[0])),
        PositionAreaTrack::End => ([end, far], edge(sides[0])),
        PositionAreaTrack::SpanAll => ([near, far], Toward::Anchor),
    }
}

// Box `of` as the style `styled` of one of its options has it where its anchors are — with the scroll offsets remembered of
// those in `remembered`, and any other's as it is.
fn resolve(finder: &Finder<'_>, of: NodeId, styled: &Arc<ComputedValues>, remembered: Vec<(NodeId, [f64; 2])>) -> Option<Resolved> {
    let arena = finder.arena;
    let pos = styled.get_position();
    let area = pos.position_area;
    let anchor = match &pos.position_anchor.value {
        PositionAnchorKeyword::Normal if area.is_none() => None,
        PositionAnchorKeyword::None => None,
        PositionAnchorKeyword::Normal | PositionAnchorKeyword::Auto => finder.implicit(of),
        PositionAnchorKeyword::Ident(name) => finder.find(of, &TreeScoped { value: name.clone(), scope: pos.position_anchor.scope }),
    };
    let block = containing_block(arena, of, anchor.is_some())?;
    let fixed = arena.get(of).and_then(|n| geometry::laid(arena, n)).is_some_and(geometry::is_fixed);
    let mut resolver = Resolver {
        finder,
        of,
        own: crate::walk::flow_sides(styled),
        own_wm: styled.writing_mode,
        area: block.rect,
        block: &block,
        anchor,
        remembered: RefCell::new(remembered),
        used: RefCell::default(),
        dangling: Cell::new(anchor.is_none() && !area.is_none()),
    };
    let at = anchor.and_then(|id| resolver.rect(id));
    let mut toward = [None; 2];
    let selected = at.filter(|_| !area.is_none());
    if let Some(at) = selected {
        (resolver.area, toward) = area_of(area, &block, styled, at);
    }
    // (…each axis's alignment, by the containing block's axes)
    let by_axis = if block.wm.is_vertical() { [pos.align_self.0, pos.justify_self.0] } else { [pos.justify_self.0, pos.align_self.0] };
    let centered = by_axis.map(|a| a.value() == AlignFlags::ANCHOR_CENTER);
    if centered != [false; 2] && anchor.is_none() {
        resolver.dangling.set(true);
    }
    let zeroes = [0, 1].map(|axis| selected.is_some() || at.is_some() && centered[axis]);
    let used = with_functions(finder.engine, styled, &resolver, zeroes);
    if selected.is_some() {
        let alone = lone_insets(styled, &resolver);
        toward = [0, 1].map(|axis| alone[axis].or(toward[axis]));
    }
    let aligned = by_axis.map(|a| matches!(a.value(), AlignFlags::NORMAL | AlignFlags::AUTO));
    let toward = [0, 1].map(|axis| toward[axis].filter(|_| aligned[axis]));
    let anchored = [0, 1].map(|axis| at.is_some() && (centered[axis] || toward[axis] == Some(Toward::Anchor)));
    // (…in an axis an inset of which is by the default anchor box, or by one the same box scrolls)
    let compensates = [0, 1].map(|axis| at.is_some() && (selected.is_some() || anchored[axis] || resolver.used.borrow()[axis].iter().any(|&id| resolver.follows(id))));
    let [cx, cy] = block.corner;
    let middle = at.map_or([f64::NAN; 2], |[x, y, w, h]| [x + w / 2.0 - cx, y + h / 2.0 - cy]);
    // (…a fixed one that goes with what the page scrolls being kept in all of that: CSS Box Alignment 3 §4.4.1.2)
    let bounds = match arena.layout_root.filter(|_| block.id.is_none() && fixed && anchor.is_some_and(|a| geometry::scrolls_with_page(arena, a))) {
        Some(root) => geometry::root_scroll_seed(arena, root),
        None => block.bounds,
    };
    let from_corner = |[x, y, w, h]: [f64; 4]| [x - cx, y - cy, w, h];
    let moved = resolver.area != block.rect || bounds != block.padding;
    let place = (at.is_some() && (selected.is_some() || centered != [false; 2] || moved)).then(|| Place {
        area: from_corner(resolver.area),
        bounds: from_corner(bounds),
        middle: [0, 1].map(|axis| if anchored[axis] { middle[axis] } else { f64::NAN }),
        toward,
    });
    let room = room_of(arena, of, &used, &block, resolver.area);
    let (remembered, dangling) = (resolver.remembered.into_inner(), resolver.dangling.get());
    Some(Resolved { used, place, anchor, remembered, compensates, room, dangling })
}
// The edge a box in a `position-area` is aligned towards in an axis with one inset, "and this is an unsafe alignment" (§4.1).
fn lone_insets(styled: &ComputedValues, resolver: &Resolver<'_>) -> [Option<Toward>; 2] {
    let mut autos = insets(styled).into_iter().zip(SIDES).map(|(inset, side)| matches!(inset.resolve_anchors(side, resolver), None | Some(Inset::Auto)));
    let [top, right, bottom, left] = std::array::from_fn(|_| autos.next().expect("a side"));
    [([left, right], [Side::Left, Side::Right]), ([top, bottom], [Side::Top, Side::Bottom])].map(|(autos, [near, far])| match autos {
        [false, true] => Some(Toward::Edge { side: near, alone: true }),
        [true, false] => Some(Toward::Edge { side: far, alone: true }),
        _ => None,
    })
}
// The area `area` selects in containing block `block` around an anchor at `at`, and the default alignment in it.
fn area_of(area: PositionArea, block: &ContainingBlock, styled: &ComputedValues, [ax, ay, aw, ah]: [f64; 4]) -> ([f64; 4], [Option<Toward>; 2]) {
    let physical = area.to_physical(block.wm, styled.writing_mode);
    let track = |k: style::values::specified::position::PositionAreaKeyword| k.track().unwrap_or(PositionAreaTrack::SpanAll);
    let [x, y, w, h] = block.rect;
    let ([left, right], across) = tracks(track(physical.first), [x, x + w], [ax, ax + aw], [Side::Left, Side::Right]);
    let ([top, bottom], down) = tracks(track(physical.second), [y, y + h], [ay, ay + ah], [Side::Top, Side::Bottom]);
    ([left, top, right - left, bottom - top], [Some(across), Some(down)])
}
// The inset-modified containing block of box `of` in `area`, by the insets of `used`: an `auto` one 0 — or, of an axis with
// neither, the box's static position its start.
fn room_of(arena: &RealmArena, of: NodeId, used: &ComputedValues, block: &ContainingBlock, [x, y, w, h]: [f64; 4]) -> [f64; 4] {
    let resolve = |inset: &Inset, basis: f64| match inset {
        Inset::LengthPercentage(lp) => Some(f64::from(lp.resolve(Length::new(basis as f32)).px())),
        _ => None,
    };
    let [top, right, bottom, left] = insets(used);
    let sides = [[resolve(left, w), resolve(right, w)], [resolve(top, h), resolve(bottom, h)]];
    let laid = arena.get(of).and_then(|n| geometry::laid(arena, n)).zip(geometry::box_in_flow(arena, of, block.id));
    let along = |axis: usize, start: f64, size: f64| {
        let [near, far] = sides[axis];
        let room = [start + near.unwrap_or(0.0), start + size - far.unwrap_or(0.0)];
        match laid.filter(|_| near.is_none() && far.is_none()) {
            Some((b, at)) if starts_far(&block.sides, axis == 1) => [room[0], at[axis] + b.static_at[axis + 2]],
            Some((b, at)) => [at[axis] + b.static_at[axis], room[1]],
            None => room,
        }
    };
    let ([left, right], [top, bottom]) = (along(0, x, w), along(1, y, h));
    [left, top, right, bottom]
}
// Box `id`'s margin box, `[left, top, right, bottom]` in the coordinates of its containing block `block`.
fn margin_box(arena: &RealmArena, id: NodeId, block: Option<NodeId>) -> Option<[f64; 4]> {
    let b = geometry::laid(arena, arena.get(id)?)?;
    let [x, y, w, h] = geometry::box_in_flow(arena, id, block)?;
    let edges = b.edges.map_or([0.0; 4], |e| [e[8], e[9], e[10], e[11]]);
    let [top, right, bottom, left] = b.used_margins.map_or(edges, |used| std::array::from_fn(|k| if used[k].is_nan() { edges[k] } else { used[k] }));
    Some([x - left, y - top, x + w + right, y + h + bottom])
}

// ── settling ───────────────────────────────────────────────────────────────────────────────────────────────────────

struct Settling<'a> {
    finder: Finder<'a>,
    // The boxes this round is to lay out elsewhere.
    moved: FxHashSet<NodeId>,
    // Whether it is the first after a pass of the page's own.
    anew: bool,
}
impl Settling<'_> {
    fn arena(&self) -> &RealmArena {
        self.finder.arena
    }
    // Whether box `id`, or one that carries it, is to be laid out elsewhere: where it is now says nothing.
    fn is_moving(&self, id: NodeId) -> bool {
        let mut at = Some(id);
        while let Some(of) = at.filter(|_| !self.moved.is_empty()) {
            if self.moved.contains(&of) {
                return true;
            }
            at = geometry::scrolled_by(self.arena(), of).map(|(by, _)| by);
        }
        false
    }
    // The style of position option `option` of box `id`, of the cascaded style `base`: the base one, or that with an item of
    // its `position-try-fallbacks` applied (§6.5.2) — None for one naming no rule.
    fn option(&self, id: NodeId, base: &Arc<ComputedValues>, option: usize, block: WritingMode) -> Option<Arc<ComputedValues>> {
        let Some(at) = option.checked_sub(1) else { return Some(base.clone()) };
        let fallbacks = &base.get_position().position_try_fallbacks;
        let item = fallbacks.value.0.get(at)?;
        self.finder.engine.position_option(self.arena(), geometry::originating_element(self.arena(), id), base, fallbacks.scope, block, item)
    }
    // The options of box `id` in the order they are tried (`position-try-order`), the first one last.
    fn options(&self, id: NodeId, base: &Arc<ComputedValues>, block: WritingMode) -> Vec<usize> {
        let count = base.get_position().position_try_fallbacks.value.0.len();
        let mut options: Vec<usize> = (0..=count).collect();
        let along = match base.get_position().position_try_order {
            PositionTryOrder::Normal => None,
            PositionTryOrder::MostWidth => Some(0),
            PositionTryOrder::MostHeight => Some(1),
            PositionTryOrder::MostBlockSize => Some(usize::from(!block.is_vertical())),
            PositionTryOrder::MostInlineSize => Some(usize::from(block.is_vertical())),
        };
        if let Some(axis) = along.filter(|_| count > 0) {
            let size = |reach: &Reach| ((reach.room[axis + 2] - reach.room[axis]) / EPSILON).round();
            let sizes: Vec<f64> = self.reaches(id, base, block).iter().map(|r| r.as_ref().map_or(f64::NEG_INFINITY, size)).collect();
            options.sort_by(|&a, &b| sizes[b].total_cmp(&sizes[a]));
        }
        options.reverse();
        options
    }

    // What box `id` has in each of its options: None in one naming no rule.
    fn reaches(&self, id: NodeId, base: &Arc<ComputedValues>, block: WritingMode) -> Vec<Option<Reach>> {
        let reach = |option| resolve(&self.finder, id, &self.option(id, base, option, block)?, Vec::new()).map(|Resolved { room, used, .. }| Reach { room, used });
        let count = base.get_position().position_try_fallbacks.value.0.len();
        (0..=count).map(reach).collect()
    }

    // Box `id` as it is to be, now that it was laid out as `was` has it — None for one no anchor places any more — and whether
    // it is to be laid out again.
    fn settled(&self, id: NodeId, was: Option<&Anchored>) -> Option<(Anchored, bool)> {
        let arena = self.arena();
        let base = base_style(arena, id).filter(|s| is_anchored(s))?;
        let ContainingBlock { id: around, wm: block, corner, .. } = containing_block(arena, id, false)?;
        let same_base = was.filter(|was| Arc::ptr_eq(&was.base, &base) || same_positions(&was.base, &base));
        let Some(was) = same_base else {
            // (…the first of its options there is, the base one if it fits in none)
            return self.next(id, &base, block, self.options(id, &base, block), None);
        };
        let styled = if Arc::ptr_eq(&was.base, &base) { was.styled.clone() } else { self.option(id, &base, was.option, block)? };
        let resolved = resolve(&self.finder, id, &styled, was.resolved.remembered.clone())?;
        if [resolved.anchor].into_iter().flatten().chain(resolved.remembered.iter().map(|r| r.0)).any(|a| self.is_moving(a)) || self.is_moving(id) {
            return Some((was.clone(), true));
        }
        let again = !same_layout(&resolved, &was.resolved);
        let mut now = Anchored { base: base.clone(), styled, resolved, ..was.clone() };
        // (…one in a `position-area` laid out in that of where its anchor has carried it whenever the page is: Chrome and
        // Firefox, where the text has the offset remembered)
        let anew = self.anew && !now.styled.get_position().position_area.is_none();
        if again {
            if anew {
                now.resolved = resolve(&self.finder, id, &now.styled, Vec::new())?;
            }
            now.shift = default_scroll_shift(arena, id, &now.resolved);
            return Some((now, true));
        }
        if anew && now.shift != [0.0; 2] {
            let mut carried = now.resolved.remembered;
            for (_, offset) in carried.iter_mut().filter(|(of, _)| now.resolved.anchor == Some(*of)) {
                *offset = std::array::from_fn(|axis| offset[axis] + now.shift[axis]);
            }
            now.resolved = resolve(&self.finder, id, &now.styled, carried)?;
            now.shift = [0.0; 2];
            if !same_layout(&now.resolved, &was.resolved) {
                return Some((now, true));
            }
        }
        // (…one style as long as it is the same, by which the walk and the layout know it)
        if Arc::ptr_eq(&now.styled, &was.styled) {
            now.resolved.used = was.resolved.used.clone();
        }
        if arena.anchors.updating.get() {
            now.shift = default_scroll_shift(arena, id, &now.resolved);
        }
        let shift = now.shift;
        let own = margin_box(arena, id, around).map_or(now.resolved.room, |own| std::array::from_fn(|k| own[k] - shift[k % 2]));
        // (…in the room it has where its anchors have scrolled to: Firefox)
        let room = match shift == [0.0; 2] {
            true => now.resolved.room,
            false => resolve(&self.finder, id, &now.styled, Vec::new())?.room,
        };
        now.fits = fits(own, room);
        if !base.get_position().position_try_fallbacks.value.is_none() {
            let tried = || {
                let mut reaches = self.reaches(id, &base, block);
                reaches.iter_mut().flatten().for_each(|reach| reach.room = from_corner(reach.room, corner));
                Some((from_corner(own, corner), from_corner(room, corner), reaches))
            };
            let shown = if was.is_shown.get() { Some(was.option) } else { was.shown };
            now.trial = match &was.trial {
                Trial::Trying(left) if !now.fits => return self.next(id, &base, block, left.clone(), was.shown),
                _ if now.fits && shown == Some(was.option) => Trial::Kept,
                Trial::Trying(_) | Trial::Chosen(None) => Trial::Chosen(tried()),
                Trial::Chosen(at) if *at == tried() => was.trial.clone(),
                // (…the one it was last shown in first, now where its anchors have scrolled to, then the others: Chrome and
                // Firefox, where the text leaves that one out)
                Trial::Chosen(_) | Trial::Kept => {
                    let mut left = self.options(id, &base, block);
                    left.retain(|&option| Some(option) != shown);
                    left.extend(shown);
                    return self.next(id, &base, block, left, shown);
                }
            };
        }
        now.hidden = self.hides(id, &now);
        Some((now, false))
    }
    // Box `id` in the next of the options `left` — or, where none is, in the one it was `shown` in, the base one if in none.
    fn next(&self, id: NodeId, base: &Arc<ComputedValues>, block: WritingMode, mut left: Vec<usize>, shown: Option<usize>) -> Option<(Anchored, bool)> {
        let as_option = |option: usize, trial: Trial| {
            let styled = self.option(id, base, option, block)?;
            let resolved = resolve(&self.finder, id, &styled, Vec::new())?;
            let shift = default_scroll_shift(self.arena(), id, &resolved);
            Some((Anchored { base: base.clone(), option, styled, resolved, trial, shown, is_shown: Cell::new(false), fits: false, shift, hidden: false }, true))
        };
        while let Some(option) = left.pop() {
            if let Some(next) = as_option(option, Trial::Trying(left.clone())) {
                return Some(next);
            }
        }
        as_option(shown.unwrap_or(0), Trial::Chosen(None))
    }
    // Whether its `position-visibility` hides box `id` (§6.6).
    fn hides(&self, id: NodeId, now: &Anchored) -> bool {
        let arena = self.arena();
        let when = now.resolved.used.get_position().position_visibility;
        when.contains(PositionVisibility::NO_OVERFLOW) && !now.fits
            || when.contains(PositionVisibility::ANCHOR_VALID) && now.resolved.dangling
            || when.contains(PositionVisibility::ANCHOR_VISIBLE) && now.resolved.anchor.is_some_and(|anchor| is_out_of_sight(arena, anchor, id))
    }
}
// An `[left, top, right, bottom]` of the page from `corner`, as near as two layouts put it.
fn from_corner(rect: [f64; 4], corner: [f64; 2]) -> [f64; 4] {
    std::array::from_fn(|k| ((rect[k] - corner[k % 2]) / EPSILON).round())
}
// How far the default anchor of box `id` has scrolled since the box was `resolved`, in the axes it compensates for that in.
fn default_scroll_shift(arena: &RealmArena, id: NodeId, resolved: &Resolved) -> [f64; 2] {
    let Resolved { anchor: Some(anchor), remembered, compensates, .. } = resolved else { return [0.0; 2] };
    let Some((_, was)) = remembered.iter().find(|(of, _)| of == anchor).filter(|_| *compensates != [false; 2]) else { return [0.0; 2] };
    let now = scroll_offset(arena, *anchor, id);
    [0, 1].map(|axis| if compensates[axis] { now[axis] - was[axis] } else { 0.0 })
}
// Whether a margin box `own`, carried where its anchor scrolled, is in the inset-modified containing block `room`.
fn fits(own: [f64; 4], room: [f64; 4]) -> bool {
    (0..2).all(|axis| room[axis] <= room[axis + 2] + EPSILON && own[axis] >= room[axis] - EPSILON && own[axis + 2] <= room[axis + 2] + EPSILON)
}
// Whether `anchor` is invisible, or clipped by intervening boxes for box `of`: by boxes around it, up to `of`'s containing
// block, to nothing.
fn is_out_of_sight(arena: &RealmArena, anchor: NodeId, of: NodeId) -> bool {
    if box_style(arena, anchor).is_some_and(|s| s.get_inherited_box().visibility != Visibility::Visible) || crate::rendered::Skipped::default().node(arena, anchor) {
        return true;
    }
    let Some([x, y, w, h]) = geometry::rendered_box(arena, anchor) else { return false };
    let block = arena.get(of).and_then(|n| n.containing_block);
    let mut seen = [x, y, x + w, y + h];
    let mut clipped = false;
    crate::hit_test::clipping_ancestors(arena, anchor, |by, clip| {
        if Some(by) == block || Some(by) == arena.layout_root {
            return false;
        }
        if let Some([cx, cy, cw, ch]) = (clip != 0).then(|| crate::hit_test::clip_rect(arena, by)).flatten() {
            for (axis, on, [from, to]) in [(0, crate::layout::CLIP_X, [cx, cx + cw]), (1, crate::layout::CLIP_Y, [cy, cy + ch])] {
                if clip & on != 0 {
                    seen[axis] = seen[axis].max(from);
                    seen[axis + 2] = seen[axis + 2].min(to);
                    // (…one with an area must have some of it left)
                    let size = [w, h][axis];
                    clipped |= if size > 0.0 { seen[axis] >= seen[axis + 2] } else { seen[axis] > seen[axis + 2] };
                }
            }
        }
        true
    });
    clipped
}
// The style box `id` is resolved from.
fn base_style(arena: &RealmArena, id: NodeId) -> Option<Arc<ComputedValues>> {
    crate::style::cascaded_style(arena, id).map(|style| arena.anchors.inherited(id, style))
}
// Whether two cascaded styles place a box alike: neither "fallback-sensitive change" (§6.5.1) between them.
fn same_positions(a: &ComputedValues, b: &ComputedValues) -> bool {
    a.get_position() == b.get_position()
        && a.get_margin() == b.get_margin()
        && a.get_box().clone_position() == b.get_box().clone_position()
        && a.writing_mode == b.writing_mode
}
// Whether a box resolved to either is laid out the same.
fn same_layout(a: &Resolved, b: &Resolved) -> bool {
    let same_place = match (&a.place, &b.place) {
        (Some(a), Some(b)) => a.is(b),
        (a, b) => a.is_none() && b.is_none(),
    };
    same_place && a.used.get_position() == b.used.get_position() && a.used.get_margin() == b.used.get_margin()
}

// The boxes an anchor places in realm `cid` resolved off the layout as it stands, where a pass or a scroll moved something
// since they were: whether any is to be laid out again.
pub(crate) fn settle_laid(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> bool {
    let anchors = &crate::dom::realm(scope, cid).anchors;
    if !anchors.stale.get() {
        return false;
    }
    let rounds = anchors.rounds.get() + 1;
    anchors.rounds.set(rounds);
    // (…whether a box fits where it was laid out asked once the containers in it are styled for the size they have there)
    if rounds < anchors.most_rounds() && crate::container_queries::restyle_moved(scope, cid) {
        return true;
    }
    let d = crate::dom::dom(scope);
    match (d.arena.enter_known(cid), d.styles.get(&cid)) {
        (Some(arena), Some(engine)) => {
            arena.anchors.stale.set(false);
            settle(engine, arena, rounds)
        }
        _ => false,
    }
}
fn settle(engine: &StyleEngine, arena: &RealmArena, rounds: u32) -> bool {
    let anchors = &arena.anchors;
    let is_laid = |id: NodeId| arena.get(id).is_some_and(|n| geometry::laid(arena, n).is_some());
    anchors.boxes.borrow_mut().retain(|&id, _| is_laid(id));
    let most_rounds = anchors.most_rounds();
    let mut ids: Vec<NodeId> = anchors.boxes.borrow().keys().copied().collect();
    let mut settling = Settling { finder: Finder::new(engine, arena), moved: FxHashSet::default(), anew: anchors.laid_anew.take() };
    // (…in the order they are laid out in, each after those it may be placed by)
    ids.sort_by_cached_key(|&id| (settling.finder.top_layer_around(id), flat_path(arena, id)));
    for id in ids {
        let was = anchors.get(id);
        let now = settling.settled(id, was.as_deref());
        let again = match &now {
            Some((_, again)) => *again,
            None => was.is_some(),
        };
        // (…one behind it in this round may be anchored in it)
        if now.as_ref().is_some_and(|(now, _)| now.hidden) {
            anchors.hides.set(true);
        }
        match now {
            Some((now, _)) => anchors.boxes.borrow_mut().insert(id, Some(Rc::new(now))),
            None => anchors.boxes.borrow_mut().remove(&id),
        };
        arena.scrolled();
        if again && rounds < most_rounds {
            settling.moved.insert(id);
        }
    }
    let hides = anchors.boxes.borrow().values().flatten().any(|b| b.hidden);
    anchors.hides.set(hides);
    settling.moved.iter().for_each(|&id| arena.note_restyled(geometry::originating_element(arena, id)));
    let again = pass_on(engine, arena) && rounds < most_rounds || !settling.moved.is_empty();
    if !again {
        anchors.rounds.set(0);
    }
    again
}

// What the boxes an anchor places were resolved to passed on to their heirs: whether any is to be laid out otherwise.
fn pass_on(engine: &StyleEngine, arena: &RealmArena) -> bool {
    let anchors = &arena.anchors;
    let was = anchors.heirs.take();
    let mut heirs = FxHashMap::default();
    let mut moved = false;
    let mut left: Vec<(NodeId, Arc<ComputedValues>, Arc<ComputedValues>)> =
        anchors.boxes.borrow().iter().filter_map(|(&id, b)| b.as_ref().map(|b| (id, b.resolved.used.clone(), b.resolved.used.clone()))).collect();
    while let Some((of, parent, around)) = left.pop() {
        let Some(node) = arena.get(of).filter(|n| n.generated_of.is_none() || n.is_element_backed()) else { continue };
        // (…an element-backed one among its flat-tree children)
        let generated = node.generated_boxes().filter(|&b| arena.get(b).is_some_and(|n| !n.is_element_backed()));
        for id in generated.chain(geometry::flat_children(arena, node).iter().copied()) {
            let inherits = |style: &Arc<ComputedValues>| style.flags.contains(ComputedValueFlags::INHERITS_RESET_STYLE);
            let Some(base) = crate::style::cascaded_style(arena, id).filter(inherits) else { continue };
            let old = was.get(&id);
            let used = match old.filter(|old| Arc::ptr_eq(&old.base, &base) && Arc::ptr_eq(&old.parent, &parent)) {
                Some(same) => same.used.clone(),
                None => engine.inheriting(arena, geometry::originating_element(arena, id), &base, &parent, &around),
            };
            if layout_relevant_change(old.map_or(&base, |old| &old.used), &used) {
                arena.note_restyled(geometry::originating_element(arena, id));
                moved = true;
            }
            // (…one an anchor places as well passes on what that has made of it)
            if anchors.get(id).is_none() {
                left.push((id, used.clone(), if boxless(&used) { around.clone() } else { used.clone() }));
            }
            heirs.insert(id, Heir { base, parent: parent.clone(), used });
        }
    }
    // (…and one that is none any more, with what the cascade gave it again)
    for (&id, old) in was.iter().filter(|(id, _)| !heirs.contains_key(id)) {
        if crate::style::cascaded_style(arena, id).is_some_and(|style| layout_relevant_change(&old.used, &style)) {
            arena.note_restyled(geometry::originating_element(arena, id));
            moved = true;
        }
    }
    anchors.heirs.replace(heirs);
    moved
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "anchoredShown", anchored_shown);
}
// __dom.anchoredShown() — the rendering update shows the calling realm's document (`show`).
fn anchored_shown(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    show(scope, cid);
}
// Realm `cid`'s document as it is shown: laid out, every box placed by an anchor where that has scrolled to (§3.3, "updated
// each frame") and in the position option it has (§6.5.1.1, "at the time that ResizeObserver events are determined and
// delivered") — as well where it is a user's scrolling that moved it, who sees it move with it.
pub(crate) fn show(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    let anchors = &crate::dom::realm(scope, cid).anchors;
    if !anchors.has_styled() {
        return;
    }
    anchors.updating.set(true);
    anchors.moved();
    let laid_out = crate::walk_ops::lay_out_realm(scope, cid).is_ok();
    let arena = crate::dom::realm(scope, cid);
    arena.anchors.updating.set(false);
    crate::observations::ran(arena, crate::observations::ANCHORED);
    if laid_out {
        arena.anchors.boxes.borrow().values().flatten().filter(|b| b.fits).for_each(|b| b.is_shown.set(true));
    }
}

// The `@position-try` rules of the names `names` moved: the boxes that may be placed by one are resolved from the start
// (a "fallback-sensitive change", §6.5.1).
pub(crate) fn rules_moved(arena: &RealmArena, names: &PrecomputedHashSet<Atom>) {
    let anchors = &arena.anchors;
    let names_one = |was: &Anchored| {
        let fallbacks = &was.base.get_position().position_try_fallbacks.value.0;
        fallbacks.iter().any(|item| matches!(item, PositionTryFallbacksItem::IdentAndOrTactic(o) if names.contains(&o.ident.0)))
    };
    for (&id, was) in anchors.boxes.borrow_mut().iter_mut().filter(|(_, was)| was.as_ref().is_some_and(|was| names_one(was))) {
        *was = None;
        arena.note_restyled(geometry::originating_element(arena, id));
    }
    anchors.moved();
}

// The subtree of `root` was taken out of its tree: its boxes are placed anew where it is put back, though it was not laid out
// between.
pub(crate) fn removed(arena: &RealmArena, root: NodeId) {
    if !arena.anchors.is_empty() {
        arena.anchors.boxes.borrow_mut().retain(|&id, _| arena.shadow_including_root(geometry::originating_element(arena, id)) != root);
    }
}

// The boxes whose cascaded style moved since they were resolved, resolved from the new one off the last layout: what is
// asked of their style before the next.
pub(crate) fn restyled(engine: &StyleEngine, arena: &RealmArena) {
    if arena.anchors.is_empty() {
        return;
    }
    resolve_restyled(engine, arena);
    pass_on(engine, arena);
}
fn resolve_restyled(engine: &StyleEngine, arena: &RealmArena) {
    let anchors = &arena.anchors;
    // (…one that is no box any more placed anew when it is one again: "whenever that element begins generating boxes", §3.3)
    let is_box = |id: NodeId| base_style(arena, id).is_some_and(|s| !s.get_box().clone_display().is_none());
    anchors.boxes.borrow_mut().retain(|&id, _| is_box(id));
    let moved: Vec<(NodeId, Rc<Anchored>)> = anchors.boxes.borrow().iter().filter_map(|(&id, was)| Some((id, was.clone()?))).collect();
    let moved: Vec<_> = moved.into_iter().filter(|(id, was)| base_style(arena, *id).is_some_and(|base| !Arc::ptr_eq(&base, &was.base))).collect();
    if moved.is_empty() {
        return;
    }
    let settling = Settling { finder: Finder::new(engine, arena), moved: FxHashSet::default(), anew: false };
    for (id, was) in moved {
        let Some(base) = base_style(arena, id).filter(|base| same_positions(base, &was.base)) else { continue };
        let Some(block) = containing_block(arena, id, false) else { continue };
        let Some(styled) = settling.option(id, &base, was.option, block.wm) else { continue };
        if let Some(resolved) = resolve(&settling.finder, id, &styled, was.resolved.remembered.clone()) {
            let now = Anchored { base, styled, resolved: Resolved { place: was.resolved.place, ..resolved }, ..(*was).clone() };
            anchors.boxes.borrow_mut().insert(id, Some(Rc::new(now)));
        }
    }
}

// ── what the geometry asks ─────────────────────────────────────────────────────────────────────────────────────────

// How far box `id` is carried by the scrolling of its default anchor, as a scroll shift.
pub(crate) fn scroll_shift(arena: &RealmArena, id: NodeId) -> Option<[f64; 2]> {
    arena.anchors.get(id).map(|b| b.shift)
}
// Whether box `id` goes with an anchor scrolled otherwise than the box's own surroundings are.
pub(crate) fn is_carried(arena: &RealmArena, id: NodeId) -> bool {
    arena.anchors.get(id).is_some_and(|b| {
        let Resolved { anchor, compensates, .. } = &b.resolved;
        *compensates != [false; 2] && anchor.is_some_and(|anchor| scroll_offset(arena, anchor, id) != [0.0; 2])
    })
}
// The axes the page's scrolling moves the fixed box `id` in: those it follows an anchor in that goes with the page.
pub(crate) fn carried_by_page(arena: &RealmArena, id: NodeId) -> [bool; 2] {
    match arena.anchors.get(id).map(|b| (b.resolved.anchor, b.resolved.compensates)) {
        Some((Some(anchor), axes)) if geometry::scrolls_with_page(arena, anchor) => axes,
        _ => [false; 2],
    }
}
// The area box `id` was laid out in, `[x, y, width, height]` in the page, where its anchor has it another than its containing
// block.
pub(crate) fn area(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    let Place { area: [x, y, w, h], .. } = arena.anchors.place(id)?;
    let [cx, cy] = containing_block(arena, id, false)?.corner;
    Some([cx + x, cy + y, w, h])
}

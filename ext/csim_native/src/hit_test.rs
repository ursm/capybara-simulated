// The PAINTING ORDER of the last layout and the HIT TEST it decides (CSS 2.1 appendix E): which box is on top at a
// viewport point (`elementFromPoint`, Capybara's click target and its obscured check), and the order the painter draws
// the boxes in — one order, so painting and hit-testing agree about what is on top.
//
// A box is placed in its stacking context by a KEY compared level by level, a key that runs out first painting first:
// the stacking chain it lives in (each enclosing context or painting unit's phase and place in the tree), then its own
// phase and place. A layer is a box, the CONTENT a box owns (its text runs and a replaced element's image), which
// paints in the inline phase of whatever the box paints inside, its outline, a table's collapsed borders, or a top layer
// element's `::backdrop`.

use crate::deep_stack::on_deep_stack;
use crate::dom::{NodeId, NodeKind, RealmArena};
use crate::style::StyleEngine;
use crate::clip_path::ClippedOff;
use crate::geometry::{box_style, flat_parent, laid, laid_frags, laid_out_box, render_parent, transform_chain, M4};
use crate::layout::{TRAIT_ORDERS, TRAIT_SKIPS};
use crate::scene_order::{back_to_front, seen_through, Plane};
use crate::walk::WalkDisplay;
use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::rc::Rc;
use style::computed_values::visibility::T as Visibility;
use style::properties::ComputedValues;
use style::values::specified::box_::{DisplayInside, DisplayOutside};

// The phases within a stacking context (appendix E): the block-level backgrounds (step 4), the floats (step 5), the
// inline-level content (step 7), the positioned boxes of `z-index` auto or 0 (step 8) — and a context's own `z-index`
// below and above those.
const PAINT_BLOCK: f64 = 0.0;
// …the borders a table's cells share over the cells: they are drawn once, of no one box (§17.6.2).
const PAINT_COLLAPSED: f64 = 0.1;
const PAINT_FLOAT: f64 = 0.2;
const PAINT_INLINE: f64 = 0.3;
const PAINT_POSITIONED: f64 = 0.5;
// …and between the last two the outlines of the context's boxes (step 7's of the inline boxes, step 10's of the others,
// which "UAs may" draw there: over the content, as Chrome does, under what is positioned over it).
const PAINT_OUTLINE: f64 = 0.4;
// …and over the whole of the root's context — whatever `z-index` anything in it declares — the TOP LAYER: each element
// in it a context of its own, in the order they went in, its `::backdrop` just under it (CSS Position 4 §4).
const PAINT_TOP_LAYER: f64 = 4_294_967_296.0;
// The phase of the planes of a 3D RENDERING CONTEXT, which are alone on its level, in place of a tree order the number of a
// part of one, over the others by how near it is (scene_order.rs).
const PAINT_PLANE: f64 = 0.05;

// The properties whose CURRENT animation makes an element a stacking context while it runs, its delay included (Chrome:
// a `@keyframes` in its delay makes one for `clip-path`, none for `mask-image`, `mix-blend-mode` or `isolation`).
pub(crate) const STACKING_ANIMATED: [&str; 8] = ["transform", "translate", "rotate", "scale", "opacity", "filter", "backdrop-filter", "clip-path"];

// What paints as one in the painting order: an element's box, the content it owns, its outline, the borders the cells of a
// table share, the anonymous block around the blocks an inline box is broken around (which draws nothing, and takes hits), or — of an element in the top layer — its `::backdrop`, a box no other box is inside, which no DOM API
// answers for and the walk lays no box out for.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Layer {
    Box(NodeId),
    Content(NodeId),
    // …a text, by its node: where a hit asks for what is topmost (`Painting::texts_at`), and one drawn after the boxes before it in
    // the box it is in (paint.rs `display_list`).
    Text(NodeId),
    Outline(NodeId),
    Collapsed(NodeId),
    BlockRun(NodeId),
    // …what of that inline box is on the lines after the last of them, over what is in them (`line_after_blocks`).
    Rest(NodeId),
    Backdrop(NodeId),
}
impl Layer {
    // The element it is of, whose box it is, owns it or originates it.
    pub(crate) fn node(self) -> NodeId {
        match self {
            Layer::Box(id) | Layer::Content(id) | Layer::Text(id) | Layer::Outline(id) | Layer::Collapsed(id) | Layer::BlockRun(id) | Layer::Rest(id) | Layer::Backdrop(id) => id,
        }
    }
}

// …and what a backdrop does: take a hit, paint anything, and where (`Painting::backdrop`), of its style.
struct Backdrop {
    style: style::servo_arc::Arc<ComputedValues>,
    hit: bool,
    inked: bool,
    at: crate::backdrops::BackdropBox,
}

// A KEY of the painting order, by its last level's place in `Painting::levels`: each level a phase and a place in the tree
// inside that phase, after the levels it is `under` — which the keys of all that is in one box share, a page nesting boxes
// as deep as it likes.
type Key = usize;
#[derive(Clone, Copy)]
struct Level {
    under: Key,
    depth: usize,
    place: [f64; 2],
    // …the plane of a 3D rendering context whose content is under it, each at its part of the plane (`plane_part`).
    plane: Option<NodeId>,
}
// The planes of a 3D RENDERING CONTEXT, by the element at its root: a side for each part of each, the first at `first` in
// `Painting::places`.
struct Scene {
    root: NodeId,
    first: usize,
    sides: Vec<Plane>,
}
// The parts of a plane, by their places in `Painting::places` — its box with what it holds behind the first plane in it, and
// what it holds after each, or its box alone where that is nothing — and where the planes in it are in its painting order.
struct PlaneParts {
    parts: Vec<usize>,
    inside: Vec<[f64; 2]>,
}
// The key of no level.
const NO_LEVEL: Key = 0;

// The key of what encloses a box, and how much of it the enclosing stacking contexts make up (`real`).
#[derive(Clone, Copy)]
struct Chain {
    key: Key,
    real: Key,
}

// The boxes of a layout in TREE ORDER, the flex and grid items of a container in their order-modified order, as one layout's
// paintings share it (`TreeOrder::of`).
#[derive(Default)]
pub(crate) struct TreeOrder {
    // Each box's place — the root's before every other's.
    order: FxHashMap<NodeId, f64>,
    preorder: Vec<NodeId>,
    // …the index past each box's subtree in `preorder`.
    ends: Vec<usize>,
    // …and whether each box is SKIPPED (rendered.rs `Skipped`), by its place in `preorder`: laid out, but hit not at all,
    // and hiding nothing — found on the walk that orders them, its parent's answer carried down.
    skipped: Vec<bool>,
    // …and the places in it of the texts asked for, each with those beside it (`Painting::text_place`), and how many of those in
    // a box were asked for alone.
    text_places: RefCell<FxHashMap<NodeId, f64>>,
    text_asks: RefCell<FxHashMap<NodeId, u32>>,
}
// The layout a kept one is of: the state of the document it was made of, and its number.
type LayoutAt = ([u32; 3], u32);
pub(crate) type KeptOrder = Option<(LayoutAt, Rc<TreeOrder>)>;
impl TreeOrder {
    // …of the document's last layout, the one made for the last painting where that was of the same: what places a box in it
    // is the layout, and the styles a restyle marks the layout dirty for (style.rs `layout_relevant_change`) — but where
    // anchors hide boxes as they scroll, or a view transition's phases show them.
    fn of(arena: &RealmArena) -> Rc<TreeOrder> {
        let at = laid_out_as(arena).filter(|_| arena.anchors.is_empty()).map(|layout| (layout, arena.layout_counts.passes));
        let mut kept = arena.tree_order.borrow_mut();
        if let Some((_, order)) = kept.as_ref().filter(|(of, _)| Some(of) == at.as_ref()) {
            return order.clone();
        }
        // (…about as many boxes as the last had)
        let boxes = kept.as_ref().map_or(0, |(_, last)| last.preorder.len());
        let mut tree = TreeOrder { order: FxHashMap::with_capacity_and_hasher(boxes, Default::default()), ..TreeOrder::default() };
        if let Some(root) = arena.layout_root {
            tree.visit(arena, root, false);
            tree.order.insert(root, -1.0);
        }
        let tree = Rc::new(tree);
        *kept = at.map(|at| (at, tree.clone()));
        tree
    }
    // Box `id`'s place in `preorder`, the root's too.
    fn place(&self, id: NodeId) -> Option<usize> {
        self.order.get(&id).map(|&at| at.max(0.0) as usize)
    }
    fn visit(&mut self, arena: &RealmArena, id: NodeId, skipped: bool) {
        let skipped = skipped || arena.hides(id);
        let at = self.preorder.len();
        self.order.insert(id, at as f64);
        self.preorder.push(id);
        self.ends.push(at + 1);
        self.skipped.push(skipped);
        // (…its style read where it may say anything of them, as the walk found: `TRAIT_SKIPS`, `TRAIT_ORDERS`)
        let plain = arena.get(id).and_then(|n| laid(arena, n)).is_some_and(|b| b.traits & (TRAIT_SKIPS | TRAIT_ORDERS) == 0);
        let style = if plain { None } else { box_style(arena, id) };
        // (…a generated box skips none of its own: its text is no box)
        let element = || arena.get(id).is_some_and(|n| n.generated_of.is_none() || n.is_element_backed());
        let skipped = skipped || !plain && element() && style.as_deref().is_some_and(|style| crate::content_visibility::skips(arena, id, style));
        for c in box_children_in(arena, id, style.as_deref()) {
            on_deep_stack(|| self.visit(arena, c, skipped));
        }
        self.ends[at] = self.preorder.len();
    }
}
// The boxes an element's box holds, in the order they paint: its `::before`, its flat-tree children — a box-less one
// replaced by its own — and its `::after`; a flex or grid container's in ORDER-MODIFIED document order (Flexbox §4.3,
// Grid §9).
fn box_children_in(arena: &RealmArena, id: NodeId, style: Option<&ComputedValues>) -> Vec<NodeId> {
    let mut out = crate::geometry::box_children(arena, id);
    // (…a legacy box's in that of `-webkit-box-ordinal-group`, its items' `order` — an inline-level child's its anonymous
    // item's, the initial 1: walk.rs `legacy_box`)
    match style.map(|s| s.get_box().clone_display().inside()) {
        Some(DisplayInside::Flex | DisplayInside::Grid) => {
            out.sort_by_key(|&c| box_style(arena, c).map_or(0, |s| s.get_position().order));
        }
        Some(DisplayInside::WebkitBox) => {
            out.sort_by_key(|&c| box_style(arena, c).map_or(1, |s| if crate::walk::legacy_inline_child(&s) { 1 } else { s.get_box().clone__webkit_box_ordinal_group() }));
        }
        _ => {}
    }
    out
}

// One question about the page's painting: the boxes in tree order and the chains asked so far.
pub(crate) struct Painting<'a> {
    pub(crate) arena: &'a RealmArena,
    // The realm's style engine, where it has one: what an element's animations and its `::backdrop` are asked of.
    pub(crate) engine: Option<&'a StyleEngine>,
    stacking_animated: Vec<String>,
    tree: Rc<TreeOrder>,
    levels: Vec<Level>,
    chains: FxHashMap<NodeId, Chain>,
    // The 3D rendering contexts asked so far, the parts of the planes in them, and the place from the back of each part: a
    // key names a part, whose place is another at another point.
    scenes: Vec<Scene>,
    planes: FxHashMap<NodeId, PlaneParts>,
    places: Vec<usize>,
    // …at this point of the viewport, or over the whole of it (`Painting::seen_at`).
    point: Option<[f64; 2]>,
    // …and each box's painted rect, as an occlusion test found it (`painted_rect`).
    painted: FxHashMap<NodeId, Option<[f64; 4]>>,
    // …and whether a box takes no hit for how it is turned, for each way it is come to from below (`unseen`).
    unseen: RefCell<FxHashMap<(NodeId, bool, bool), bool>>,
    // The runs of the layout's text, where a hit asks where that is drawn (text_geometry.rs `with_text`).
    prior: Option<&'a crate::walk::Prior>,
}

// The effects that composite a subtree as ONE image before it meets the page: an opacity below 1, a blend mode, an
// isolation, a clip path, a mask, a view-transition name, a transformable box that preserves 3D, and a `will-change`
// naming one of them.
pub(crate) fn composites_as_group(arena: &RealmArena, id: NodeId, s: &ComputedValues) -> bool {
    use style::computed_values::isolation::T as Isolation;
    use style::computed_values::mix_blend_mode::T as MixBlendMode;
    use style::computed_values::transform_style::T as TransformStyle;
    use style_traits::ToCss;
    let b = s.get_box();
    let effects = s.get_effects();
    if effects.opacity < 1.0
        || effects.mix_blend_mode != MixBlendMode::Normal
        || b.isolation == Isolation::Isolate
        || !matches!(s.get_svg().clip_path, style::values::generics::basic_shape::GenericClipPath::None)
        || s.get_svg().mask_image.0.iter().any(|i| !matches!(i, style::values::computed::Image::None))
        || s.get_ui().view_transition_name != style::values::computed::ViewTransitionName::none()
    {
        return true;
    }
    if b.transform_style == TransformStyle::Preserve3d && crate::geometry::takes_transforms(arena, id, s) {
        return true;
    }
    const GROUPING: [&str; 8] = ["opacity", "mix-blend-mode", "isolation", "clip-path", "mask", "mask-image", "view-transition-name", "transform-style"];
    let names = b.will_change.to_css_string();
    names.split(", ").any(|n| GROUPING.contains(&n))
}
impl<'a> Painting<'a> {
    pub(crate) fn new(arena: &'a RealmArena, engine: Option<&'a StyleEngine>) -> Painting<'a> {
        Painting {
            arena,
            engine,
            stacking_animated: STACKING_ANIMATED.iter().map(|p| p.to_string()).collect(),
            tree: TreeOrder::of(arena),
            levels: vec![Level { under: NO_LEVEL, depth: 0, place: [0.0; 2], plane: None }],
            chains: FxHashMap::default(),
            scenes: Vec::new(),
            planes: FxHashMap::default(),
            places: Vec::new(),
            point: None,
            painted: FxHashMap::default(),
            unseen: RefCell::default(),
            prior: None,
        }
    }

    // What the top layer element `id`'s `::backdrop` is: whether it generates a box — not `display: none` — that is
    // visible, takes a hit — not `pointer-events: none`, as a popover's is by the UA sheet — and paints anything: a
    // background, which a popover's is not by the UA sheet, a border, or what is behind it, filtered. None for one with no box.
    fn backdrop(&self, id: NodeId) -> Option<Backdrop> {
        use style::computed_values::pointer_events::T as PointerEvents;
        // (…a select's picker has none)
        if self.arena.get(id).is_some_and(|n| n.is_picker()) {
            return None;
        }
        let s = self.engine?.backdrop_style(self.arena, id)?;
        if s.get_box().clone_display().is_none() || s.get_inherited_box().visibility != Visibility::Visible {
            return None;
        }
        let bg = s.get_background();
        let inked = s.resolve_color(&bg.background_color).alpha > 0.0 || bg.background_image.0.iter().any(|i| !matches!(i, style::values::computed::Image::None)) || !s.get_effects().backdrop_filter.0.is_empty();
        let at = crate::backdrops::backdrop_box(self.arena, &s);
        let inked = inked || at.border.iter().any(|&w| w > 0.0);
        let hit = s.get_inherited_ui().pointer_events != PointerEvents::None;
        Some(Backdrop { style: s, hit, inked, at })
    }
    fn has_box(&self, id: NodeId) -> bool {
        self.arena.get(id).is_some_and(|n| laid(self.arena, n).is_some() || laid_frags(self.arena, n).is_some())
    }

    // The outer `<svg>` that draws `id`, a `<foreignObject>`: part of what that box owns, in its place among the shapes.
    fn foreign_svg(&self, id: NodeId) -> Option<NodeId> {
        self.arena.get(id).filter(|n| crate::svg_geometry::is_foreign_object(n)).and_then(|_| crate::svg_geometry::outer_svg(self.arena, id))
    }

    // …and the one of `svg`'s that `id` is, or is drawn inside.
    fn foreign_object_in(&self, svg: NodeId, id: NodeId) -> Option<NodeId> {
        std::iter::successors(Some(id), |&at| render_parent(self.arena, at)).find(|&at| self.foreign_svg(at) == Some(svg))
    }

    fn style(&self, id: NodeId) -> Option<style::servo_arc::Arc<ComputedValues>> {
        box_style(self.arena, id)
    }
    fn order_of(&self, id: NodeId) -> f64 {
        self.tree.order.get(&id).copied().unwrap_or(f64::NAN)
    }
    fn positioned(&self, s: &ComputedValues) -> bool {
        s.get_box().clone_position() != style::computed_values::position::T::Static
    }
    fn display(&self, id: NodeId, s: &ComputedValues) -> style::values::specified::box_::Display {
        s.get_box().walk_display(self.arena.get(id).map_or("", |n| n.rendering_tag()))
    }
    fn boxless(&self, id: NodeId) -> bool {
        self.style(id).is_none_or(|s| self.display(id, &s).is_contents())
    }
    // A flex or grid ITEM: an in-flow child of a box that lays its children out as items.
    fn item(&self, id: NodeId, s: &ComputedValues) -> bool {
        use style::computed_values::position::T as Position;
        if matches!(s.get_box().clone_position(), Position::Absolute | Position::Fixed) {
            return false;
        }
        let mut p = flat_parent(self.arena, id);
        while let Some(at) = p.filter(|&at| self.boxless(at) && self.arena.get(at).is_some_and(|n| n.kind == NodeKind::Element)) {
            p = flat_parent(self.arena, at);
        }
        // (…but not a legacy box's inline-level child, which is inline content of an anonymous item: walk.rs `legacy_box`)
        p.and_then(|p| self.style(p).map(|ps| (self.display(p, &ps), crate::walk::legacy_box(&ps))))
            .is_some_and(|(d, legacy)| d.is_item_container() && !(legacy && crate::walk::legacy_inline_child(s)))
    }
    fn floated(&self, id: NodeId, s: &ComputedValues) -> bool {
        use style::computed_values::position::T as Position;
        s.get_box().clone_float() != style::computed_values::float::T::None
            && !self.display(id, s).is_contents()
            && !matches!(s.get_box().clone_position(), Position::Absolute | Position::Fixed)
    }
    fn inline_level(&self, id: NodeId, s: &ComputedValues) -> bool {
        match self.display(id, s).outside() {
            DisplayOutside::Inline => true,
            // (…a part of a table right in an inline box: its anonymous table is an inline-level one, CSS 2.1 §17.2.1)
            DisplayOutside::InternalTable | DisplayOutside::TableCaption => crate::geometry::boxed_parent(self.arena, id).is_some_and(|up| self.style(up).is_some_and(|s| self.paints_box_inline(up, &s))),
            _ => false,
        }
    }
    // A non-atomic inline, which paints its own box in the inline phase of the context it sits in.
    fn paints_box_inline(&self, id: NodeId, s: &ComputedValues) -> bool {
        let d = self.display(id, s);
        matches!(d.outside(), DisplayOutside::Inline)
            && matches!(d.inside(), DisplayInside::Flow)
            && !self.arena.get(id).is_some_and(|n| crate::walk::replaced_or_control(self.arena, id, n))
    }
    fn z_index(&self, s: &ComputedValues) -> Option<i32> {
        match s.get_position().z_index {
            style::values::generics::position::GenericZIndex::Integer(z) => Some(z),
            style::values::generics::position::GenericZIndex::Auto => None,
        }
    }

    // Does the box establish a STACKING CONTEXT: `fixed` and `sticky` whatever their `z-index` (or a `will-change: position`), one in the top layer, a
    // positioned box or an item with an integer one (or a `will-change: z-index`), a box that contains fixed
    // descendants (a transform, a filter, containment), one that composites its subtree as one image — or one with a
    // current animation of a property that would, even one still waiting out its delay.
    pub(crate) fn establishes(&self, id: NodeId, s: &ComputedValues) -> bool {
        use style::computed_values::position::T as Position;
        use style::values::specified::box_::WillChangeBits;
        let Some(node) = self.arena.get(id) else { return false };
        let b = s.get_box();
        matches!(b.clone_position(), Position::Fixed | Position::Sticky)
            || b.will_change.bits.contains(WillChangeBits::POSITION)
            || self.arena.in_top_layer(id)
            || ((self.positioned(s) || self.item(id, s)) && (self.z_index(s).is_some() || b.will_change.bits.contains(WillChangeBits::Z_INDEX)))
            || crate::walk::contains_out_of_flow(s, self.arena, id, node)
            || composites_as_group(self.arena, id, s)
            || self.animates(id, &self.stacking_animated)
    }
    // Whether an animation in effect on `id` is of one of `properties`.
    pub(crate) fn animates(&self, id: NodeId, properties: &[String]) -> bool {
        self.engine.is_some_and(|e| e.animation_activity(id, properties).0)
    }
    // Is the box painted as ONE UNIT, as if it made a context, without making one: a positioned box of `z-index: auto`,
    // a float, an item, an atomic inline.
    fn paints_as_unit(&self, id: NodeId, s: &ComputedValues) -> bool {
        if self.establishes(id, s) {
            return false;
        }
        self.positioned(s) || self.floated(id, s) || self.item(id, s) || (self.inline_level(id, s) && !self.paints_box_inline(id, s))
    }
    // The PHASE a box paints in within its context.
    // (…a `<foreignObject>`, a context of its own — Chrome — in that of the content its `<svg>` owns)
    fn rank(&self, id: NodeId, s: &ComputedValues) -> f64 {
        if self.foreign_svg(id).is_some() {
            return PAINT_INLINE;
        }
        let positioned = self.positioned(s);
        let item = !positioned && self.item(id, s);
        if positioned || item {
            // (`z-index: 0` and `auto` paint in the SAME layer, steps 8 / 9: tree order decides between them)
            if let Some(z) = self.z_index(s) {
                return if z == 0 { PAINT_POSITIONED } else { f64::from(z) };
            }
        }
        if positioned || self.establishes(id, s) {
            PAINT_POSITIONED
        } else if item || self.inline_level(id, s) {
            PAINT_INLINE
        } else if self.floated(id, s) {
            PAINT_FLOAT
        } else {
            PAINT_BLOCK
        }
    }

    // Where a box that makes a context or paints as a unit sits in the one it is in: its phase, then its place in the
    // tree — or, for a plane of a 3D rendering context, its place there; or, for an element in the top layer, over everything
    // the root's context holds, in top-layer order, its `::backdrop` just under it (`key`).
    fn place(&mut self, id: NodeId, s: &ComputedValues) -> [f64; 2] {
        if let Some(i) = self.arena.top_layer_place(id) {
            return [PAINT_TOP_LAYER, (2 * i + 1) as f64];
        }
        match self.sharing_parent(id).filter(|_| self.establishes(id, s)) {
            Some(_) => self.plane(id),
            None => [self.rank(id, s), self.order_of(id)],
        }
    }
    // The box `id` is in, where that shares its 3D rendering context with it.
    fn sharing_parent(&self, id: NodeId) -> Option<NodeId> {
        if !self.arena.transform_laid || self.arena.top_layer_place(id).is_some() {
            return None;
        }
        crate::geometry::boxed_parent(self.arena, id).filter(|&up| crate::geometry::shares_context(self.arena, up))
    }
    // Whether `id` is at the root of a 3D rendering context it shares with what is in it.
    fn heads_scene(&self, id: NodeId) -> bool {
        self.arena.transform_laid && crate::geometry::shares_context(self.arena, id) && self.sharing_parent(id).is_none()
    }
    // The order asked from here on that at `point`, or over the whole viewport: planes that cross are over each other by turns.
    fn seen_at(&mut self, point: Option<[f64; 2]>) {
        if self.point != point {
            self.point = point;
            for k in 0..self.scenes.len() {
                self.rank_scene(k);
            }
        }
    }
    // The place of the plane `id` in its 3D rendering context, for its box: `inside`'s first.
    fn plane(&mut self, id: NodeId) -> [f64; 2] {
        if !self.planes.contains_key(&id) {
            let mut root = id;
            while let Some(up) = self.sharing_parent(root) {
                root = up;
            }
            self.gather_scene(root);
        }
        [PAINT_PLANE, self.planes.get(&id).map_or(0, |plane| plane.parts[0]) as f64]
    }
    // …and for what it holds at `place` in its own painting order: after the planes in it that are before that, where they
    // lie in its plane.
    fn plane_part(&self, id: NodeId, place: [f64; 2]) -> [f64; 2] {
        let part = self.planes.get(&id).map_or(0, |plane| {
            let before = plane.inside.partition_point(|&[phase, order]| [phase, order] < place);
            plane.parts[before.min(plane.parts.len() - 1)]
        });
        [PAINT_PLANE, part as f64]
    }
    // The parts of the 3D rendering context `root` is at the root of, in the painting order: its own, and those of the
    // stacking contexts its boxes share it with.
    fn gather_scene(&mut self, root: NodeId) {
        enum Step {
            Plane(NodeId, Option<M4>),
            Part(NodeId),
        }
        const IDENTITY: M4 = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        let mut scene = Scene { root, first: self.places.len(), sides: Vec::new() };
        let mut stack = vec![Step::Plane(root, crate::geometry::scene_map(self.arena, root))];
        while let Some(step) = stack.pop() {
            let part = scene.first + scene.sides.len();
            let (id, map) = match step {
                Step::Part(id) => {
                    let plane = self.planes.get_mut(&id).expect("a plane's first part is gathered before the others");
                    let side = scene.sides[plane.parts[0] - scene.first].clone();
                    scene.sides.push(side);
                    plane.parts.push(part);
                    continue;
                }
                Step::Plane(id, map) => (id, map),
            };
            scene.sides.push(Plane::new(map.unwrap_or(IDENTITY), laid_out_box(self.arena, id).unwrap_or([0.0; 4])));
            let (inside, more) = if crate::geometry::shares_context(self.arena, id) { self.planes_in(id) } else { (Vec::new(), false) };
            for &(_, c) in inside.iter().rev() {
                if more {
                    stack.push(Step::Part(id));
                }
                stack.push(Step::Plane(c, crate::geometry::scene_step(self.arena, map, id, c)));
            }
            self.planes.insert(id, PlaneParts { parts: vec![part], inside: inside.into_iter().map(|(place, _)| place).collect() });
        }
        self.places.resize(scene.first + scene.sides.len(), 0);
        self.scenes.push(scene);
        self.rank_scene(self.scenes.len() - 1);
    }
    // The planes right in the plane `id`, in its painting order, and whether it holds anything to paint between them.
    fn planes_in(&self, id: NodeId) -> (Vec<([f64; 2], NodeId)>, bool) {
        let style = self.style(id);
        let children = box_children_in(self.arena, id, style.as_deref());
        let held = children.len();
        let mut inside: Vec<([f64; 2], NodeId)> = children
            .into_iter()
            .filter_map(|c| self.style(c).filter(|s| self.establishes(c, s) && self.arena.top_layer_place(c).is_none()).map(|s| ([self.rank(c, &s), self.order_of(c)], c)))
            .collect();
        inside.sort_by(|(a, _), (b, _)| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
        // (…its text and its outline, over the planes behind it)
        let more = inside.len() < held || inside.first().is_some_and(|(place, _)| place[0] < PAINT_OUTLINE);
        (inside, more)
    }
    // The places from the back of the parts of the scene `k`, as it is seen now.
    fn rank_scene(&mut self, k: usize) {
        let Scene { root, first, ref sides } = self.scenes[k];
        // (…the point in the space the scene is in: that of the box around it)
        let point = self.point.map(|[x, y]| match crate::geometry::boxed_parent(self.arena, root) {
            Some(up) => untransformed(self.arena, up, x, y),
            None => Some([x, y]),
        });
        let order = match point {
            Some(None) => (0..sides.len()).collect(),
            Some(Some(p)) => seen_through(sides, p),
            None => back_to_front(sides),
        };
        for (place, part) in order.into_iter().enumerate() {
            self.places[first + part] = place;
        }
    }

    // The levels ABOVE this box, each contributing its phase and its place in the tree: a context or a painting unit
    // the box is inside. A POSITIONED box (or one that makes a context) leaves the units, so a relative child of one
    // dropdown is not lifted over the dropdown declared after it; a box-less parent is no level of any kind. An element
    // in the top layer is in none: it is the root's sibling. A `<foreignObject>` is right inside its `<svg>`, whatever
    // containers it is in there, which are no boxes.
    fn chain(&mut self, id: NodeId) -> Chain {
        if let Some(c) = self.chains.get(&id) {
            return *c;
        }
        let foreign = self.foreign_svg(id);
        let parent = foreign.or_else(|| crate::geometry::boxed_parent(self.arena, id));
        let mut chain = Chain { key: NO_LEVEL, real: NO_LEVEL };
        if let Some(parent) = parent {
            chain = on_deep_stack(|| self.chain(parent));
            if let Some(ps) = self.style(parent).filter(|_| !self.boxless(parent)) {
                // (…the planes of a 3D rendering context each right on its level, one in another too: css-transforms-2 §5.1)
                let shares = self.sharing_parent(id) == Some(parent);
                let plane = shares && self.style(id).is_some_and(|s| self.establishes(id, &s));
                if self.establishes(parent, &ps) {
                    if !plane {
                        chain.key = self.within(chain.key, parent, &ps);
                    } else if self.heads_scene(parent) {
                        let place = self.place(parent, &ps);
                        chain.key = self.level(chain.key, place);
                    }
                    chain.real = chain.key;
                } else if self.paints_as_unit(parent, &ps) {
                    let place = self.place(parent, &ps);
                    chain.key = self.level(chain.key, place);
                }
            }
            if foreign.is_none() && chain.key != chain.real && self.style(id).is_some_and(|s| self.positioned(&s) || self.establishes(id, &s)) {
                chain.key = chain.real;
            }
        }
        self.chains.insert(id, chain);
        chain
    }
    // The key of the level at `place` under `under`.
    fn level(&mut self, under: Key, place: [f64; 2]) -> Key {
        let Level { under: scene, place: part, plane, .. } = self.levels[under];
        let under = match plane.map(|id| self.plane_part(id, place)) {
            Some(own) if own != part => self.push_level(scene, own),
            _ => under,
        };
        self.push_level(under, place)
    }
    fn push_level(&mut self, under: Key, place: [f64; 2]) -> Key {
        self.levels.push(Level { under, depth: self.levels[under].depth + 1, place, plane: None });
        self.levels.len() - 1
    }
    // The key of the box `id` under `under`, which what is in it is under.
    fn within(&mut self, under: Key, id: NodeId, s: &ComputedValues) -> Key {
        let place = self.place(id, s);
        let mut key = self.level(under, place);
        let heads = self.heads_scene(id);
        if heads {
            let place = self.plane(id);
            key = self.level(key, place);
        }
        if heads || place[0] == PAINT_PLANE {
            self.levels[key].plane = Some(id);
        }
        key
    }
    // Where two keys PART: the place each has at the first level they differ in, None for one that ends before it.
    fn parting(&self, a: Key, b: Key) -> [Option<[f64; 2]>; 2] {
        let (mut at, mut last) = ([a, b], [None; 2]);
        while at[0] != at[1] {
            let [la, lb] = at.map(|key| self.levels[key]);
            if la.depth != lb.depth || la.place != lb.place {
                last = [(la.depth >= lb.depth).then_some(la.place), (lb.depth >= la.depth).then_some(lb.place)];
            }
            at = [if la.depth >= lb.depth { la.under } else { at[0] }, if lb.depth >= la.depth { lb.under } else { at[1] }];
        }
        last
    }
    // Where a LAYER sits in the painting order: a box; the content it owns, which paints in the inline phase of
    // whatever the box paints inside — its own context or unit if it is one — just after the box itself; its outline, over
    // that; a table's collapsed borders, over its cells; the blocks an inline box is broken around, among the others; or a backdrop, just under its element in the top layer.
    fn key(&mut self, layer: Layer) -> Key {
        let (id, phase) = match layer {
            Layer::Box(id) => (id, None),
            Layer::Content(id) => (id, Some(PAINT_INLINE)),
            Layer::Text(text) if text_owner(self.arena, text) != text => {
                let under = self.chain(text).key;
                return self.level(under, [PAINT_INLINE, self.text_place(text)]);
            }
            // (…a control's value or a generated box's)
            Layer::Text(id) => (id, Some(PAINT_INLINE)),
            Layer::Outline(id) => (id, Some(PAINT_OUTLINE)),
            Layer::Collapsed(id) => (id, Some(PAINT_COLLAPSED)),
            Layer::BlockRun(id) => (id, Some(PAINT_BLOCK)),
            Layer::Rest(id) => (id, Some(PAINT_INLINE)),
            Layer::Backdrop(id) => return self.arena.top_layer_place(id).map_or(NO_LEVEL, |i| self.level(NO_LEVEL, [PAINT_TOP_LAYER, (2 * i) as f64])),
        };
        let Some(s) = self.style(id) else { return NO_LEVEL };
        let mut key = self.chain(id).key;
        if phase.is_none() || self.establishes(id, &s) || self.paints_as_unit(id, &s) {
            key = self.within(key, id, &s);
        }
        if let Layer::Rest(_) = layer {
            key = self.level(key, [PAINT_INLINE, self.end_of_blocks(id)]);
            // (…under that of one in it, which ends with the same block)
            return self.level(key, [PAINT_INLINE, self.order_of(id)]);
        }
        // (…those of a stacking context, as its own background, under what a negative `z-index` in it is: Chrome and Firefox)
        if matches!(layer, Layer::BlockRun(_)) && self.establishes(id, &s) {
            return key;
        }
        if let Some(phase) = phase {
            // (…a level more than a box in that phase has: over it)
            key = self.level(key, [phase, self.order_of(id)]);
            key = self.level(key, [0.0; 2]);
        }
        key
    }

    // The place in the tree of what comes after the box at `last` in the one at `depth`: past that and, where several boxes end
    // there, past what comes so in those further in.
    fn past(&self, last: usize, depth: f64) -> f64 {
        last as f64 + 0.5 + 0.4 / (depth + 1.0)
    }
    fn depth(&self, id: NodeId) -> f64 {
        std::iter::successors(flat_parent(self.arena, id), |&at| flat_parent(self.arena, at)).count() as f64
    }
    // The place in the tree of a text, which has no box: after the boxes before it in the one it is in — found alone for the few
    // a hit asks for, and with those of all that is beside it for the many a painting does.
    fn text_place(&self, text: NodeId) -> f64 {
        use crate::dom::{BEFORE, CHECKMARK, FIRST_LETTER, MARKER};
        const ALONE: u32 = 8;
        if let Some(&place) = self.tree.text_places.borrow().get(&text) {
            return place;
        }
        let Some((up, node)) = flat_parent(self.arena, text).and_then(|up| Some((up, self.arena.get(up)?))) else { return f64::NAN };
        let depth = self.depth(up);
        let after = |id: NodeId| {
            let boxed = self.tree.place(id).or_else(|| self.tree.place(*crate::geometry::box_children(self.arena, id).last()?))?;
            Some(self.past(self.tree.ends[boxed] - 1, depth))
        };
        let beside = crate::geometry::flat_children(self.arena, node);
        let alone = *self.tree.text_asks.borrow_mut().entry(up).and_modify(|asks| *asks += 1).or_insert(1) <= ALONE;
        if alone {
            let before = beside.iter().position(|&c| c == text).unwrap_or(0);
            if let Some(place) = beside[..before].iter().rev().copied().find_map(after) {
                return place;
            }
        }
        let generated = [FIRST_LETTER, BEFORE, MARKER, CHECKMARK].into_iter().filter_map(|which| node.pseudo_box(which)).find_map(after);
        // (…in a box-less one, where that is)
        let first = generated.or_else(|| self.tree.place(up).map(|at| self.past(at, depth)));
        let first = first.unwrap_or_else(|| on_deep_stack(|| self.text_place(up)));
        if alone {
            return first;
        }
        let (mut place, mut places) = (first, self.tree.text_places.borrow_mut());
        // (…a generated box's is none of them)
        places.insert(text, first);
        for &c in beside {
            places.insert(c, place);
            place = after(c).unwrap_or(place);
        }
        places[&text]
    }

    // The place in the tree of what the inline box `id` is after the last block it is broken around: before the text there, and
    // after all there is in that block.
    fn end_of_blocks(&self, id: NodeId) -> f64 {
        let within = self.subtree(id).unwrap_or_default();
        let (mut k, mut last) = (within.start + 1, None);
        while k < within.end {
            let b = self.tree.preorder[k];
            let Some(s) = self.style(b) else { break };
            if self.paints_box_inline(b, &s) {
                k += 1;
                continue;
            }
            k = self.tree.ends[k];
            if !self.inline_level(b, &s) && !self.floated(b, &s) && !s.get_box().clone_position().is_absolutely_positioned() {
                last = Some((k - 1, self.depth(b) - 0.5));
            }
        }
        last.map_or(within.start as f64, |(last, depth)| self.past(last, depth))
    }
    // Whether a text comes after a box that `el`, which it is drawn with, has in it.
    pub(crate) fn follows_a_box(&self, text: NodeId, el: NodeId) -> bool {
        self.tree.place(el).is_some_and(|at| self.text_place(text) > at as f64 + 1.0)
    }

    // Of two layers, which paints ABOVE: their keys decide, except between a box and what is inside it
    // (`descendant_above`).
    fn above(&self, cand: Layer, kc: Key, best: Layer, kb: Key) -> bool {
        let parting = self.parting(kc, kb);
        // (…two parts of one 3D rendering context by their places there, one inside the other or not)
        if let [Some([PAINT_PLANE, c]), Some([PAINT_PLANE, b])] = parting {
            return self.places[c as usize] > self.places[b as usize];
        }
        if let (Layer::Box(c), Layer::Box(b)) = (cand, best) {
            if self.is_ancestor(b, c) {
                return self.descendant_above(b, [parting[1], parting[0]]) && !self.in_later_column(b, c);
            }
            if self.is_ancestor(c, b) {
                return !self.descendant_above(c, parting) || self.in_later_column(c, b);
            }
        }
        // (…as a text is to a box it is in)
        if let (Layer::Text(text), Layer::Box(b)) = (cand, best) && self.is_ancestor(b, text) {
            return self.descendant_above(b, [parting[1], parting[0]]);
        }
        if let (Layer::Box(c), Layer::Text(text)) = (cand, best) && self.is_ancestor(c, text) {
            return !self.descendant_above(c, parting);
        }
        match parting {
            [Some(c), Some(b)] => c > b,
            [c, b] => c.is_some() || b.is_none(),
        }
    }
    // An element's own box never covers what is inside it, except content pushed behind it with a negative `z-index`,
    // the box being a block that is the context or unit the content belongs to — its background paints first — and a
    // FLOAT or a block inside a non-atomic inline, whose fragments paint over the block-level backgrounds and the floats.
    // (`parting`: where its key and the content's part)
    fn descendant_above(&self, anc: NodeId, parting: [Option<[f64; 2]>; 2]) -> bool {
        let [a, d] = parting.map(|place| place.map(|[phase, _]| phase));
        // (…a phase only where the keys part at one, not at a place in the same)
        let d = d.filter(|&d| a != Some(d));
        let inline_box = self.style(anc).is_some_and(|s| self.paints_box_inline(anc, &s));
        if a.is_none() {
            return !(inline_box && d.is_some_and(|d| d <= PAINT_FLOAT));
        }
        if d.is_some_and(|d| d < 0.0) {
            return false;
        }
        !(d.is_some_and(|d| d <= PAINT_FLOAT) && a == Some(PAINT_INLINE) && inline_box)
    }
    // Whether the box `around`, broken over columns, is drawn at the point in a later column than what `id`, a box in it, has
    // there: over it, as each column is after the one before (Chrome and Firefox).
    fn in_later_column(&self, around: NodeId, id: NodeId) -> bool {
        let Some([x, y]) = self.point.filter(|_| crate::geometry::column_pieces(self.arena, around).is_some()) else { return false };
        let piece = |of: NodeId| {
            let at = pieces_at(self.arena, of, x, y).filter(|&at| !piece_clipped_at(self.arena, of, Some(at), x, y)).last()?;
            crate::geometry::piece_around(self.arena, id, at, around).filter(|_| of == id).or_else(|| crate::geometry::column_pieces(self.arena, around)?.iter().position(|p| *p == at))
        };
        self.drawn_by_column(around, id) && piece(around) > piece(id)
    }
    // Whether the backgrounds of `around` and of `id`, a box in it, are drawn one column after the other: both of blocks in the
    // flow of one stacking context, or of the float or item `around` is. (Not those of a positioned one, which is all under what
    // is in it: Chrome. Firefox draws that by the column too, and CSS says nothing of it.)
    fn drawn_by_column(&self, around: NodeId, id: NodeId) -> bool {
        let plain = |at: NodeId| self.style(at).filter(|s| !self.establishes(at, s) && !self.positioned(s)).map(|s| self.rank(at, &s));
        let mut boxes = std::iter::successors(Some(id), |&at| render_parent(self.arena, at)).take_while(|&at| at != around);
        plain(around).is_some() && boxes.all(|at| plain(at) == Some(PAINT_BLOCK))
    }
    // The painter's `order` of `layers`, the boxes in one broken over columns drawn with the piece of it they are in: each layer
    // with the piece of its box that is drawn there, or None for all of it.
    pub(crate) fn by_column(&self, layers: &[Layer], order: &[usize]) -> Vec<(usize, Option<usize>)> {
        let boxed = |i: usize| if let Layer::Box(id) = layers[i] { Some(id) } else { None };
        let mut out = Vec::with_capacity(order.len());
        let mut rest = order;
        while let [first, after @ ..] = rest {
            rest = after;
            let broken = boxed(*first).and_then(|id| Some((id, crate::geometry::column_pieces(self.arena, id)?)));
            let Some((around, pieces)) = broken else {
                out.push((*first, None));
                continue;
            };
            let inside = after.iter().take_while(|&&i| boxed(i).is_some_and(|id| self.is_ancestor(around, id) && self.drawn_by_column(around, id))).count();
            if inside == 0 {
                out.push((*first, None));
                continue;
            }
            let mut columns = vec![Vec::new(); pieces.len()];
            for &i in &after[..inside] {
                let Some(id) = boxed(i) else { continue };
                let own = crate::geometry::column_pieces(self.arena, id);
                let whole = crate::geometry::placed_box(self.arena, id);
                for (k, at) in own.map_or_else(|| whole.as_slice(), |own| own).iter().enumerate() {
                    let column = crate::geometry::piece_around(self.arena, id, *at, around).unwrap_or(0);
                    columns[column].push((i, own.map(|_| k)));
                }
            }
            for (k, column) in columns.into_iter().enumerate() {
                out.push((*first, Some(k)));
                out.extend(column);
            }
            rest = &after[inside..];
        }
        out
    }
    // (…what is INSIDE a box being what is drawn inside it: an element in the top layer is inside none of its
    // ancestors, a spanner in none short of its multi-column container)
    fn is_ancestor(&self, a: NodeId, b: NodeId) -> bool {
        // (…by their places in the tree where each has one, and nothing is out of its own)
        if self.arena.top_layer.is_empty() && self.arena.column_gaps.is_empty() {
            // (…the root at 0, whatever order the painting gives it)
            if let [Some(a), Some(b)] = [a, b].map(|id| self.tree.place(id)) {
                return a < b && b < self.tree.ends[a];
            }
        }
        let mut p = render_parent(self.arena, b);
        while let Some(at) = p {
            if at == a {
                return true;
            }
            p = render_parent(self.arena, at);
        }
        false
    }

    // The painter's order of `layers`, bottom first.
    pub(crate) fn sort(&mut self, layers: &[Layer]) -> Vec<usize> {
        self.seen_at(None);
        let keys: Vec<Key> = layers.iter().map(|&layer| self.key(layer)).collect();
        let mut idx: Vec<usize> = (0..layers.len()).collect();
        merge_sort(&mut idx, &|&a: &usize, &b: &usize| self.above(layers[b], keys[b], layers[a], keys[a]));
        idx
    }

    // The boxes `keep` takes, but one in what a box skips, in the order they are painted: the root first.
    pub(crate) fn in_paint_order(&mut self, keep: impl Fn(NodeId) -> bool) -> Vec<NodeId> {
        let kept: Vec<NodeId> = self.tree.preorder.iter().zip(&self.tree.skipped).filter(|&(&id, &skipped)| !skipped && keep(id)).map(|(&id, _)| id).collect();
        let (root, rest): (Vec<_>, Vec<_>) = kept.into_iter().partition(|&id| Some(id) == self.arena.layout_root);
        let layers: Vec<Layer> = rest.iter().map(|&id| Layer::Box(id)).collect();
        root.into_iter().chain(self.sort(&layers).into_iter().map(|i| rest[i])).collect()
    }

    // Every element a hit at the viewport point `(x, y)` lands on — laid out, not clipped away there, not
    // `pointer-events: none` or `visibility: hidden`, a box of it around the point — topmost first, a generated box
    // answering as its element; `all` false keeps the topmost alone. The root last, for the canvas it paints: the area
    // the root paints even where its box is shorter (Chrome: `elementFromPoint` below a 50px body is `<html>`).
    pub(crate) fn hit(&mut self, x: f64, y: f64, all: bool) -> Vec<NodeId> {
        self.styling_instances(|p| p.hit_styled(x, y, all))
    }
    // `ask` with the style engine lent to the SVG geometry, for a `<clipPath>`'s content (`with_instance_styles`).
    fn styling_instances<R>(&mut self, ask: impl FnOnce(&mut Self) -> R) -> R {
        match self.engine {
            Some(engine) => crate::svg_geometry::with_instance_styles(engine, || ask(self)),
            None => ask(self),
        }
    }
    // Whether a `clip` or a `clip-path` clips `id` away at the viewport point (`ClippedOff`).
    fn clipped_off(&mut self, id: NodeId, x: f64, y: f64) -> bool {
        self.styling_instances(|p| ClippedOff::at(x, y).from(p.arena, id))
    }
    fn hit_styled(&mut self, x: f64, y: f64, all: bool) -> Vec<NodeId> {
        let Some(root) = self.arena.layout_root else { return Vec::new() };
        self.seen_at(Some([x, y]));
        let [w, h] = self.arena.viewport;
        let in_viewport = x >= 0.0 && y >= 0.0 && x <= w && y <= h;
        // (…an edge of a box as a script reads it on the side of the box it is: its near edges in it, its far ones out)
        let drawn_at = [x, y];
        let [x, y] = drawn_at.map(|v| v + 1.0 / crate::geometry::READ_PARTS);
        // (…the root alone while a view transition has the page's rendering suppressed: CSS View Transitions 1 §6.3, Chrome —
        // but under a modal dialog, which makes the root inert, the dialog as ever: Chrome and Firefox)
        if self.arena.rendering_suppressed(self.arena.cur) && !self.arena.is_inert(root) {
            return if in_viewport { vec![root] } else { Vec::new() };
        }
        // (…every one where a shape may be over the topmost box, in a `<foreignObject>` of its `<svg>`)
        let (topmost, all) = (!all, all || self.arena.foreign_laid);
        let mut found: Vec<(Layer, Key)> = Vec::new();
        let mut clipped = ClippedOff::at(x, y);
        // (…the shapes each `<svg>` draws there)
        let mut shapes: FxHashMap<NodeId, Vec<NodeId>> = FxHashMap::default();
        // (…of an SVG document, its root's)
        let svg_root = self.arena.get(root).is_some_and(crate::svg_geometry::is_viewport).then_some(root);
        // (…and a view transition's tree, over the page: what it shows of it, an element captured and all that is in one, is not
        // hit where it stands: Chrome, and the "skip painting" of css-view-transitions-1)
        let transition = self.arena.get(root).and_then(|n| n.pseudo_box(crate::dom::VIEW_TRANSITION));
        let captured: Vec<std::ops::Range<usize>> = self.arena.shown_in_transition().filter_map(|id| self.subtree(id)).collect();
        let shown_in_it = |k: usize| captured.iter().any(|c| c.contains(&k));
        for of in [self.body(root).or(svg_root), transition].into_iter().flatten() {
            for k in self.subtree(of).unwrap_or_default() {
                let id = self.tree.preorder[k];
                if self.tree.skipped[k] || Some(of) != transition && shown_in_it(k) {
                    continue;
                }
                if let Some(drawn) = self.shapes_at(id, drawn_at, &mut clipped) {
                    shapes.insert(id, drawn);
                    let key = self.key(Layer::Content(id));
                    self.offer(&mut found, Layer::Content(id), key, all);
                }
                if topmost && self.in_anonymous_item(id, x, y) && self.shows_content(id, None, x, y, &mut clipped) {
                    let key = self.key(Layer::Text(id));
                    self.offer(&mut found, Layer::Text(id), key, all);
                }
                if !self.hits(id, topmost, x, y, &mut clipped) {
                    continue;
                }
                let layer = match self.arena.block_runs.get(&id) {
                    Some(runs) if pieces_at(self.arena, id, x, y).all(|piece| runs.contains(&piece)) => Layer::BlockRun(id),
                    Some(_) if line_after_blocks(self.arena, id).is_some_and(|[_, rest]| pieces_at(self.arena, id, x, y).any(|piece| rest.contains(&piece))) => Layer::Rest(id),
                    _ if self.paints_replaced(id) => Layer::Content(id),
                    _ => Layer::Box(id),
                };
                let key = self.key(layer);
                self.offer(&mut found, layer, key, all);
            }
        }
        // (…and the texts there: in a list, which is of boxes — CSSOM View §5, "For each box in the viewport" — only those no node of
        // the page is, a generated box's and a control's value: Chrome and Firefox)
        for text in self.texts_at(x, y, &mut clipped) {
            let shown = |around| self.tree.place(around).is_some_and(|k| !shown_in_it(k));
            if (topmost || text_owner(self.arena, text) == text) && boxed_around(self.arena, text).is_some_and(shown) {
                let key = self.key(Layer::Text(text));
                self.offer(&mut found, Layer::Text(text), key, all);
            }
        }
        // (…and each top layer element's `::backdrop`, answering as its element, where that has a box and is not inert)
        for e in self.backdrops() {
            let shown_there = self.subtree(e).is_some_and(|within| shown_in_it(within.start));
            if in_viewport && !shown_there && !self.arena.is_inert(e) && self.backdrop(e).is_some_and(|b| b.hit && b.at.holds(&b.style, x, y)) {
                let key = self.key(Layer::Backdrop(e));
                self.offer(&mut found, Layer::Backdrop(e), key, all);
            }
        }
        merge_sort(&mut found, &|a: &(Layer, Key), b: &(Layer, Key)| self.above(a.0, a.1, b.0, b.1));
        // (…an `<svg>` where its box is, and before that where its shapes are)
        let mut out: Vec<(NodeId, bool)> = Vec::new();
        for (layer, _) in found {
            let hit = match layer {
                Layer::Content(id) if shapes.contains_key(&id) => (id, true),
                Layer::Text(text) => (hit_by_text(self.arena, text), false),
                _ => (layer.node(), false),
            };
            let hit = (crate::geometry::originating_element(self.arena, hit.0), hit.1);
            // (…once for each box of it, but where one is right over another: Chrome and Firefox)
            if out.last() != Some(&hit) {
                out.push(hit);
            }
        }
        // (…which are the graphics elements under the point, that the layout gives no boxes: each under those after it in the
        // tree, and around the boxes of the `<foreignObject>`s between them — which are not hit where a container of the
        // `<svg>`'s clips them away)
        while let Some(at) = out.iter().position(|&(_, drawn)| drawn) {
            let (svg, _) = out.remove(at);
            let shapes = shapes.remove(&svg).unwrap_or_default();
            let mut at = at;
            if self.arena.foreign_laid {
                let kept = |id: NodeId| self.foreign_object_in(svg, id).is_none_or(|object| shapes.contains(&object));
                at -= out[..at].iter().filter(|&&(id, _)| !kept(id)).count();
                out.retain(|&(id, _)| kept(id));
            }
            for shape in shapes.into_iter().rev() {
                if self.arena.foreign_laid && self.foreign_svg(shape).is_some() {
                    while at > 0 && (out[at - 1].0 == shape || self.is_ancestor(shape, out[at - 1].0)) {
                        at -= 1;
                    }
                } else {
                    out.insert(at, (shape, false));
                }
            }
        }
        let mut out: Vec<NodeId> = out.into_iter().map(|(id, _)| id).collect();
        if topmost {
            out.truncate(1);
        }
        // (…the root under it all, whether it has a box or not: "If the document has a root element, and the last item in
        // sequence is not the root element, append the root element to sequence", and `elementFromPoint`'s "return the
        // root element" where nothing is hit — CSSOM View §5; of an undisplayed root, Firefox. Chrome's elementFromPoint
        // answers null there, and its elementsFromPoint `html`)
        if in_viewport && out.last() != Some(&root) && (all || out.is_empty()) {
            out.push(root);
        }
        out
    }
    // The graphics elements the outer `<svg>` `id` draws at the viewport point `at` (svg_geometry.rs `hit`), in its box or out of
    // it: with the lines, as all replaced content is, and each taking the hit for itself, whatever the `<svg>` is to one (Chrome
    // and Firefox). None where it draws none, but where one may be a `<foreignObject>`, whose boxes ask.
    fn shapes_at(&self, id: NodeId, at: [f64; 2], clipped: &mut ClippedOff) -> Option<Vec<NodeId>> {
        self.arena.get(id).filter(|n| crate::svg_geometry::is_viewport(n))?;
        let shapes = crate::svg_geometry::hit(self.arena, id, at[0], at[1]);
        let [x, y] = clipped.at;
        ((!shapes.is_empty() || self.arena.foreign_laid) && !self.unseen(id) && self.unclipped(id, x, y, clipped)).then_some(shapes)
    }
    // The texts drawn at the viewport point — in their fonts' content boxes, in the box they are in or out of it — that take a hit
    // there for the element each is right in, a `display: contents` one too (Chrome and Firefox): each a text node, or the
    // control or the generated box it is of. But none of a drop-down's option, which is behind what that draws.
    fn texts_at(&self, x: f64, y: f64, clipped: &mut ClippedOff) -> Vec<NodeId> {
        let mut texts = self.arena.with_text(self.prior, |g| self.arena.texts_drawn_at(g, x, y)).unwrap_or_default();
        texts.retain(|&(text, piece)| {
            let of = text_owner(self.arena, text);
            self.shows_content(of, Some(piece), x, y, clipped)
                && !crate::rendered::Skipped::default().node(self.arena, text)
                && !std::iter::successors(Some(of), |&at| render_parent(self.arena, at)).any(|at| self.paints_replaced(at))
        });
        texts.into_iter().map(|(text, _)| text).collect()
    }
    // Whether the content of `id` that is in no box of its own — a `piece` of it, where it is broken over columns — is hit where it
    // is drawn at the viewport point.
    fn shows_content(&self, id: NodeId, piece: Option<[f64; 4]>, x: f64, y: f64, clipped: &mut ClippedOff) -> bool {
        self.style(id).is_some_and(|s| self.takes_hits(id, &s))
            && !self.unseen(id)
            && !clipped_by(self.arena, id, clip_axes(self.arena, id), id, piece, x, y)
            && !piece_clipped_at(self.arena, id, piece, x, y)
            && !clipped.from(self.arena, id)
            && !suppressed_at(self.arena, id, x, y)
    }
    // Whether the viewport point is in an ANONYMOUS ITEM of the flex or grid container `id`, the box round text right in it: over
    // the block backgrounds as any item is, and hit for the container (Chrome and Firefox).
    fn in_anonymous_item(&self, id: NodeId, x: f64, y: f64) -> bool {
        self.in_anonymous_box(id, x, y) && self.style(id).is_some_and(|s| self.display(id, &s).is_item_container())
    }
    // …in an anonymous box right in `id`, of whatever kind.
    fn in_anonymous_box(&self, id: NodeId, x: f64, y: f64) -> bool {
        let Some(boxes) = self.arena.get(id).filter(|n| laid(self.arena, n).is_some()).and_then(|n| n.anon_boxes.as_deref()) else { return false };
        self.arena.point_in(id, x, y).is_some_and(|[px, py]| boxes.iter().any(|&[bx, by, bw, bh]| px >= bx && px < bx + bw && py >= by && py < by + bh))
    }
    // The places in `preorder` of box `id` and what is under it.
    fn subtree(&self, id: NodeId) -> Option<std::ops::Range<usize>> {
        let at = self.tree.place(id)?;
        Some(at..self.tree.ends[at])
    }
    // The elements in the top layer that have a box, whose `::backdrop` is a layer of the page, bottom first — none in contents
    // the page skips, which generate none (CSS Contain 2 §4).
    pub(crate) fn backdrops(&self) -> Vec<NodeId> {
        self.arena.top_layer.iter().copied().filter(|&e| self.has_box(e) && !crate::content_visibility::in_skipped_contents(self.arena, e)).collect()
    }
    // A layer the point hits, with its key: one more of them where `all`, else the topmost so far.
    fn offer(&self, found: &mut Vec<(Layer, Key)>, layer: Layer, key: Key, all: bool) {
        if all {
            found.push((layer, key));
        } else if found.first().is_none_or(|&(best, kb)| self.above(layer, key, best, kb)) {
            *found = vec![(layer, key)];
        }
    }
    // Intersection Observer v2's "compute the visibility" of a target that tracks it: false where its effective
    // transformation matrix (unflattened: any z in it counts) is more than a 2D translation or a proportional upscaling,
    // where it or an element it is drawn through is translucent or filtered (the flat tree's ancestors that have a box,
    // whose opacity and filters it is drawn under), or where anything may be painted over it (`overlapped`).
    pub(crate) fn visible(&mut self, target: NodeId) -> bool {
        if let Some(m) = crate::geometry::unflattened_chain(self.arena, target) {
            let planar = [m[2], m[3], m[6], m[7], m[8], m[9], m[11], m[14]].iter().all(|&v| v == 0.0) && m[10] == 1.0 && m[15] == 1.0;
            if !(planar && m[1] == 0.0 && m[4] == 0.0 && m[0] == m[5] && m[0] >= 1.0) {
                return false;
            }
        }
        let mut at = Some(target);
        while let Some(n) = at.filter(|&n| self.arena.get(n).is_some_and(|d| d.kind == NodeKind::Element)) {
            if self.drawn_through(n).is_some_and(|s| s.get_effects().opacity < 1.0 || !s.get_effects().filter.0.is_empty()) {
                return false;
            }
            at = render_parent(self.arena, n);
        }
        !self.overlapped(target)
    }
    // The style of `n` where it is a box something is drawn through — a box-less one's opacity and filters apply to
    // nothing (Chrome: a target under a `display: contents; opacity: .5` element is visible).
    fn drawn_through(&self, n: NodeId) -> Option<style::servo_arc::Arc<ComputedValues>> {
        self.style(n).filter(|s| !crate::geometry::is_boxless(self.arena, n, s))
    }
    // Whether anything painted over `target` may cover any part of its box — Intersection Observer v2's "cannot
    // guarantee that the target is completely unoccluded", answered conservatively: some box — visible, not drawn wholly
    // transparent, as the clips above it leave it (one under a transform kept whole), neither `target`'s own content nor
    // an ancestor it is drawn on — that overlaps its rendered box and paints above it, or a top layer element's
    // `::backdrop` painted above it with any ink. A box with no ink counts too, as it may (Chrome measures ink); ink outside a box —
    // overflowing text — is not seen. True where it has no box.
    pub(crate) fn overlapped(&mut self, target: NodeId) -> bool {
        let Some([tx, ty, tw, th]) = crate::geometry::rendered_box(self.arena, target) else { return true };
        let Some(at) = self.tree.place(target) else { return true };
        self.seen_at(None);
        let tkey = self.key(Layer::Box(target));
        for k in 0..self.tree.preorder.len() {
            // (…its own subtree — but what is in the top layer in it, rendered as the root's sibling — and the boxes whose
            // subtree it is in)
            let inside = (at..self.tree.ends[at]).contains(&k) && (self.arena.top_layer.is_empty() || self.is_ancestor(target, self.tree.preorder[k]));
            if inside || (k < at && at < self.tree.ends[k]) {
                continue;
            }
            let id = self.tree.preorder[k];
            let Some([x0, y0, x1, y1]) = self.painted_rect(id) else { continue };
            if x0 >= tx + tw || x1 <= tx || y0 >= ty + th || y1 <= ty {
                continue;
            }
            let Some(s) = self.style(id) else { continue };
            if s.get_inherited_box().visibility != style::computed_values::visibility::T::Visible || self.transparent(id) || self.tree.skipped[k] {
                continue;
            }
            let key = self.key(Layer::Box(id));
            if self.above(Layer::Box(id), key, Layer::Box(target), tkey) {
                return true;
            }
        }
        // (…and the `::backdrop` of an element in the top layer above it, where it paints anything over the box — a popover's,
        // transparent, does not)
        self.backdrops().into_iter().any(|e| {
            let key = self.key(Layer::Backdrop(e));
            self.backdrop(e).is_some_and(|b| b.inked && b.at.meets([tx, ty, tw, th])) && self.above(Layer::Backdrop(e), key, Layer::Box(target), tkey)
        })
    }
    // A box's rendered rect as the clips above it leave it, `[x0, y0, x1, y1]` — None where they leave nothing — once
    // per painting, however many targets ask.
    fn painted_rect(&mut self, id: NodeId) -> Option<[f64; 4]> {
        if let Some(&r) = self.painted.get(&id) {
            return r;
        }
        let r = crate::geometry::rendered_box(self.arena, id).filter(|_| !crate::geometry::unshown(self.arena, id)).and_then(|[x, y, w, h]| {
            let [mut x0, mut y0, mut x1, mut y1] = [x, y, x + w, y + h];
            for c in crate::geometry::clip_boxes(self.arena, id, false) {
                if c.m != [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] {
                    continue;
                }
                let [cx, cy, cw, ch] = c.rect;
                [x0, y0, x1, y1] = [x0.max(cx), y0.max(cy), x1.min(cx + cw), y1.min(cy + ch)];
            }
            (x1 > x0 && y1 > y0).then_some([x0, y0, x1, y1])
        });
        self.painted.insert(id, r);
        r
    }
    // …nothing of `id` drawn at all: it, or a box it is drawn through, at opacity 0.
    fn transparent(&self, id: NodeId) -> bool {
        let mut at = Some(id);
        while let Some(n) = at.filter(|&n| self.arena.get(n).is_some_and(|d| d.kind == NodeKind::Element || d.generated_of.is_some())) {
            if self.drawn_through(n).is_some_and(|s| s.get_effects().opacity == 0.0) {
                return true;
            }
            at = render_parent(self.arena, n);
        }
        false
    }
    // The document's BODY: the root's first `<body>` or `<frameset>` child.
    fn body(&self, root: NodeId) -> Option<NodeId> {
        self.arena.get(root)?.children.iter().copied().find(|&c| self.arena.get(c).is_some_and(|n| n.is_html_named("body") || n.is_html_named("frameset")))
    }
    // An element that paints REPLACED content over its box — an image, a canvas, a video, a nested browsing context, a
    // drop-down's face — which appendix E paints with the lines. (A button's or an input's is text, which is not
    // hit-tested.)
    fn paints_replaced(&self, id: NodeId) -> bool {
        self.arena.get(id).is_some_and(|n| match n.rendering_tag() {
            // (…a `multiple` one of a single row too, which HTML §15.5.16 lets be one)
            "select" => self.arena.select_display_size(id) == 1,
            tag => matches!(tag, "img" | "canvas" | "video" | "iframe" | "embed" | "object" | crate::content_images::TAG | crate::view_transitions::TAG)
        })
    }
    // Whether `id` takes no hit for how a transform turns it: what one leaves unshown (geometry.rs `unshown`), but a layer of
    // its own — positioned, or a stacking context — in a `backface-visibility: hidden` box that makes no stacking context:
    // Chrome and Firefox hit that by its own side alone, though Chrome paints none of it.
    fn unseen(&self, id: NodeId) -> bool {
        use crate::geometry::{boxed_parent, collapsed, own_plane, turned_away, unshown};
        if !unshown(self.arena, id) {
            return false;
        }
        // (…whether what is asked about is a layer under `at`, and a plane apart from its)
        let (mut at, mut layer, mut apart) = (id, false, false);
        let mut passed = Vec::new();
        let unseen = loop {
            if let Some(&known) = self.unseen.borrow().get(&(at, layer, apart)) {
                break known;
            }
            passed.push((at, layer, apart));
            let [establishes, positioned] = self.style(at).map_or([false; 2], |s| [self.establishes(at, &s), self.positioned(&s)]);
            if collapsed(self.arena, at) || !apart && (!layer || establishes) && turned_away(self.arena, at) {
                break true;
            }
            // (…but no `<foreignObject>`, nor what is in one: Chrome, and the text)
            layer = (layer || establishes || positioned) && !self.arena.get(at).is_some_and(crate::svg_geometry::is_foreign_object);
            let Some(up) = boxed_parent(self.arena, at) else { break false };
            // (…its own side is not that of the box around it, in whose context it is)
            apart = own_plane(self.arena, at);
            at = up;
        };
        self.unseen.borrow_mut().extend(passed.into_iter().map(|state| (state, unseen)));
        unseen
    }
    // Whether the box of `id` is hit at the viewport point — by a hit that asks for what is `topmost` there, or one that lists all.
    fn hits(&self, id: NodeId, topmost: bool, x: f64, y: f64, clipped: &mut ClippedOff) -> bool {
        // (…first what most boxes of a page fail: to be around the point)
        if !contains_point(self.arena, id, x, y) || self.unseen(id) {
            return false;
        }
        let Some(s) = self.style(id).filter(|s| self.takes_hits(id, s)) else { return false };
        // (…of a table, its cells, its captions and its own box alone: Chrome and Firefox — an anonymous cell hit for the row or
        // the group it is right in, which Firefox lists too and Chrome doesn't)
        let part = matches!(self.display(id, &s).inside(), DisplayInside::TableColumn | DisplayInside::TableColumnGroup | DisplayInside::TableRow | DisplayInside::TableRowGroup | DisplayInside::TableHeaderGroup | DisplayInside::TableFooterGroup);
        (!part || topmost && self.in_anonymous_box(id, x, y)) && !crate::clip_path::rounded_off(self.arena, id, &s, x, y) && self.unclipped(id, x, y, clipped)
    }
    // Whether an element of style `s` takes a hit where it is drawn: one is visible, its `pointer-events` not `none`, and not inert —
    // as if absent to a hit, HTML §6.6.2.
    fn takes_hits(&self, id: NodeId, s: &ComputedValues) -> bool {
        s.get_inherited_ui().pointer_events != style::computed_values::pointer_events::T::None
            && s.get_inherited_box().visibility == Visibility::Visible
            && !self.arena.is_inert(id)
    }
    // Whether nothing around `id` clips it away at the viewport point, nor suppresses it there.
    fn unclipped(&self, id: NodeId, x: f64, y: f64, clipped: &mut ClippedOff) -> bool {
        !clipped_at(self.arena, id, x, y) && !clipped.from(self.arena, id) && !suppressed_at(self.arena, id, x, y)
    }
}
// The element a text is right in — or the control it is the value of, or the generated box it is in, which it is told by.
fn text_owner(arena: &RealmArena, text: NodeId) -> NodeId {
    flat_parent(arena, text).filter(|_| arena.get(text).is_some_and(|n| n.kind == NodeKind::Text)).unwrap_or(text)
}
// …and the element a hit on it is on: that, but for a text in a slot, the host it is a child of (Chrome and Firefox).
fn hit_by_text(arena: &RealmArena, text: NodeId) -> NodeId {
    let parent = arena.parent_of(text).filter(|&p| arena.get(text).is_some_and(|n| n.kind == NodeKind::Text) && arena.get(p).is_some_and(|p| p.kind == NodeKind::Element));
    parent.unwrap_or_else(|| text_owner(arena, text))
}
// The nearest box a text is in, or the one it is the value or the generated text of.
fn boxed_around(arena: &RealmArena, text: NodeId) -> Option<NodeId> {
    if crate::geometry::has_box(arena, text) { Some(text) } else { crate::geometry::boxed_parent(arena, text) }
}

// Is `id`'s box under the viewport point VISUALLY SUPPRESSED (CSS Overflow 4 §5.3) — "treated as content hidden by
// 'overflow: clip'", and so not hit, as in Firefox, where Chrome hits it. It is where it, or a box
// it is in, is one the layout suppressed (`Box::suppressed`), or where the fragment of an inline box under the point is
// on a line after the clamp point — of the container's own flow, through plain blocks alone, not the lines of an
// inline-block or another formatting context of their own — short of a line-clamp container that has one (an inner
// container's flow being the outer's too) and of an out-of-flow box, which is no flow's. A box of an earlier line or
// block keeps its hit however far below the clamp point it reaches.
fn suppressed_at(arena: &RealmArena, id: NodeId, x: f64, y: f64) -> bool {
    let Some(node) = arena.get(id) else { return false };
    // (…the fragment's middle in layout coordinates, unscrolled, as the clamp point is: its glyphs' box starts above its
    // line where they are taller than that)
    let fragment_middle = || -> Option<f64> {
        let frags = crate::geometry::line_frags(arena, node)?;
        let [px, py] = untransformed(arena, id, x, y)?;
        let [sx, sy] = crate::geometry::scroll_shift(arena, id);
        let (px, py) = (px + sx, py + sy);
        frags.iter().find(|&&[fx, fy, fw, fh]| px >= fx && px < fx + fw && py >= fy && py < fy + fh).map(|f| f[1] + f[3] / 2.0)
    };
    let plain_block = |at: NodeId| {
        let d = arena.get(at).zip(box_style(arena, at)).map(|(n, s)| s.get_box().walk_display(n.rendering_tag()));
        d.is_some_and(|d| matches!(d.outside(), DisplayOutside::Block) && matches!(d.inside(), DisplayInside::Flow))
    };
    // (…through plain blocks alone from `id` up to the container `p`, asked only where there is one)
    let in_flow = |p: NodeId| {
        let mut at = box_parent(arena, id);
        while let Some(b) = at.filter(|&b| b != p) {
            if !plain_block(b) {
                return false;
            }
            at = box_parent(arena, b);
        }
        true
    };
    let mut flagged = false;
    let mut at = id;
    loop {
        let b = arena.get(at).and_then(|n| laid(arena, n));
        if b.is_some_and(|b| b.out_of_flow != 0) {
            return false;
        }
        flagged |= b.is_some_and(|b| b.suppressed);
        let Some(p) = box_parent(arena, at) else { return false };
        if let Some(clamp) = arena.get(p).and_then(|n| laid(arena, n)).and_then(|b| b.clamp_point) {
            if flagged {
                return true;
            }
            let line = crate::geometry::placed_box(arena, p).map(|b| b[1] + clamp);
            if line.zip(fragment_middle()).is_some_and(|(line, middle)| middle >= line) && in_flow(p) {
                return true;
            }
        }
        at = p;
    }
}

// A stable MERGE SORT by `before(a, b)` — whether `a` goes before `b` — which a sort of the painting order needs: that
// order is not transitive in every shape (`Painting::above`), and the standard library's sorts may panic on a
// comparison that is not a total order. Where there is a cycle the order is the merges', deterministically.
fn merge_sort<T: Clone>(items: &mut [T], before: &dyn Fn(&T, &T) -> bool) {
    if items.len() < 2 {
        return;
    }
    let mid = items.len() / 2;
    merge_sort(&mut items[..mid], before);
    merge_sort(&mut items[mid..], before);
    // (…two halves in order as they are: layers come in tree order, which most paint in)
    if !before(&items[mid], &items[mid - 1]) {
        return;
    }
    let (left, right) = (items[..mid].to_vec(), items[mid..].to_vec());
    let (mut i, mut j) = (0, 0);
    for slot in items.iter_mut() {
        // (…the right one first only where it goes BEFORE the left: stable)
        if j < right.len() && (i == left.len() || before(&right[j], &left[i])) {
            *slot = right[j].clone();
            j += 1;
        } else {
            *slot = left[i].clone();
            i += 1;
        }
    }
}

// The point `(x, y)` carried back through `id`'s transform chain onto the plane its box was laid out in — None where the
// chain is degenerate, or the point's preimage lies on or BEHIND the projection plane (a `perspective(200px)
// translateZ(250px)` box has negative `w` everywhere, and a browser hits it nowhere).
pub(crate) fn untransformed(arena: &RealmArena, id: NodeId, x: f64, y: f64) -> Option<[f64; 2]> {
    let Some(m) = transform_chain(arena, id) else { return Some([x, y]) };
    let inverse = invert_homography(&m)?;
    // (…in single precision, as a browser's transforms are: a box scaled by .2 ends where 10 / .2 does, not a hair after)
    let [px, py] = apply_homography(&inverse, x, y)?.map(|v| f64::from(v as f32));
    (m[3] * px + m[7] * py + m[15] > 0.0).then_some([px, py])
}
fn invert_homography(m: &M4) -> Option<[f64; 9]> {
    let [a, b, c, d, e, f, g, i, j] = [m[0], m[1], m[3], m[4], m[5], m[7], m[12], m[13], m[15]];
    let (aa, bb, cc) = (e * j - f * i, -(b * j - c * i), b * f - c * e);
    let det = a * aa + d * bb + g * cc;
    if det == 0.0 {
        return None;
    }
    Some([
        aa / det, bb / det, cc / det,
        -(d * j - f * g) / det, (a * j - c * g) / det, -(a * f - c * d) / det,
        (d * i - e * g) / det, -(a * i - b * g) / det, (a * e - b * d) / det,
    ])
}
fn apply_homography(h: &[f64; 9], x: f64, y: f64) -> Option<[f64; 2]> {
    let w = h[2] * x + h[5] * y + h[8];
    (w != 0.0).then(|| [(h[0] * x + h[3] * y + h[6]) / w, (h[1] * x + h[4] * y + h[7]) / w])
}

// Is the viewport point inside what `id` paints — its box, or a FRAGMENTED inline's pieces (not their union, which
// would cover the end of one line and the start of the next)? Half-open, as a browser hit-tests: the near edges belong
// to the box, the far ones to whatever is behind it (Chrome: (99.9, 25) is in a 100x50 box at the origin, (100, 25) not).
fn contains_point(arena: &RealmArena, id: NodeId, x: f64, y: f64) -> bool {
    pieces_at(arena, id, x, y).next().is_some()
}
// …the pieces it is inside, where the layout put them.
fn pieces_at(arena: &RealmArena, id: NodeId, x: f64, y: f64) -> impl Iterator<Item = [f64; 4]> + '_ {
    let point = untransformed(arena, id, x, y);
    let covers = move |[bx, by, bw, bh]: [f64; 4]| point.is_some_and(|[px, py]| px >= bx && px < bx + bw && py >= by && py < by + bh);
    let frags = point.and_then(|_| arena.get(id)).and_then(|node| laid_frags(arena, node));
    let shift = frags.map_or([0.0; 2], |_| crate::geometry::scroll_shift(arena, id));
    let broken = frags.into_iter().flatten().copied().filter(move |&[fx, fy, fw, fh]| covers([fx - shift[0], fy - shift[1], fw, fh]));
    let whole = if frags.is_none() { laid_out_box(arena, id).filter(|&rect| covers(rect)) } else { None };
    broken.chain(whole.and_then(|_| crate::geometry::placed_box(arena, id)))
}

// The pieces of an inline box broken around blocks up to the last of those, and the ones after it: none of a box that is broken
// over columns too.
pub(crate) fn line_after_blocks(arena: &RealmArena, id: NodeId) -> Option<[&[[f64; 4]]; 2]> {
    let last = arena.block_runs.get(&id).filter(|_| arena.column_gaps.is_empty())?.last()?;
    let frags = laid_frags(arena, arena.get(id)?)?;
    let (before, rest) = frags.split_at(frags.iter().rposition(|frag| frag == last)? + 1);
    (!rest.is_empty()).then_some([before, rest])
}

// Is the viewport point CLIPPED AWAY from `id` by a box whose overflow clips it: one in `id`'s containing-block chain —
// its parent box for a box in flow, the box it was placed against for an out-of-flow one, which escapes every clip in
// between (a `fixed` one placed against the viewport escapes them all) — that does not reach the point in an axis it
// clips, at its padding edge?
fn clipped_at(arena: &RealmArena, id: NodeId, x: f64, y: f64) -> bool {
    // (…of one in several that overlap, each piece by what clips its column)
    if arena.column_gaps.is_empty() { piece_clipped_at(arena, id, None, x, y) } else { pieces_at(arena, id, x, y).all(|at| piece_clipped_at(arena, id, Some(at), x, y)) }
}
fn piece_clipped_at(arena: &RealmArena, id: NodeId, piece: Option<[f64; 4]>, x: f64, y: f64) -> bool {
    let mut away = false;
    clipping_ancestors(arena, id, |by, clip| {
        away = clipped_by(arena, by, clip, id, piece, x, y);
        !away
    });
    away
}
// …by the box `by`, in the axes `clip` it clips what is in it.
fn clipped_by(arena: &RealmArena, by: NodeId, clip: u8, id: NodeId, piece: Option<[f64; 4]>, x: f64, y: f64) -> bool {
    use crate::layout::{CLIP_X, CLIP_Y};
    if clip == 0 {
        return false;
    }
    let Some([px, py]) = untransformed(arena, by, x, y) else { return true };
    if let Some(pieces) = crate::clip_path::clip_pieces(arena, by, id, piece) {
        return !pieces.holds([px, py]);
    }
    let Some(border) = laid_out_box(arena, by) else { return false };
    let [left, top, w, h] = crate::geometry::clip_edge(arena, by, border);
    (clip & CLIP_X != 0 && (px < left || px >= left + w))
        || (clip & CLIP_Y != 0 && (py < top || py >= top + h))
        || (clip == CLIP_X | CLIP_Y && crate::clip_path::clips_corner(arena, by, x, y))
}
// Is `id`'s rendered box CLIPPED AWAY whole — outside the padding box of a box that clips it (in its containing-block
// chain, as `clipped_at` reads it), in an axis that box clips? What `click_point` asks before it asks of a point.
pub(crate) fn clipped_away(arena: &RealmArena, id: NodeId) -> bool {
    use crate::layout::{CLIP_X, CLIP_Y};
    let Some([ex, ey, ew, eh]) = crate::geometry::rendered_box(arena, id) else { return false };
    let mut away = false;
    clipping_ancestors(arena, id, |at, clip| {
        if clip != 0 {
            let Some([px, py, pw, ph]) = clip_rect(arena, at) else { return false };
            away = (clip & CLIP_X != 0 && (ex + ew <= px || ex >= px + pw)) || (clip & CLIP_Y != 0 && (ey + eh <= py || ey >= py + ph));
        }
        !away
    });
    away
}
// The next box up the containing-block chain of `id`.
pub(crate) fn clipping_parent(arena: &RealmArena, id: NodeId) -> Option<NodeId> {
    let node = arena.get(id)?;
    match laid(arena, node) {
        Some(b) if b.out_of_flow != 0 => node.containing_block,
        _ => crate::geometry::spanned_columns(arena, id).or_else(|| box_parent(arena, id)),
    }
}
// The boxes `id`'s containing-block chain passes up through, nearest first — an out-of-flow box's containing block, a
// spanner's multi-column container, any other's box parent — each told to `visit` with the axes it CLIPS it in (`CLIP_X` / `CLIP_Y`, or 0: an inline box,
// which `overflow` does not apply to, and a fieldset's rendered legend by its own fieldset, whose `overflow` is its
// anonymous content box's, HTML §15.3.12): `visit` answers whether to go on.
pub(crate) fn clipping_ancestors(arena: &RealmArena, id: NodeId, mut visit: impl FnMut(NodeId, u8) -> bool) {
    let mut at = id;
    loop {
        let Some(next) = clipping_parent(arena, at) else { return };
        let legend = arena.get(at).and_then(|n| laid(arena, n)).is_some_and(|b| b.legend);
        let clip = if legend { 0 } else { clip_axes(arena, next) };
        if !visit(next, clip) {
            return;
        }
        at = next;
    }
}
// …the axes `id`'s box clips its content in.
pub(crate) fn clip_axes(arena: &RealmArena, id: NodeId) -> u8 {
    arena.get(id).and_then(|n| laid(arena, n)).map_or(0, |b| b.clip & (crate::layout::CLIP_X | crate::layout::CLIP_Y))
}
// …and the box a clipping one clips to (`clip_edge`), in viewport coordinates (transformed).
pub(crate) fn clip_rect(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    clip_rect_grown(arena, id, |edge| edge)
}
// …that box made another by `grow` before its transforms.
pub(crate) fn clip_rect_grown(arena: &RealmArena, id: NodeId, grow: impl FnOnce([f64; 4]) -> [f64; 4]) -> Option<[f64; 4]> {
    let edge = grow(crate::geometry::clip_edge(arena, id, laid_out_box(arena, id)?));
    Some(match transform_chain(arena, id) {
        Some(m) => crate::geometry::transformed_rect(&m, edge),
        None => edge,
    })
}

// The nearest flat-tree ancestor that holds a box of the current layout — an inline box's fragments included where
// `box_parent_or_inline` asks.
pub(crate) fn box_parent_or_inline(arena: &RealmArena, id: NodeId) -> Option<NodeId> {
    let mut p = flat_parent(arena, id);
    while let Some(at) = p {
        let n = arena.get(at)?;
        if n.kind != NodeKind::Element {
            return None;
        }
        if laid(arena, n).is_some() || laid_frags(arena, n).is_some() {
            return Some(at);
        }
        p = flat_parent(arena, at);
    }
    None
}
// The nearest flat-tree ancestor that holds a box of the current layout.
pub(crate) fn box_parent(arena: &RealmArena, id: NodeId) -> Option<NodeId> {
    let mut p = flat_parent(arena, id);
    while let Some(at) = p {
        let n = arena.get(at)?;
        if n.kind != NodeKind::Element {
            return None;
        }
        if laid(arena, n).is_some() {
            return Some(at);
        }
        p = flat_parent(arena, at);
    }
    None
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "hitTest", hit_test_op);
    crate::dom::register(scope, ns, "elementsFromPoint", elements_from_point_op);
    crate::dom::register(scope, ns, "pointerTarget", pointer_target_op);
    crate::dom::register(scope, ns, "clickRefusal", click_refusal_op);
    crate::dom::register(scope, ns, "clickObstructor", click_obstructor_op);
    crate::dom::register(scope, ns, "obscured", obscured_op);
}

// One painting question asked with the realm's arena and its style engine's animations at the event loop's clock.
pub(crate) fn painting<R>(scope: &mut v8::PinScope<'_, '_>, ask: impl Fn(&mut Painting<'_>) -> R) -> Option<R> {
    let cid = crate::dom::realm_id(scope);
    painting_in(scope, cid, ask)
}
// …of realm `cid`, whichever realm's op asks.
pub(crate) fn painting_in<R>(scope: &mut v8::PinScope<'_, '_>, cid: i32, ask: impl Fn(&mut Painting<'_>) -> R) -> Option<R> {
    crate::font_resolve::with_style_faces(scope, cid, |scope| {
        let d = crate::dom::dom(scope);
        let now = d.arena.timeline_time(cid);
        let arena = d.arena.enter_known(cid)?;
        let engine = d.styles.get_mut(&cid);
        let engine = engine.map(|engine| {
            engine.timeline_to(arena, now);
            &*engine
        });
        let prior = d.walk_reuse.get(&cid).and_then(|r| r.last());
        Some(on_deep_stack(|| ask(&mut Painting { prior, ..Painting::new(arena, engine) })))
    })
}

// __dom.hitTest(x, y) -> the topmost element a hit at the viewport point lands on (`Painting::hit`), or null — of an image
// with a map, the area of it there (image_map.rs).
fn hit_test_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let [x, y] = [0, 1].map(|k| args.get(k).number_value(scope).unwrap_or(f64::NAN));
    let cid = crate::dom::realm_id(scope);
    let hit = topmost(scope, cid, x, y).map(|hit| crate::image_map::pointed(crate::dom::realm(scope, cid), hit, x, y));
    rv.set(crate::dom::node_value(scope, hit));
}
// The topmost element a hit at the point of realm `cid`'s viewport lands on (`Painting::hit`), none for none: the last one asked
// for, where nothing a hit test sees has moved since. A user's click asks for one place over and over — what is over its
// target, what it lands on, where its press and its release are.
pub(crate) fn topmost(scope: &mut v8::PinScope<'_, '_>, cid: i32, x: f64, y: f64) -> Option<NodeId> {
    let now = crate::dom::dom(scope).arena.timeline_time(cid);
    let seen = Seen::of(crate::dom::realm(scope, cid), now, [x, y]);
    if let Some((_, hit)) = crate::dom::realm(scope, cid).last_hit.as_ref().filter(|(at, _)| seen.as_ref() == Some(at)) {
        return *hit;
    }
    let hit = painting_in(scope, cid, |p| p.hit(x, y, false).first().copied()).flatten();
    crate::dom::realm(scope, cid).last_hit = seen.map(|seen| (seen, hit));
    hit
}
// The document as it was laid out last, where it is still so (walk_ops.rs `layout_state`): none before it is laid out, nor in a
// view transition, whose phases move none of it.
fn laid_out_as(arena: &RealmArena) -> Option<[u32; 3]> {
    arena.laid_out_at.filter(|&at| at == crate::walk_ops::layout_state(arena) && arena.view_transition.is_none())
}
// What a hit test sees, and the point it is asked at: the layout of the document as it is, with the styles that show in one
// (style.rs `layout_relevant_change`) and its top layer (dom.rs `set_state`), its scroll offsets and its animations at a time.
#[derive(PartialEq)]
pub(crate) struct Seen {
    point: [f64; 2],
    layout: [u32; 3],
    passes: u32,
    scroll: u32,
    now: f64,
}
impl Seen {
    fn of(arena: &RealmArena, now: f64, point: [f64; 2]) -> Option<Self> {
        let layout = laid_out_as(arena)?;
        let scroll = arena.generations.get(crate::dom::GEN_SCROLL);
        Some(Seen { point, layout, passes: arena.layout_counts.passes, scroll, now })
    }
}
// Whether the viewport point is inside realm `cid`'s viewport: CSSOM View's point members answer nothing outside it,
// however far a box reaches past it (Chrome: null at x = 900 over a 2000px-wide box in an 800px window) — nor anywhere in a
// frame that is not rendered (Chrome and Firefox).
pub(crate) fn inside_viewport(scope: &mut v8::PinScope<'_, '_>, cid: i32, x: f64, y: f64) -> bool {
    let [w, h] = crate::viewport::of(scope, cid);
    !crate::dom::realm(scope, cid).window_viewport.unrendered() && x >= 0.0 && y >= 0.0 && x < w && y < h
}
// __dom.elementsFromPoint(scope, x, y, all) -> CSSOM View's `elementsFromPoint` of a document or a shadow root, as
// `nodes_value` answers: the elements painted at the viewport point, topmost first (only the topmost unless `all`), each
// RETARGETED against the scope (DOM "retarget") — an element in a shadow tree the scope cannot see answers as its host,
// which is what Chrome reports for a click landing inside a web component — and once where it is so again and again.
fn elements_from_point_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let root = crate::node_handle::nid_of(scope, args.get(0));
    let [x, y] = [1, 2].map(|k| args.get(k).number_value(scope).unwrap_or(f64::NAN));
    let all = args.get(3).is_true();
    let cid = crate::dom::realm_id(scope);
    let mut out: Vec<NodeId> = Vec::new();
    if let Some(root) = root.filter(|_| inside_viewport(scope, cid, x, y)) {
        let hits = painting(scope, |p| p.hit(x, y, all)).unwrap_or_default();
        let arena = crate::dom::realm(scope, cid);
        for hit in hits {
            let el = crate::event_path::retarget_node(arena, hit, root);
            if out.last() != Some(&el) || Some(el) == arena.layout_root {
                out.push(el);
            }
        }
    }
    rv.set(crate::dom::nodes_value(scope, cid, &out));
}

// __dom.pointerTarget(nid, x, y) -> what the driver's pointer aimed at the element `nid` at the viewport point lands on —
// the event's real target, as WebDriver's element click's is — where that is inside it in the flat tree (a closed
// details' summary, a button's icon, a node in its shadow tree), or the element has no size or is clipped away there; the
// element itself otherwise. (…on the area of an image map there, where that is an image with one: image_map.rs)
fn pointer_target_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(target) = crate::dom::nid_arg(scope, &args, 0) else { return rv.set_null() };
    let [x, y] = [1, 2].map(|k| args.get(k).number_value(scope).unwrap_or(f64::NAN));
    let cid = crate::dom::realm_id(scope);
    let Some(hit) = topmost(scope, cid, x, y) else { return rv.set(crate::dom::node_value(scope, Some(target))) };
    let at = painting(scope, |p| {
        let inside = crate::geometry::flat_inclusive_ancestor(p.arena, target, hit);
        // (…an option is picked in its `<select>`'s picker, which is in no box of the page's but for a customizable one's)
        let in_page = !p.arena.get(target).is_some_and(|n| n.is_html_named("option")) || p.arena.picker_option(target).is_some();
        let sizeless = |p: &Painting<'_>| crate::geometry::rendered_box(p.arena, target).is_some_and(|[_, _, w, h]| w <= 0.0 || h <= 0.0);
        (inside || (in_page && (sizeless(p) || clipped_away(p.arena, target) || p.clipped_off(target, x, y)))).then_some(hit)
    });
    let at = crate::image_map::pointed(crate::dom::realm(scope, cid), at.flatten().unwrap_or(target), x, y);
    rv.set(crate::dom::node_value(scope, Some(at)));
}
// __dom.clickRefusal(nid, x, y, sized, clipped) -> why an element click aimed at the element at the viewport point is
// refused ("element not interactable"), or undefined where it is not: it is in a box hidden for where its anchor is
// (`position-visibility`), it is SKIPPED (`rendered::Skipped`), its own
// `visibility` hides it, the part of its box in view (`sized`) has no area, the boxes around it clip all of it
// (`clipped`), or a `clip` or a `clip-path` clips it away there (`ClippedOff`). (…an
// `<option>` is picked in its `<select>`'s picker and an `<area>` in its image, neither by a box of its own — but an option
// of an open customizable select's)
fn click_refusal_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(target) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let [x, y] = [1, 2].map(|k| args.get(k).number_value(scope).unwrap_or(f64::NAN));
    let [sized, clipped] = [3, 4].map(|k| args.get(k).is_true());
    let refusal = painting(scope, |p| {
        let boxless = p.arena.get(target).is_some_and(|n| ["option", "optgroup", "area"].iter().any(|tag| n.is_html_named(tag))) && p.arena.picker_option(target).is_none();
        match () {
            () if boxless => None,
            () if std::iter::successors(Some(target), |&n| crate::geometry::flat_parent(p.arena, n)).any(|n| p.arena.hides(n)) => Some("is hidden by its `position-visibility`, or as a ruby annotation"),
            () if crate::rendered::Skipped::default().node(p.arena, target) => Some("is in contents that are skipped"),
            () if crate::style::primary_style(p.arena, target).is_some_and(|s| s.get_inherited_box().visibility != Visibility::Visible) => Some("is not visible"),
            () if clipped || p.clipped_off(target, x, y) => Some("is clipped from view"),
            () if !sized => Some("has no size in view"),
            () => None,
        }
    });
    if let Some(why) = refusal.flatten().and_then(|why| v8::String::new(scope, why)) {
        rv.set(why.into());
    }
}

// __dom.clickObstructor(nid, x, y, rect) -> what receives a real pointer click aimed at the element `nid` at the
// viewport point instead of it, or null for none (WebDriver's element click intercepted): where the element is inert,
// what the point hits — or its parent, the hit test passing over it — as Chrome refuses a click on one (a modal dialog's
// backdrop, an ancestor); else what the point hits where that is unrelated to it in the FLAT tree (neither an ancestor
// nor a descendant — a button's icon receives the button's click; a slotted light node is painted inside the shadow
// wrapper its node-tree parents skip) and an overlay: its box covers the element's `rect` (`[x, y, w, h]`) and at least
// 80% of the realm's viewport (viewport.rs). Deliberately MUCH narrower than Chrome: the shape of a modal backdrop mid-exit
// animation or a full-page overlay, where Chrome refuses the click and Capybara retries until it is gone. Anything
// smaller is ignored because the coarse layout produces spurious overlaps Chrome's geometry doesn't have — a
// neighbouring button's icon straying over the target's centre, a toggle switch's slider fully covering its
// intentionally tiny hidden checkbox — and the strict WebDriver check turned each into a failure of a click a real
// browser performs fine (measured on Discourse: 131 false interceptions, 105 of them one cloak). …and while a view transition
// has the page's rendering suppressed or its tree over the page, the root, which is what is hit of either.
fn click_obstructor_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(target) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let [x, y] = [1, 2].map(|k| args.get(k).number_value(scope).unwrap_or(f64::NAN));
    let Some(&[tx, ty, tw, th]) = crate::dom::f64_arg(args.get(3)).first_chunk::<4>() else { return };
    let [vw, vh] = crate::viewport::here(scope);
    let cid = crate::dom::realm_id(scope);
    let hit = topmost(scope, cid, x, y);
    let arena = crate::dom::realm(scope, cid);
    let other = if arena.is_inert(target) {
        hit.or_else(|| arena.parent_of(target).or_else(|| arena.get(target)?.host))
    } else {
        hit.filter(|&other| {
            if other != target && Some(other) == arena.layout_root && arena.covered_by_transition() {
                return true;
            }
            if other == target
                || crate::geometry::flat_inclusive_ancestor(arena, target, other)
                || crate::geometry::flat_inclusive_ancestor(arena, other, target)
            {
                return false;
            }
            let [ox, oy, ow, oh] = crate::geometry::rendered_box(arena, other).unwrap_or([0.0; 4]);
            let covers = ox <= tx && oy <= ty && ox + ow >= tx + tw && oy + oh >= ty + th;
            let ix = ((ox + ow).min(vw) - ox.max(0.0)).max(0.0);
            let iy = ((oy + oh).min(vh) - oy.max(0.0)).max(0.0);
            covers && ix * iy >= 0.8 * vw * vh
        })
    };
    rv.set(crate::dom::node_value(scope, other));
}

// Where in realm `cid`'s viewport a click aimed at element `id` lands ON it — on it or a flat-tree descendant of it: the
// centre of its rendered box, or (`from`) that far from its content box's corner (a frame's, at the point in its document's
// viewport a click there landed) — or None where it is OBSCURED there (CSSOM / Selenium's click-point occlusion): it is
// not rendered (`visibility` included), has no box, a box that clips it clips it away whole, the point is outside the
// viewport (no element is there at all: a half-scrolled-off element's centre), or what the point hits is another's.
fn click_point(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, from: Option<[f64; 2]>) -> Option<[f64; 2]> {
    crate::walk_ops::lay_out_around(scope, cid, id).ok()?;
    crate::rendered::with_engine_in(scope, cid, |engine, arena, now| crate::rendered::rendered(engine, arena, id, false, true, None, now)).filter(|&r| r)?;
    let arena = crate::dom::realm(scope, cid);
    let laid = crate::geometry::laid_out_box(arena, id)?;
    if clipped_away(arena, id) {
        return None;
    }
    let [bx, by, bw, bh] = crate::geometry::rendered_box(arena, id)?;
    let [x, y] = match from {
        None => [bx + bw / 2.0, by + bh / 2.0],
        // (…a frame's document's viewport is its content box: the point past its border and padding)
        Some([dx, dy]) => {
            let [vx, vy, ..] = crate::geometry::frame_viewport(arena, id).unwrap_or(laid);
            let zoom = crate::geometry::zoom_of(arena, id);
            [bx + (vx - laid[0]) + dx * zoom, by + (vy - laid[1]) + dy * zoom]
        }
    };
    let [vw, vh] = crate::viewport::of(scope, cid);
    if x < 0.0 || y < 0.0 || x > vw || y > vh {
        return None;
    }
    let hit = topmost(scope, cid, x, y)?;
    crate::geometry::flat_inclusive_ancestor(crate::dom::realm(scope, cid), id, hit).then_some([x, y])
}
// __dom.obscured(nid) -> whether a click at the element's centre would NOT land on it or a descendant (`click_point`) —
// nor, in a frame's document, on the frame where it lands in the document that holds it, and so on out through every one
// (Selenium's `frame_obscured_at?`): a frame document lays itself out in its OWN realm, its own sheets and its own
// generations, so the geometry across its boundary is composed document by document, whatever their origins — a
// cross-origin frame is sized, clipped and occluded by its container though script can't reach across.
fn obscured_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let mut cid = crate::dom::realm_id(scope);
    let mut aimed = crate::dom::nid_arg(scope, &args, 0);
    let mut from = None;
    while let Some(id) = aimed {
        let Some(at) = click_point(scope, cid, id, from) else { return rv.set_bool(true) };
        from = Some(at);
        let arena = &crate::dom::dom(scope).arena;
        aimed = arena.live_container(cid);
        cid = aimed.and_then(|c| arena.get(c)).map_or(cid, |n| n.realm);
    }
    rv.set_bool(from.is_none());
}

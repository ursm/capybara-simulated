// What `clip` and `clip-path` (CSS Masking 1) leave of a box: an element is no target of a pointer, nor of
// `elementFromPoint`, at a point outside its clipping region (§5: "pointer events must not be dispatched on the clipped
// regions"), and neither is anything of its subtree — out-of-flow boxes included, whatever box they are placed against:
// it is the element's group that is clipped, where an `overflow` clips the boxes it contains (`hit_test::clipped_at`).
// And the same region as rings, which a screenshot clips what the element and its group paint to (paint.rs `clipped`),
// so what is painted of a box is where a point finds it.

use std::cell::RefCell;

use rustc_hash::FxHashMap;

use crate::canvas::Region;
use crate::canvas_path::Ring;
use crate::deep_stack::on_deep_stack;
use crate::dom::{NodeId, RealmArena};
use crate::geometry::{box_style, declared_edges, is_boxless, laid, laid_frags, laid_out_box, render_parent, Frame};
use crate::intersection::intersect;
use crate::layout::{CLIP_X, CLIP_Y};
use crate::paint::edges::{sliced, ClipPieces};
use crate::sprites::AskedFor;
use crate::svg_geometry::{external_reference, own_resource, with_external, Affine, Kind, Outline, Shape, Within, IDENTITY};
use style::properties::ComputedValues;
use style::values::computed::basic_shape::{BasicShape, ClipPath, ShapeCommand, ShapeRadius};
use style::values::computed::url::ComputedUrl;
use style::values::computed::{Appearance, BorderCornerRadius, Length, LengthPercentage, Position};
use style::values::generics::basic_shape::{self as generic, FillRule, ShapeBox, ShapeGeometryBox as Reference};
use style::values::generics::position::PositionOrAuto;
use style::values::generics::ClipRectOrAuto;
use style::Zero;

// A box a `clip-path` is laid out in — `[x, y, w, h]` — and its corners' radii, from the top left clockwise.
pub(crate) type ReferenceBox = ([f64; 4], [[f64; 2]; 4]);

// Whether a point of the viewport is clipped away from a box, each box's answer kept for as long as the question is of
// the one point.
pub(crate) struct ClippedOff {
    pub(crate) at: [f64; 2],
    boxes: FxHashMap<NodeId, bool>,
}
impl ClippedOff {
    pub(crate) fn at(x: f64, y: f64) -> ClippedOff {
        ClippedOff { at: [x, y], boxes: FxHashMap::default() }
    }
    // …by its own `clip` or `clip-path`, or an ancestor's. (A top layer element is rendered as the root's sibling: none of
    // its ancestors' clips it.)
    pub(crate) fn from(&mut self, arena: &RealmArena, id: NodeId) -> bool {
        if let Some(&off) = self.boxes.get(&id) {
            return off;
        }
        let off = clips_away(arena, id, self.at) || render_parent(arena, id).is_some_and(|p| on_deep_stack(|| self.from(arena, p)));
        self.boxes.insert(id, off);
        off
    }
}
// What clips what `id` paints: each region its own `clip` and `clip-path` and its groups' leave (`painted_region`), outermost
// first, with the element whose box it is laid out with — the clip of a box's group as the hit test asks it of a point —
// and what the containers a `<foreignObject>` is in leave of it, which have no box (svg_geometry.rs `clip_regions`).
pub(crate) fn group_regions(arena: &RealmArena, id: NodeId) -> Vec<(NodeId, Region)> {
    let mut out: Vec<(NodeId, Region)> = Vec::new();
    for at in std::iter::successors(Some(id), |&at| render_parent(arena, at)) {
        out.extend(painted_region(arena, at).map(|region| (at, region)));
        if arena.get(at).is_some_and(crate::svg_geometry::is_foreign_object) {
            out.extend(crate::svg_geometry::clip_regions(arena, at));
        }
    }
    out.reverse();
    out
}

// The rectangle around what `id`'s own `clip` and `clip-path` leave, `[x, y, w, h]` in the viewport under its transforms:
// no area at the corner of its box where they leave nothing (Chrome), None where they clip nothing — made another by
// `grow` before its transforms.
pub(crate) fn clip_bounds(arena: &RealmArena, id: NodeId, kept: &Clips, grow: impl FnOnce([f64; 4]) -> [f64; 4]) -> Option<[f64; 4]> {
    if !has_clip(arena, id) {
        return None;
    }
    let bounds = grow((*kept.boxes.borrow_mut().entry(id).or_insert_with(|| own_bounds(arena, id)))?);
    Some(crate::geometry::transform_chain(arena, id).map_or(bounds, |m| crate::geometry::transformed_rect(&m, bounds)))
}

// …before them.
fn own_bounds(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    let left = own_region(arena, id)?.bounds().map(|[left, top, right, bottom]| [left, top, right - left, bottom - top]).filter(|r| r[2] > 0.0 && r[3] > 0.0);
    let [x, y, ..] = clipped_box(arena, id)?;
    Some(left.unwrap_or([x, y, 0.0, 0.0]))
}

// What each box that clips, and each container of SVG content, leaves of what is in it, kept for one measuring pass over
// many targets: a `<clipPath>`'s region is all of its content's geometry, a container's reference box all of its own.
// Forgotten where a pass measures again (rendered.rs `measured_in`).
#[derive(Default)]
pub(crate) struct Clips {
    boxes: RefCell<FxHashMap<NodeId, Option<[f64; 4]>>>,
    containers: RefCell<FxHashMap<NodeId, Within>>,
    skipped: RefCell<FxHashMap<NodeId, bool>>,
}
impl Clips {
    // …and whether what is in it is skipped contents, its own or those of a box around it (intersection.rs
    // `in_skipped_contents`).
    pub(crate) fn skipped_in(&self, id: NodeId) -> Option<bool> {
        self.skipped.borrow().get(&id).copied()
    }
    pub(crate) fn keep_skipped_in(&self, id: NodeId, skipped: bool) {
        self.skipped.borrow_mut().insert(id, skipped);
    }
    pub(crate) fn container(&self, id: NodeId) -> Option<Within> {
        self.containers.borrow().get(&id).copied()
    }
    pub(crate) fn keep_container(&self, id: NodeId, within: Within) {
        self.containers.borrow_mut().insert(id, within);
    }
    pub(crate) fn forget(&self) {
        self.boxes.borrow_mut().clear();
        self.containers.borrow_mut().clear();
        self.skipped.borrow_mut().clear();
    }
}
// What clips leave, as a rectangle around it.
#[derive(Clone, Copy)]
pub(crate) enum Left {
    All,
    Rect([f64; 4]),
    Nothing,
}
impl Left {
    // …of this and `other`, both.
    pub(crate) fn meet(self, other: Left) -> Left {
        match (self, other) {
            (Left::All, left) | (left, Left::All) => left,
            (Left::Rect(a), Left::Rect(b)) => intersect(a, b).map_or(Left::Nothing, Left::Rect),
            _ => Left::Nothing,
        }
    }
    pub(crate) fn of(self, rect: [f64; 4]) -> Option<[f64; 4]> {
        match self {
            Left::All => Some(rect),
            Left::Rect(left) => intersect(rect, left),
            Left::Nothing => None,
        }
    }
}

// The border box `id`'s `clip-path` goes by, in the viewport: an inline box's first piece, broken over lines or around a block —
// Chrome, whatever its `box-decoration-break`, and Firefox for the size, which it places at the corner of all of them; §5.1
// has a reference box "for each fragment individually" or "sliced together with the box's decorations". A box broken over
// columns goes by its box unbroken, `slice` (Chrome, and the text; Firefox by the first piece alone), from the top left
// corner of its first piece, a vertical-rl one's too, so a point finds nothing of it past its first column (both) — where its
// `clip` is sliced over them (both: `column_pieces`).
fn clipped_box(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    let node = arena.get(id)?;
    let Some(pieces) = laid_frags(arena, node).filter(|f| f.len() > 1 || laid(arena, node).is_none()) else { return laid_out_box(arena, id) };
    let first = Frame::Viewport.of(arena, id, *pieces.first()?);
    if laid(arena, node).is_none() {
        return Some(first);
    }
    let &(_, [_, _, w, h]) = column_pieces(arena, id, &*box_style(arena, id)?).first()?;
    Some([first[0], first[1], w, h])
}
// The pieces of `id`'s box where it is broken over columns (`edges::sliced`), none where it is not.
fn column_pieces(arena: &RealmArena, id: NodeId, s: &ComputedValues) -> Vec<([f64; 4], [f64; 4])> {
    if !broken(arena, id) || arena.get(id).and_then(|n| laid(arena, n)).is_none() {
        return Vec::new();
    }
    laid_out_box(arena, id).map_or_else(Vec::new, |rect| sliced(arena, id, s, rect))
}
fn holds([left, top, w, h]: [f64; 4], [x, y]: [f64; 2]) -> bool {
    x >= left && x < left + w && y >= top && y < top + h
}
// Whether a style has a `clip-path`…
pub(crate) fn clips(s: &ComputedValues) -> bool {
    !matches!(s.get_svg().clip_path, ClipPath::None)
}
// …or a `clip` that applies: to an absolutely positioned element alone (§7).
pub(crate) fn clip_applies(s: &ComputedValues) -> bool {
    use style::computed_values::position::T as Position;
    !s.get_effects().clip.is_auto() && matches!(s.get_box().position, Position::Absolute | Position::Fixed)
}
// Whether `id`'s own `clip` or `clip-path` clips the viewport point away from it.
fn clips_away(arena: &RealmArena, id: NodeId, [x, y]: [f64; 2]) -> bool {
    let Some(s) = box_style(arena, id).filter(|s| (clips(s) || clip_applies(s)) && !is_boxless(arena, id, s)) else { return false };
    let Some(border) = clipped_box(arena, id) else { return false };
    let Some(p) = crate::hit_test::untransformed(arena, id, x, y) else { return true };
    if clip_applies(&s) {
        let left = |border: [f64; 4]| clip_rect(&s, border).is_none_or(|rect| holds(rect, p));
        let pieces = column_pieces(arena, id, &s);
        if !(pieces.is_empty() && left(border) || pieces.into_iter().any(|(part, whole)| holds(part, p) && left(whole))) {
            return true;
        }
    }
    let Referring { view, origin: [x0, y0], zoom, bbox } = Referring::of(arena, id, &s, border);
    !path_leaves(arena, id, &s, |of| reference_of(arena, id, &s, border, view, of), p, &|| bbox, |arena, clip, bbox| {
        crate::svg_geometry::clip_path_holds(arena, clip, [(p[0] - x0) / zoom, (p[1] - y0) / zoom], bbox)
    })
}
// How a box refers to a `<clipPath>`: the corner of its user space — its border box's, but a `<foreignObject>`'s its viewport's, which
// is its `view-box` too — its zoom, and its bounding box there.
struct Referring {
    view: Option<[f64; 4]>,
    origin: [f64; 2],
    zoom: f64,
    bbox: [f64; 4],
}
impl Referring {
    fn of(arena: &RealmArena, id: NodeId, s: &ComputedValues, [bx, by, bw, bh]: [f64; 4]) -> Referring {
        let view = crate::svg_geometry::foreign_viewport(arena, id, [bx, by, bw, bh]);
        let origin = view.map_or([bx, by], |[x, y, ..]| [x, y]);
        let zoom = f64::from(s.effective_zoom.value());
        Referring { view, origin, zoom, bbox: [bx - origin[0], by - origin[1], bw, bh].map(|v| v / zoom) }
    }
}
fn reference_of(arena: &RealmArena, id: NodeId, s: &ComputedValues, border: [f64; 4], view: Option<[f64; 4]>, of: Reference) -> ReferenceBox {
    match view.filter(|_| of == Reference::ViewBox) {
        Some(view) => (view, [[0.0; 2]; 4]),
        None => reference_box(s, border, declared_edges(arena, id).unwrap_or([0.0; 12]), of),
    }
}

// Whether `id` has either: most boxes have neither, which the style as the engine lends it says — asked of every ancestor
// of a target.
fn has_clip(arena: &RealmArena, id: NodeId) -> bool {
    let clipped = |s: &ComputedValues| clips(s) || clip_applies(s);
    arena.get(id).is_some_and(|n| n.generated_of.is_some() || crate::style::element_styles(arena, id).is_some_and(|d| d.styles.get_primary().is_some_and(|s| clipped(s))))
}
// What the `clip` of a box, its border box `border`, leaves of it, as `[x, y, w, h]`.
fn clip_rect(s: &ComputedValues, [x, y, w, h]: [f64; 4]) -> Option<[f64; 4]> {
    let ClipRectOrAuto::Rect(rect) = &s.get_effects().clip else { return None };
    let side = |v: &style::values::computed::LengthOrAuto, auto: f64| v.non_auto().map_or(auto, |l| f64::from(l.px()));
    let [left, top] = [side(&rect.left, 0.0), side(&rect.top, 0.0)];
    let [right, bottom] = [side(&rect.right, w), side(&rect.bottom, h)];
    Some([x + left, y + top, (right - left).max(0.0), (bottom - top).max(0.0)])
}
// The region `id`'s own `clip` and `clip-path` leave of the viewport, before its transform — what `clips_away` asks of a
// point, as rings — or None where they clip nothing.
fn own_region(arena: &RealmArena, id: NodeId) -> Option<Region> {
    region_of(arena, id, false)
}
// …and as it is painted: a `clip-path` too, of a box broken over columns, is what it leaves of each piece, sliced as its
// decorations are (§5.1; Chrome lays the whole of it at the corner of every piece, and Firefox paints the first alone).
fn painted_region(arena: &RealmArena, id: NodeId) -> Option<Region> {
    region_of(arena, id, true)
}
fn region_of(arena: &RealmArena, id: NodeId, painted: bool) -> Option<Region> {
    if !has_clip(arena, id) {
        return None;
    }
    let s = box_style(arena, id).filter(|s| (clips(s) || clip_applies(s)) && !is_boxless(arena, id, s))?;
    let border = clipped_box(arena, id)?;
    let pieces = column_pieces(arena, id, &s);
    let of_pieces = |leaves: &dyn Fn([f64; 4]) -> Option<Region>| {
        if pieces.is_empty() {
            return leaves(border);
        }
        let of_piece = |&(part, whole): &([f64; 4], [f64; 4])| Some(Region::All(vec![Region::rect(part), leaves(whole)?]));
        pieces.iter().map(of_piece).collect::<Option<Vec<_>>>().map(Region::Any)
    };
    let path = |border: [f64; 4]| clip_path_leaves(arena, id, &s, border);
    let clip = clip_applies(&s).then(|| of_pieces(&|border| clip_rect(&s, border).map(Region::rect))).flatten();
    let mut regions: Vec<Region> = clip.into_iter().chain(if painted { of_pieces(&path) } else { path(border) }).collect();
    if regions.len() > 1 { Some(Region::All(regions)) } else { regions.pop() }
}
// The region `id`'s `clip-path` leaves, its border box `border`.
fn clip_path_leaves(arena: &RealmArena, id: NodeId, s: &ComputedValues, border: [f64; 4]) -> Option<Region> {
    let Referring { view, origin: [x0, y0], zoom, bbox } = Referring::of(arena, id, s, border);
    path_region(arena, id, s, |of| reference_of(arena, id, s, border, view, of), &|| bbox, |arena, clip, bbox| {
        crate::svg_geometry::clip_path_region(arena, clip, bbox).map(&|(x, y)| (x * zoom + x0, y * zoom + y0))
    })
}

// Whether the viewport point is outside the curve of `id`'s border edge, in the corner a `border-radius` rounds off, where
// the box accepts no pointer event (CSS Backgrounds 3 §4.3) — not a native checkbox, radio button or slider, which is drawn
// its own shape whatever its corners declare, and takes a click all over its box (Chrome and Firefox).
pub(crate) fn rounded_off(arena: &RealmArena, id: NodeId, s: &ComputedValues, x: f64, y: f64) -> bool {
    let native = s.get_box().clone_appearance() != Appearance::None
        && arena.get(id).is_some_and(|n| n.rendering_tag() == "input" && matches!(n.input_type(), "checkbox" | "radio" | "range"));
    if native || !rounds_corners(s) {
        return false;
    }
    if broken(arena, id) {
        let at = crate::hit_test::untransformed(arena, id, x, y).zip(laid_out_box(arena, id));
        return at.is_some_and(|(p, rect)| crate::paint::edges::rounded_off(arena, id, s, rect, p));
    }
    rounded_edge(arena, id, s, Reference::StrokeBox).is_some_and(|curve| outside(arena, id, &curve, x, y))
}
// …or `p` outside the curve of the border box `rect` of a box of style `s`, in the space it is placed in.
pub(crate) fn off_corner(s: &ComputedValues, rect: [f64; 4], p: [f64; 2]) -> bool {
    rounds_corners(s) && !Shape::rounded(rect, border_radii(s, rect)).holds(p, true)
}
// …or outside the curve of the edge it clips what overflows it at (`rounded_clip`).
pub(crate) fn clips_corner(arena: &RealmArena, id: NodeId, x: f64, y: f64) -> bool {
    box_style(arena, id).and_then(|s| clip_curve(arena, id, &s)).is_some_and(|curve| outside(arena, id, &curve, x, y))
}
fn outside(arena: &RealmArena, id: NodeId, curve: &Shape, x: f64, y: f64) -> bool {
    crate::hit_test::untransformed(arena, id, x, y).is_some_and(|p| !curve.holds(p, true))
}
// The curve of `id`'s `edge` — its border edge, its padding edge — where a `border-radius` rounds a corner of it, in the
// space its box is laid out in: None where none does, and for a box broken in pieces, whose corners are theirs
// (paint/edges.rs `Piece`).
fn rounded_edge(arena: &RealmArena, id: NodeId, s: &ComputedValues, edge: Reference) -> Option<Shape> {
    rounded(arena, id, s, |edges| insets(edges, edge))
}
// …and of the edge it clips its content at (§4.3), its padding edge or one its `overflow-clip-margin` moves
// (geometry.rs `clip_insets`).
fn clip_curve(arena: &RealmArena, id: NodeId, s: &ComputedValues) -> Option<Shape> {
    rounded(arena, id, s, |edges| crate::geometry::clip_insets(arena, id, edges))
}
fn rounded(arena: &RealmArena, id: NodeId, s: &ComputedValues, insets: impl FnOnce([f64; 12]) -> [f64; 4]) -> Option<Shape> {
    if !rounds_corners(s) || broken(arena, id) {
        return None;
    }
    let area = crate::geometry::border_area(arena, id, laid_out_box(arena, id)?);
    let (rect, corners) = inset_box(s, area.rect, insets(area.edges));
    Some(Shape::rounded(rect, corners))
}
// What the pieces of `id`'s box, broken over columns, leave of what overflows it: each clips it at its own edge, in the
// axes the box clips in, and nothing in the other — Firefox, and Chrome but past the
// end of the last piece, where it clips nothing down the column. What `el` draws, or takes a hit at, in the rectangle `at` where
// the layout put it (None for all of `el`) is clipped by the piece in its own column alone (Chrome and Firefox). None of a box
// in one piece, but where it clips in one axis alone and what overflows it goes on in the next column.
pub(crate) fn clip_pieces(arena: &RealmArena, id: NodeId, el: NodeId, at: Option<[f64; 4]>) -> Option<ClipPieces> {
    let axes = crate::hit_test::clip_axes(arena, id);
    if axes == 0 || !clips_by_column(arena, id) {
        return None;
    }
    let rect = laid_out_box(arena, id)?;
    let insets = |edges| crate::geometry::clip_insets(arena, id, edges);
    let pieces = ClipPieces::of(arena, id, &*box_style(arena, id)?, rect, [axes & CLIP_X != 0, axes & CLIP_Y != 0], insets);
    let Some((across, shifts, column)) = crate::geometry::column_around(arena, el, at, id) else { return Some(pieces) };
    Some(pieces.in_column(across, &shifts, column))
}
// …whether it clips what is in each column by itself.
pub(crate) fn clips_by_column(arena: &RealmArena, id: NodeId) -> bool {
    broken(arena, id) || arena.stitched.contains_key(&id) && crate::hit_test::clip_axes(arena, id) != CLIP_X | CLIP_Y
}
// Whether a style rounds a corner at all.
pub(crate) fn rounds_corners(s: &ComputedValues) -> bool {
    let b = s.get_border();
    let corners = [&b.border_top_left_radius, &b.border_top_right_radius, &b.border_bottom_right_radius, &b.border_bottom_left_radius];
    corners.iter().any(|c| !c.0.width.0.is_zero() && !c.0.height.0.is_zero())
}
// Whether `id`'s box is in several pieces: over lines, or over columns.
fn broken(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).and_then(|n| laid_frags(arena, n)).is_some_and(|f| f.len() > 1)
}
// …the border and padding edges of `id`'s box as rings, where it has rounded corners: what the painter fills its
// background inside, and its borders between.
pub(crate) fn rounded_edges(arena: &RealmArena, id: NodeId) -> Option<(Vec<Ring>, Vec<Ring>)> {
    let s = box_style(arena, id)?;
    let border = rounded_edge(arena, id, &s, Reference::StrokeBox)?;
    let padding = rounded_edge(arena, id, &s, Reference::ShapeBox(ShapeBox::PaddingBox))?;
    Some((border.rings(), padding.rings()))
}
// …and its content edge: what a replaced element's content is clipped to (§4.3).
pub(crate) fn rounded_content(arena: &RealmArena, id: NodeId) -> Option<Vec<Ring>> {
    let s = box_style(arena, id)?;
    rounded_edge(arena, id, &s, Reference::ShapeBox(ShapeBox::ContentBox)).map(|edge| edge.rings())
}

// …and the edge it clips its content to as rings (`clip_curve`), where it has rounded corners.
pub(crate) fn rounded_clip(arena: &RealmArena, id: NodeId) -> Option<Vec<Ring>> {
    clip_curve(arena, id, &*box_style(arena, id)?).map(|curve| curve.rings())
}

// A CSS box's reference boxes (§5.1), its border box and its edges given — padding, border and margin, each top / right /
// bottom / left: the SVG ones its content box (`fill-box`) and its border box (`stroke-box`, `view-box`), which is the
// one used where none is named. Its corners are the border box's, as much less round as the box is inside it.
pub(crate) fn reference_box(s: &ComputedValues, rect: [f64; 4], e: [f64; 12], of: Reference) -> ReferenceBox {
    inset_box(s, rect, insets(e, of))
}
// …how far inside its border box, top / right / bottom / left.
pub(crate) fn insets(e: [f64; 12], of: Reference) -> [f64; 4] {
    let [padding, border, margin] = [0, 4, 8].map(|at| [e[at], e[at + 1], e[at + 2], e[at + 3]]);
    match of {
        Reference::ShapeBox(ShapeBox::MarginBox) => margin.map(|v| -v),
        Reference::ShapeBox(ShapeBox::PaddingBox) => border,
        Reference::ShapeBox(ShapeBox::ContentBox) | Reference::FillBox => std::array::from_fn(|i| border[i] + padding[i]),
        _ => [0.0; 4],
    }
}
fn inset_box(s: &ComputedValues, [x, y, w, h]: [f64; 4], inside: [f64; 4]) -> ReferenceBox {
    let [top, right, bottom, left] = inside;
    let rect = [x + left, y + top, (w - left - right).max(0.0), (h - top - bottom).max(0.0)];
    (rect, fitted(rect, declared_radii(s, [w, h], inside)))
}
// The radii the style `s` declares of the corners of a box `w` by `h`, from the top left clockwise, `inside` its edge.
pub(crate) fn declared_radii(s: &ComputedValues, [w, h]: [f64; 2], [top, right, bottom, left]: [f64; 4]) -> [[f64; 2]; 4] {
    let b = s.get_border();
    let radius = |c: &BorderCornerRadius, dx: f64, dy: f64| {
        let radius @ [rx, ry] = [px(&c.0.width.0, w), px(&c.0.height.0, h)];
        if rx > 0.0 && ry > 0.0 { outset_radii(radius, [w, h], [-dx, -dy]) } else { [0.0; 2] }
    };
    [
        radius(&b.border_top_left_radius, left, top),
        radius(&b.border_top_right_radius, right, top),
        radius(&b.border_bottom_right_radius, right, bottom),
        radius(&b.border_bottom_left_radius, left, bottom),
    ]
}
// The radii of a corner whose edge, of a box of `size`, is moved out by `by` each way — in, where that is negative: the
// "outset-adjusted border radius" of CSS Borders 4 §3, a small one growing by less than the edge moves.
pub(crate) fn outset_radii(radii: [f64; 2], size: [f64; 2], by: [f64; 2]) -> [f64; 2] {
    let coverage = 2.0 * (radii[0] / size[0]).min(radii[1] / size[1]);
    std::array::from_fn(|k| {
        let (r, by) = (radii[k], by[k]);
        if r >= by || coverage > 1.0 {
            return (r + by).max(0.0);
        }
        r + by * (1.0 - (1.0 - r / by).powi(3) * (1.0 - coverage.powi(3)))
    })
}
// The used radii of the corners of a border box of style `s` at `rect`, from the top left clockwise.
pub(crate) fn border_radii(s: &ComputedValues, rect: [f64; 4]) -> [[f64; 2]; 4] {
    reference_box(s, rect, [0.0; 12], Reference::StrokeBox).1
}
// Corner radii that overlap along a side, all reduced by the one factor that makes them fit (CSS Backgrounds 3 §4.5).
pub(crate) fn fitted([_, _, w, h]: [f64; 4], corners: [[f64; 2]; 4]) -> [[f64; 2]; 4] {
    let [tl, tr, br, bl] = corners;
    let sides = [(w, tl[0] + tr[0]), (w, bl[0] + br[0]), (h, tl[1] + bl[1]), (h, tr[1] + br[1])];
    let f = sides.iter().filter(|(_, sum)| *sum > 0.0).map(|(side, sum)| side / sum).fold(1.0, f64::min);
    corners.map(|c| c.map(|r| r * f))
}

// What `take` says of the `<clipPath>` `url` names for `id`, whose bounding box is `bbox` — asked only where it is read, but ahead of
// going to one of another document, which has nothing of this one's at hand.
fn of_named<R>(arena: &RealmArena, id: NodeId, url: &ComputedUrl, bbox: &dyn Fn() -> [f64; 4], take: impl Fn(&RealmArena, NodeId, &dyn Fn() -> [f64; 4]) -> R) -> Option<R> {
    const CLIP: Kind = Kind::of(AskedFor::Cors, &["clipPath"]);
    if external_reference(arena, id, url).is_none() {
        return own_resource(arena, id, url, CLIP).map(|(clip, _)| take(arena, clip, bbox));
    }
    let bbox = bbox();
    with_external(arena, id, url, CLIP, |arena, _, clip, _| take(arena, clip, &|| bbox))
}
// The outline a `clip-path` that names no `<clipPath>` clips to, the map from its space to that of the reference boxes given,
// and whether its area is by the `nonzero` rule.
pub(crate) fn own_outline(s: &ComputedValues, reference: impl Fn(Reference) -> ReferenceBox) -> Option<(Outline<'_>, Affine, bool)> {
    match &s.get_svg().clip_path {
        ClipPath::None | ClipPath::Url(_) => None,
        ClipPath::Box(of) => {
            let (rect, corners) = reference(*of);
            Some((Outline::Rounded(rect, corners), IDENTITY, true))
        }
        ClipPath::Shape(shape, of) => {
            let [x, y, w, h] = reference(*of).0;
            let unit = unit(shape, s);
            let (outline, nonzero) = outline(shape, [w, h], [w / 2.0, h / 2.0]);
            Some((outline, [unit, 0.0, 0.0, unit, x, y], nonzero))
        }
    }
}
// Whether the `clip-path` of `id`, of style `s`, leaves the point `p`, given its reference boxes in the space `p` is in, and
// whether a `<clipPath>` it names does, of its bounding box `bbox`. A reference to no `<clipPath>` clips nothing (§5).
pub(crate) fn path_leaves(
    arena: &RealmArena,
    id: NodeId,
    s: &ComputedValues,
    reference: impl Fn(Reference) -> ReferenceBox,
    p: [f64; 2],
    bbox: &dyn Fn() -> [f64; 4],
    holds: impl Fn(&RealmArena, NodeId, &dyn Fn() -> [f64; 4]) -> bool,
) -> bool {
    match &s.get_svg().clip_path {
        ClipPath::Url(url) => of_named(arena, id, url, bbox, holds).unwrap_or(true),
        _ => own_outline(s, reference).is_none_or(|(outline, [unit, _, _, _, x, y], nonzero)| {
            outline.shape().holds([(p[0] - x) / unit, (p[1] - y) / unit], nonzero)
        }),
    }
}

// …and the region it leaves, as rings in the same space: None where it clips nothing.
pub(crate) fn path_region(
    arena: &RealmArena,
    id: NodeId,
    s: &ComputedValues,
    reference: impl Fn(Reference) -> ReferenceBox,
    bbox: &dyn Fn() -> [f64; 4],
    region_of: impl Fn(&RealmArena, NodeId, &dyn Fn() -> [f64; 4]) -> Region,
) -> Option<Region> {
    match &s.get_svg().clip_path {
        ClipPath::Url(url) => of_named(arena, id, url, bbox, region_of),
        _ => own_outline(s, reference).map(|(outline, [unit, _, _, _, x, y], nonzero)| {
            Region::Fill(outline.shape().rings(), !nonzero).map(&|(px, py)| (px * unit + x, py * unit + y))
        }),
    }
}

fn px(lp: &LengthPercentage, basis: f64) -> f64 {
    f64::from(lp.resolve(Length::new(basis as f32)).px())
}
// How long a px of a basic shape's is, of an element of style `s`: a `path()`'s data as it is written, every other's lengths
// zoomed as they were computed.
pub(crate) fn unit(shape: &BasicShape, s: &ComputedValues) -> f64 {
    let written = matches!(shape, generic::GenericBasicShape::PathOrShape(generic::GenericPathOrShapeFunction::Path(_)));
    if written { f64::from(s.effective_zoom.value()) } else { 1.0 }
}
// A basic shape (CSS Shapes 1 §3.1) in a reference box of `[w, h]`, from its top left corner — a circle or an ellipse that
// names no position of its own centred `at` — and whether its area is by the `nonzero` rule.
pub(crate) fn outline(shape: &BasicShape, [w, h]: [f64; 2], at: [f64; 2]) -> (Outline<'_>, bool) {
    let nonzero = |fill: &FillRule| *fill == FillRule::Nonzero;
    let point = |at: &Position| [px(&at.horizontal, w), px(&at.vertical, h)];
    let centre = |position: &PositionOrAuto<Position>| match position {
        PositionOrAuto::Position(at) => point(at),
        PositionOrAuto::Auto => at,
    };
    let outline = match shape {
        generic::GenericBasicShape::Rect(inset) => {
            let sides = &inset.rect;
            let [top, right, bottom, left] = [px(&sides.0, h), px(&sides.1, w), px(&sides.2, h), px(&sides.3, w)];
            // (…insets that overlap leave no area, at the left and the top one of them: Chrome 159 and Firefox 162, in a float's shape and
            // in a path to go along, where the text reduces the two to 100% together)
            let rect = [left, top, (w - left - right).max(0.0), (h - top - bottom).max(0.0)];
            let radius = |c: &BorderCornerRadius| [px(&c.0.width.0, w), px(&c.0.height.0, h)];
            let round = &inset.round;
            let corners = [&round.top_left, &round.top_right, &round.bottom_right, &round.bottom_left].map(radius);
            Outline::Rounded(rect, fitted(rect, corners))
        }
        generic::GenericBasicShape::Circle(circle) => {
            let [cx, cy] = centre(&circle.position);
            let sides = [cx.abs(), (w - cx).abs(), cy.abs(), (h - cy).abs()];
            let corners = corner_distances([cx, cy], [w, h]).map(|[dx, dy]| dx.hypot(dy));
            let r = match &circle.radius {
                ShapeRadius::Length(r) => px(&r.0, w.hypot(h) / std::f64::consts::SQRT_2),
                ShapeRadius::ClosestSide => least(&sides),
                ShapeRadius::FarthestSide => most(&sides),
                ShapeRadius::ClosestCorner => least(&corners),
                ShapeRadius::FarthestCorner => most(&corners),
            };
            Outline::Ellipse([cx, cy, r, r])
        }
        generic::GenericBasicShape::Ellipse(ellipse) => {
            let [cx, cy] = centre(&ellipse.position);
            // (…a corner's semi-axis by the ratio of the side's, the ellipse through the corner)
            let axes = |pick: fn(&[f64]) -> f64| [pick(&[cx.abs(), (w - cx).abs()]), pick(&[cy.abs(), (h - cy).abs()])];
            let through = |pick: fn(&[f64]) -> f64, axis: usize| {
                let side = axes(pick);
                let reach = corner_distances([cx, cy], [w, h]).map(|[dx, dy]| (dx / side[0]).hypot(dy / side[1]));
                side[axis] * pick(&reach)
            };
            let semiaxis = |r: &ShapeRadius, axis: usize| match r {
                ShapeRadius::Length(r) => px(&r.0, [w, h][axis]),
                ShapeRadius::ClosestSide => axes(least)[axis],
                ShapeRadius::FarthestSide => axes(most)[axis],
                ShapeRadius::ClosestCorner => through(least, axis),
                ShapeRadius::FarthestCorner => through(most, axis),
            };
            Outline::Ellipse([cx, cy, semiaxis(&ellipse.semiaxis_x, 0), semiaxis(&ellipse.semiaxis_y, 1)])
        }
        generic::GenericBasicShape::Polygon(polygon) => {
            let points: Vec<[f64; 2]> = polygon.coordinates.iter().map(|c| [px(&c.0, w), px(&c.1, h)]).collect();
            let round = px(&polygon.round, 0.0);
            let outline = if round > 0.0 && points.len() > 2 { Outline::Path(rounded_polygon(&points, round)) } else { Outline::Polygon(points) };
            return (outline, nonzero(&polygon.fill));
        }
        generic::GenericBasicShape::PathOrShape(generic::GenericPathOrShapeFunction::Path(path)) => {
            return (Outline::Data(&path.path), nonzero(&path.fill));
        }
        generic::GenericBasicShape::PathOrShape(generic::GenericPathOrShapeFunction::Shape(shape)) => {
            return (Outline::Path(path_data(shape.commands(), [w, h])), nonzero(&shape.fill));
        }
    };
    (outline, true)
}
// A `polygon()` of `points` with a `round` radius (CSS Shapes 1 §3.1) as path data: each vertex is the arc of a circle that
// touches both of its sides, no further along either than its middle. The path begins in the middle of the side that closes
// it, for what goes along it: the text names no start, and Chrome, the one engine that has `round`, begins there (159).
fn rounded_polygon(points: &[[f64; 2]], round: f64) -> String {
    let n = points.len();
    let [last, first] = [points[n - 1], points[0]];
    let mut out = format!("M{} {}", (last[0] + first[0]) / 2.0, (last[1] + first[1]) / 2.0);
    for (i, &[x, y]) in points.iter().enumerate() {
        // (…the side to the vertex before and the one to the next: its direction and its length)
        let [(from, before), (to, after)] = [points[(i + n - 1) % n], points[(i + 1) % n]].map(|[px, py]| {
            let length = (px - x).hypot(py - y);
            ([(px - x) / length, (py - y) / length], length)
        });
        // The tangent of half the angle between them, and how far from the vertex the circle touches both.
        let cross = from[0] * to[1] - from[1] * to[0];
        let tangent = cross.abs() / (1.0 + from[0] * to[0] + from[1] * to[1]);
        let reach = (round / tangent).min(before / 2.0).min(after / 2.0);
        // (…a vertex on another, on a straight line, or where the path turns back on itself, has no such circle)
        if !(cross.abs() > 1e-9 && reach > 0.0) {
            out.push_str(&format!("L{x} {y}"));
            continue;
        }
        let (radius, sweep) = (reach * tangent, u8::from(cross < 0.0));
        let [[x1, y1], [x2, y2]] = [from, to].map(|[dx, dy]| [x + dx * reach, y + dy * reach]);
        out.push_str(&format!("L{x1} {y1}A{radius} {radius} 0 0 {sweep} {x2} {y2}"));
    }
    out.push('Z');
    out
}
// A `shape()`'s commands (CSS Shapes 2 §4.4) as path data, every point absolute.
fn path_data(commands: &[ShapeCommand], [w, h]: [f64; 2]) -> String {
    use generic::{AxisEndPoint, AxisPosition, ControlReference, GenericShapeCommand as Command};
    let mut out = String::new();
    // (…where the path is, and where its subpath began)
    let (mut at, mut start) = ([0.0, 0.0], [0.0, 0.0]);
    let add = |from: [f64; 2], by: &generic::CoordinatePair<LengthPercentage>| [from[0] + px(&by.x, w), from[1] + px(&by.y, h)];
    let position = |p: &Position| [px(&p.horizontal, w), px(&p.vertical, h)];
    let end = |p: &generic::CommandEndPoint<Position, LengthPercentage>, at: [f64; 2]| match p {
        generic::CommandEndPoint::ToPosition(to) => position(to),
        generic::CommandEndPoint::ByCoordinate(by) => add(at, by),
    };
    let along = |p: &AxisEndPoint<LengthPercentage>, from: f64, basis: f64| match p {
        AxisEndPoint::ToPosition(AxisPosition::LengthPercent(to)) => px(to, basis),
        AxisEndPoint::ToPosition(AxisPosition::Keyword(to)) => f64::from(to.as_percentage().0) * basis,
        AxisEndPoint::ByCoordinate(by) => from + px(by, basis),
    };
    let control = |p: &generic::ControlPoint<Position, LengthPercentage>, from: [f64; 2], to: [f64; 2]| match p {
        generic::ControlPoint::Absolute(at) => position(at),
        generic::ControlPoint::Relative(by) => add(
            match by.reference {
                ControlReference::Start => from,
                ControlReference::End => to,
                ControlReference::Origin => [0.0, 0.0],
            },
            &by.coord,
        ),
    };
    for command in commands {
        let from = at;
        let (letter, points) = match command {
            Command::Close => {
                at = start;
                out.push('Z');
                continue;
            }
            Command::Arc { point, radii, arc_sweep, arc_size, rotate } => {
                at = end(point, from);
                // (…one radius a percentage of the box's diagonal, as a circle's)
                let [rx, ry] = match radii.ry.as_ref() {
                    Some(ry) => [px(&radii.rx, w), px(ry, h)],
                    None => [px(&radii.rx, w.hypot(h) / std::f64::consts::SQRT_2); 2],
                };
                let [large, sweep] = [*arc_size == generic::ArcSize::Large, *arc_sweep == generic::ArcSweep::Cw].map(u8::from);
                out.push_str(&format!("A{rx} {ry} {} {large} {sweep} {} {}", rotate.degrees(), at[0], at[1]));
                continue;
            }
            Command::Move { point } => {
                at = end(point, from);
                start = at;
                ('M', vec![at])
            }
            Command::Line { point } => {
                at = end(point, from);
                ('L', vec![at])
            }
            Command::HLine { x } => {
                at[0] = along(x, from[0], w);
                ('L', vec![at])
            }
            Command::VLine { y } => {
                at[1] = along(y, from[1], h);
                ('L', vec![at])
            }
            Command::CubicCurve { point, control1, control2 } => {
                at = end(point, from);
                ('C', vec![control(control1, from, at), control(control2, from, at), at])
            }
            Command::QuadCurve { point, control1 } => {
                at = end(point, from);
                ('Q', vec![control(control1, from, at), at])
            }
            Command::SmoothCubic { point, control2 } => {
                at = end(point, from);
                ('S', vec![control(control2, from, at), at])
            }
            Command::SmoothQuad { point } => {
                at = end(point, from);
                ('T', vec![at])
            }
        };
        out.push(letter);
        for [x, y] in points {
            out.push_str(&format!("{x} {y} "));
        }
    }
    out
}

fn least(values: &[f64]) -> f64 {
    values.iter().copied().fold(f64::INFINITY, f64::min)
}
fn most(values: &[f64]) -> f64 {
    values.iter().copied().fold(0.0, f64::max)
}
// How far each corner of a box of `size` is from `at` in it, along each axis.
pub(crate) fn corner_distances([cx, cy]: [f64; 2], [w, h]: [f64; 2]) -> [[f64; 2]; 4] {
    [[cx, cy], [w - cx, cy], [w - cx, h - cy], [cx, h - cy]].map(|[dx, dy]| [dx.abs(), dy.abs()])
}

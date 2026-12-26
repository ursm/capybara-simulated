// MOTION PATHS (css-motion-1): the offset transform a box with an `offset-path` has beside its others (css-transforms-2 §8:
// after `translate`, `rotate` and `scale`, before `transform`) — its anchor point on a point of a path, turned as the path
// goes there. Every coordinate here is of the space its own box is in, in the lengths the style engine zoomed.
//
// Where a path is: a `ray()`, a basic shape, a `url()` and a bare `<coord-box>` in that box of the element that establishes
// the containing block; a `path()` from the corner of the box itself, whatever `<coord-box>` is beside it, where the text
// (§2.1) has it from that box's (Chrome and Firefox).

use style::properties::ComputedValues;
use style::values::computed::motion::OffsetPathFunction;
use style::values::computed::position::{Position, PositionOrAuto};
use style::values::computed::{Angle, LengthPercentage};
use style::values::generics::basic_shape::{GenericBasicShape, GenericPathOrShapeFunction, ShapeBox, ShapeGeometryBox as Reference};
use style::values::generics::motion::{GenericOffsetPath, GenericOffsetPosition, RaySize};
use style::values::specified::motion::CoordBox;

use crate::clip_path::{corner_distances, outline, unit, ReferenceBox};
use crate::dom::{NodeId, RealmArena};
use crate::svg_geometry::{apply, shape_track, then, translation, url_shape, Affine, Outline};

// A box the offset transform is of: the corner of its border box and the rect its transform goes by, a half of its longer
// side, and the boxes of the element that establishes its containing block — with the corners' radii that one declares.
pub(crate) struct Setting<'a> {
    pub(crate) corner: [f64; 2],
    pub(crate) reference: [f64; 4],
    pub(crate) half: &'a dyn Fn() -> f64,
    pub(crate) coord_box: &'a dyn Fn(Reference) -> ReferenceBox,
}

// The offset transform of `id`, of style `s`, in the coordinates of its transform's origin `origin`; None where it has none.
pub(crate) fn offset_transform(arena: &RealmArena, id: NodeId, s: &ComputedValues, origin: [f64; 2], setting: &Setting<'_>) -> Option<Affine> {
    let b = s.get_box();
    let ([x, y], direction) = position(arena, id, s, setting)?;
    let rotate = &b.offset_rotate;
    let angle = radians(rotate.angle) + if rotate.auto { direction } else { 0.0 };
    let [rx, ry, w, h] = setting.reference;
    let [ax, ay] = match &b.offset_anchor {
        PositionOrAuto::Auto => origin,
        PositionOrAuto::Position(at) => in_box(at, [w, h], [rx, ry]),
    };
    let (sin, cos) = angle.sin_cos();
    let turned = then(&translation(x - origin[0], y - origin[1]), &[cos, sin, -sin, cos, 0.0, 0.0]);
    Some(then(&turned, &translation(origin[0] - ax, origin[1] - ay)))
}

// The offset position, and the direction of the path there (§2.2).
fn position(arena: &RealmArena, id: NodeId, s: &ComputedValues, setting: &Setting<'_>) -> Option<([f64; 2], f64)> {
    let b = s.get_box();
    let (path, coord_box) = match &b.offset_path {
        GenericOffsetPath::None => return None,
        GenericOffsetPath::OffsetPath { path, coord_box } => (Some(&**path), *coord_box),
        GenericOffsetPath::CoordBox(coord_box) => (None, *coord_box),
    };
    let (rect @ [x, y, w, h], corners) = (setting.coord_box)(match coord_box {
        CoordBox::ContentBox => Reference::ShapeBox(ShapeBox::ContentBox),
        CoordBox::PaddingBox => Reference::ShapeBox(ShapeBox::PaddingBox),
        CoordBox::BorderBox => Reference::ShapeBox(ShapeBox::BorderBox),
        CoordBox::FillBox => Reference::FillBox,
        CoordBox::StrokeBox => Reference::StrokeBox,
        CoordBox::ViewBox => Reference::ViewBox,
    });
    // (…where a path that names no position of its own starts or is centred, from the corner of the coord box)
    let starting = match &b.offset_position {
        GenericOffsetPosition::Normal => [w / 2.0, h / 2.0],
        GenericOffsetPosition::Auto => [setting.corner[0] - x, setting.corner[1] - y],
        GenericOffsetPosition::Position(at) => in_box(at, [w, h], [0.0; 2]),
    };
    // (…and whether it is a loop though nothing closes it: a `shape()`, which the text ends as it is written — Chrome and Firefox)
    let mut is_loop = false;
    let (track, from, unit) = match path {
        None => (Outline::Rounded(rect, corners).track()?, [0.0; 2], 1.0),
        Some(OffsetPathFunction::Ray(ray)) => {
            let at = match &ray.position {
                PositionOrAuto::Auto => starting,
                PositionOrAuto::Position(at) => in_box(at, [w, h], [0.0; 2]),
            };
            let bearing = radians(ray.angle);
            let along = [bearing.sin(), -bearing.cos()];
            let length = ray_length(ray.size, at, along, [w, h]);
            let distance = |length: f64| px(&b.offset_distance, length);
            // (…a contained one an interval, as §2.2.1 has it: Firefox ends it at its start alone, Chrome nowhere)
            let distance = if ray.contain {
                let length = (length - (setting.half)()).max(0.0);
                distance(length).clamp(0.0, length)
            } else {
                distance(length)
            };
            let point = [x + at[0] + along[0] * distance, y + at[1] + along[1] * distance];
            return Some((point, bearing - std::f64::consts::FRAC_PI_2));
        }
        Some(OffsetPathFunction::Url(url)) => match url_shape(arena, id, url) {
            // (…its own, no zoom of the box in it: Chrome and Firefox)
            Some(shape) => (shape_track(arena, shape)?, [x, y], 1.0),
            // (…a reference to no shape: `path("m 0 0")`)
            None => return Some((setting.corner, 0.0)),
        },
        Some(OffsetPathFunction::Shape(shape)) => {
            let written = matches!(shape, GenericBasicShape::PathOrShape(GenericPathOrShapeFunction::Path(_)));
            is_loop = !written;
            (outline(shape, [w, h], starting).0.track()?, if written { setting.corner } else { [x, y] }, unit(shape, s))
        }
    };
    let ([px, py], [along_x, along_y]) = track.at(track.distance(px(&b.offset_distance, track.length * unit) / unit, is_loop));
    Some((apply(&[unit, 0.0, 0.0, unit, from[0], from[1]], px, py), along_y.atan2(along_x)))
}

// How long a ray is that starts `at` a point of a box of `[w, h]` and goes `along` (§2.1.1).
fn ray_length(size: RaySize, [x, y]: [f64; 2], along: [f64; 2], [w, h]: [f64; 2]) -> f64 {
    let sides = [x.abs(), (w - x).abs(), y.abs(), (h - y).abs()];
    let corners = corner_distances([x, y], [w, h]).map(|[dx, dy]| dx.hypot(dy));
    let least = |of: [f64; 4]| of.into_iter().fold(f64::INFINITY, f64::min);
    let most = |of: [f64; 4]| of.into_iter().fold(0.0, f64::max);
    match size {
        RaySize::ClosestSide => least(sides),
        RaySize::FarthestSide => most(sides),
        RaySize::ClosestCorner => least(corners),
        RaySize::FarthestCorner => most(corners),
        // (…to where it leaves the box: nowhere from a point outside it — nor from one on its boundary, by the text, which is
        // of a ray that goes out there: along a side it reaches the corner, and inwards the other side, WPT's ray-019)
        RaySize::Sides if x < 0.0 || y < 0.0 || x > w || y > h => 0.0,
        RaySize::Sides => {
            let reach = |at: f64, size: f64, along: f64| match along {
                _ if along.abs() < 1e-12 => f64::INFINITY,
                _ if along > 0.0 => (size - at) / along,
                _ => -at / along,
            };
            reach(x, w, along[0]).min(reach(y, h, along[1]))
        }
    }
}

// An angle in radians, of the degrees it computes to.
fn radians(angle: Angle) -> f64 {
    f64::from(angle.degrees()).to_radians()
}
fn in_box(at: &Position, [w, h]: [f64; 2], [x, y]: [f64; 2]) -> [f64; 2] {
    [x + px(&at.horizontal, w), y + px(&at.vertical, h)]
}
fn px(lp: &LengthPercentage, basis: f64) -> f64 {
    crate::geometry::resolve(lp, basis)
}

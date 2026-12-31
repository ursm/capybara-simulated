// An SVG shape's STROKE as an area (SVG 2 §13.5, "computing the shape of the stroke"): which points of the plane it covers —
// its caps, its joins, its dashes and the gaps between them — for `isPointInStroke()` and the hit test. The outline is made by
// the stroker that draws it (tiny-skia's, resvg's), so a point is on a stroke where a page sees one.
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};

use resvg::tiny_skia::{LineCap, LineJoin, Path, PathBuilder, PathSegment, Point, Stroke, StrokeDash};
use style::computed_values::{stroke_linecap::T as Cap, stroke_linejoin::T as Join};
use style::properties::ComputedValues;
use style::values::generics::svg::{GenericSVGLength, GenericSVGStrokeDashArray};

use crate::dom::NodeData;
use crate::svg_geometry::{Affine, Seg, apply, arc_cubics, diagonal, half_stroke, px, zoom_of};

// A shape's dashes and gaps and where in them its stroke starts, in user units — `unit` of them to one of its dashes' (`dash_unit`)
// — and None for a solid one: `none`, lengths that add up to nothing (SVG 2 §13.5.6), or a unit that no path is long enough for.
pub(crate) fn dashes(s: &ComputedValues, vp: [f64; 2], unit: f64) -> Option<(Vec<f64>, f64)> {
    let svg = s.get_inherited_svg();
    let GenericSVGStrokeDashArray::Values(dashes) = &svg.stroke_dasharray else { return None };
    let (basis, zoom) = (diagonal(vp), zoom_of(Some(s)));
    let dashes: Vec<f64> = dashes.iter().map(|d| px(&d.0, basis, zoom) * unit).collect();
    let length: f64 = dashes.iter().sum();
    let offset = if let GenericSVGLength::LengthPercentage(lp) = &svg.stroke_dashoffset { px(lp, basis, zoom) * unit } else { 0.0 };
    (length > 0.0 && length.is_finite()).then_some((dashes, offset))
}
// The user units a unit of a shape's dashes is, its path `length` long: one, but as its author's `pathLength` has them (SVG 2
// §9.6.1: "A value of zero is valid and must be treated as a scaling factor of infinity").
pub(crate) fn dash_unit(n: &NodeData, length: impl FnOnce() -> f64) -> f64 {
    match n.plain_attr("pathLength").and_then(crate::svg_lengths::number) {
        Some(0.0) => f64::INFINITY,
        Some(own) if own > 0.0 => length() / own,
        _ => 1.0,
    }
}

// How far from its path a shape's stroke may reach: half its width, a square cap's corner, a miter's tip.
pub(crate) fn reach(s: Option<&ComputedValues>, vp: [f64; 2]) -> f64 {
    let Some(s) = s else { return 0.5 };
    let svg = s.get_inherited_svg();
    let miter = if matches!(svg.clone_stroke_linejoin(), Join::Miter) { f64::from(svg.stroke_miterlimit.0) } else { 1.0 };
    half_stroke(s, vp).max(0.0) * miter.max(std::f64::consts::SQRT_2)
}

// Whether the stroke of the path `segs` under the map `m` covers the point `p` of where that map leads, its width and its dashes
// — of the unit `unit` — as they are there.
pub(crate) fn covers(segs: &[Seg], m: &Affine, s: Option<&ComputedValues>, vp: [f64; 2], unit: impl FnOnce() -> f64, [x, y]: [f64; 2]) -> bool {
    let half = s.map_or(0.5, |s| half_stroke(s, vp));
    if half <= 0.0 {
        return false;
    }
    // (…about the point, where a float is the finest)
    let m = crate::svg_geometry::then(&[1.0, 0.0, 0.0, 1.0, -x, -y], m);
    // (…most of a page's paths, and most of a long one, nowhere near it: only what is, is stroked)
    let reach = reach(s, vp) * 1.001;
    let near = |path: Path| near_origin(&path, reach);
    let Some(solid) = outline(segs, &m, FRAC_PI_2).and_then(near) else { return false };
    // (…the stroker's curves within a small part of the width of the true ones)
    let fineness = (256.0 / half).clamp(1.0, 1e6) as f32;
    let path = match s.and_then(|s| dashes(s, vp, unit())).and_then(|(on_off, offset)| dash(&on_off, offset)) {
        // (…an arc in pieces small enough to be as long as it is, which its dashes go by)
        Some(dash) => outline(segs, &m, FRAC_PI_4).and_then(|path| path.dash(&dash, fineness)).and_then(near),
        None => Some(solid),
    };
    let mut stroke = Stroke { width: 2.0 * half as f32, ..Stroke::default() };
    if let Some(svg) = s.map(|s| s.get_inherited_svg()) {
        stroke.miter_limit = svg.stroke_miterlimit.0;
        stroke.line_cap = match svg.clone_stroke_linecap() {
            Cap::Butt => LineCap::Butt,
            Cap::Round => LineCap::Round,
            Cap::Square => LineCap::Square,
        };
        stroke.line_join = match svg.clone_stroke_linejoin() {
            Join::Miter => LineJoin::Miter,
            Join::Round => LineJoin::Round,
            Join::Bevel => LineJoin::Bevel,
        };
    }
    path.and_then(|path| path.stroke(&stroke, fineness)).is_some_and(|area| holds_origin(&area, half * 1e-4))
}
fn dash(on_off: &[f64], offset: f64) -> Option<StrokeDash> {
    // (…an odd list twice over: SVG 2 §13.5.6)
    let times = 1 + on_off.len() % 2;
    StrokeDash::new(on_off.repeat(times).iter().map(|&d| d as f32).collect(), offset as f32)
}
// The path `segs` under the map `m`, an arc as cubics of a `turn` each.
fn outline(segs: &[Seg], m: &Affine, turn: f64) -> Option<Path> {
    let mut path = PathBuilder::new();
    let at = |[x, y]: [f64; 2]| {
        let [x, y] = apply(m, x, y);
        Point::from_xy(x as f32, y as f32)
    };
    let cubic = |path: &mut PathBuilder, piece: [[f64; 2]; 3]| {
        let [c1, c2, p] = piece.map(at);
        path.cubic_to(c1.x, c1.y, c2.x, c2.y, p.x, p.y);
    };
    for seg in segs {
        match *seg {
            Seg::Move(p) => {
                let p = at(p);
                path.move_to(p.x, p.y);
            }
            Seg::Line(p) => {
                let p = at(p);
                path.line_to(p.x, p.y);
            }
            Seg::Quad(c, p) => {
                let (c, p) = (at(c), at(p));
                path.quad_to(c.x, c.y, p.x, p.y);
            }
            Seg::Cubic(c1, c2, p) => cubic(&mut path, [c1, c2, p]),
            Seg::Arc(centre, r, sc, theta, delta, _) => arc_cubics(centre, r, sc, theta, delta, turn).for_each(|piece| cubic(&mut path, piece)),
            Seg::Close => path.close(),
        }
    }
    path.finish()
}

// What of `path` a stroke that reaches no further than `reach` from it may cover the origin by: each run of a contour's segments
// that come so near, None for none. Where a run is cut off, the segment next to it, and so the point they meet in, is out of that
// reach: no cap put there covers the origin, nor did the join that was.
fn near_origin(path: &Path, reach: f64) -> Option<Path> {
    let mut kept = PathBuilder::new();
    let mut contour: Vec<(Point, PathSegment, bool)> = Vec::new();
    let (mut from, mut start) = (Point::zero(), Point::zero());
    for segment in path.segments() {
        match segment {
            PathSegment::MoveTo(p) => {
                keep_near(&mut kept, &contour, start, false);
                contour.clear();
                (from, start) = (p, p);
            }
            PathSegment::Close => {
                if from != start {
                    contour.push((from, PathSegment::LineTo(start), comes_near(from, &PathSegment::LineTo(start), reach)));
                }
                keep_near(&mut kept, &contour, start, true);
                contour.clear();
                from = start;
            }
            PathSegment::LineTo(p) | PathSegment::QuadTo(_, p) | PathSegment::CubicTo(_, _, p) => {
                contour.push((from, segment, comes_near(from, &segment, reach)));
                from = p;
            }
        }
    }
    keep_near(&mut kept, &contour, start, false);
    kept.finish()
}
// …a contour's, each segment with where it is from and whether it comes near: whole where they all do.
fn keep_near(kept: &mut PathBuilder, contour: &[(Point, PathSegment, bool)], start: Point, closed: bool) {
    let far = contour.iter().position(|&(.., near)| !near);
    // (…a closed one's run through its start in one)
    let first = far.filter(|_| closed).unwrap_or(0);
    let mut drawing = false;
    for &(from, segment, near) in contour[first..].iter().chain(&contour[..first]) {
        if near && !drawing {
            kept.move_to(from.x, from.y);
        }
        drawing = near;
        match segment {
            _ if !near => {}
            PathSegment::QuadTo(c, p) => kept.quad_to(c.x, c.y, p.x, p.y),
            PathSegment::CubicTo(c1, c2, p) => kept.cubic_to(c1.x, c1.y, c2.x, c2.y, p.x, p.y),
            PathSegment::LineTo(p) => kept.line_to(p.x, p.y),
            PathSegment::MoveTo(_) | PathSegment::Close => {}
        }
    }
    if closed && far.is_none() {
        // (…one of no segments a point, which its caps are drawn at)
        if contour.is_empty() {
            kept.move_to(start.x, start.y);
        }
        kept.close();
    }
}
// Whether a segment comes within `reach` of the origin: never no for one that does.
fn comes_near(from: Point, segment: &PathSegment, reach: f64) -> bool {
    const STEPS: usize = 16;
    let point = |p: Point| [f64::from(p.x), f64::from(p.y)];
    let near = |a, b, reach| crate::svg_geometry::distance_to_segment([0.0; 2], a, b) <= reach;
    let from = point(from);
    let (c1, c2, p) = match *segment {
        PathSegment::LineTo(p) => return near(from, point(p), reach),
        // (…a quadratic as the cubic it is)
        PathSegment::QuadTo(c, p) => {
            let (c, p) = (point(c), point(p));
            let toward = |end: [f64; 2]| [0, 1].map(|k| end[k] + (c[k] - end[k]) * 2.0 / 3.0);
            (toward(from), toward(p), p)
        }
        PathSegment::CubicTo(c1, c2, p) => (point(c1), point(c2), point(p)),
        PathSegment::MoveTo(_) | PathSegment::Close => return false,
    };
    if !hull_holds_origin(&[from, c1, c2, p], reach) {
        return false;
    }
    // (…its chords, which stray no further from it than its second derivative says)
    let bend = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| (a[0] - 2.0 * b[0] + c[0]).hypot(a[1] - 2.0 * b[1] + c[1]);
    let stray = 6.0 * bend(from, c1, c2).max(bend(c1, c2, p)) / (8 * STEPS * STEPS) as f64;
    let mut last = from;
    (1..=STEPS).any(|i| {
        let (t, u) = (i as f64 / STEPS as f64, 1.0 - i as f64 / STEPS as f64);
        let at = [0, 1].map(|k| u * u * u * from[k] + 3.0 * u * u * t * c1[k] + 3.0 * u * t * t * c2[k] + t * t * t * p[k]);
        near(std::mem::replace(&mut last, at), at, reach + stray)
    })
}
// Whether the origin is in the box of `points`, `by` further out on each side.
fn hull_holds_origin(points: &[[f64; 2]], by: f64) -> bool {
    [0, 1].iter().all(|&k| points.iter().any(|p| p[k] <= by) && points.iter().any(|p| p[k] >= -by))
}

// Whether the origin is in `area`, filled nonzero, or within `edge` of its edge.
fn holds_origin(area: &Path, edge: f64) -> bool {
    let (mut winding, mut from, mut start) = (0, [0.0; 2], [0.0; 2]);
    let mut on_edge = false;
    let mut side = |from: [f64; 2], to: [f64; 2]| {
        let turn = from[0] * to[1] - from[1] * to[0];
        if from[1] <= 0.0 && to[1] > 0.0 && turn > 0.0 {
            winding += 1;
        } else if from[1] > 0.0 && to[1] <= 0.0 && turn < 0.0 {
            winding -= 1;
        }
        on_edge |= crate::svg_geometry::distance_to_segment([0.0; 2], from, to) <= edge;
    };
    let point = |p: Point| [f64::from(p.x), f64::from(p.y)];
    for segment in area.segments() {
        match segment {
            PathSegment::MoveTo(p) => {
                // (…the stroker closes each contour it makes)
                from = point(p);
                start = from;
            }
            PathSegment::LineTo(p) => {
                side(from, point(p));
                from = point(p);
            }
            PathSegment::QuadTo(c, p) => {
                let (a, c, p) = (from, point(c), point(p));
                // (…no other than a line from end to end, to a point out of its hull)
                if !hull_holds_origin(&[a, c, p], edge) {
                    side(a, p);
                    from = p;
                    continue;
                }
                // (…steps enough that a side strays a quarter of `edge` from the curve)
                let bend = (a[0] - 2.0 * c[0] + p[0]).hypot(a[1] - 2.0 * c[1] + p[1]);
                let steps = (bend / edge).sqrt().ceil().clamp(1.0, 256.0);
                for i in 1..=steps as usize {
                    let (t, u) = (i as f64 / steps, 1.0 - i as f64 / steps);
                    let to = [0, 1].map(|k| u * u * a[k] + 2.0 * u * t * c[k] + t * t * p[k]);
                    side(from, to);
                    from = to;
                }
            }
            // (…which no stroker makes)
            PathSegment::CubicTo(_, _, p) => {
                side(from, point(p));
                from = point(p);
            }
            PathSegment::Close => {
                side(from, start);
                from = start;
            }
        }
    }
    winding != 0 || on_edge
}

#[cfg(test)]
mod tests {
    use super::*;

    // (…the work a hit makes: a path of thousands of segments is stroked where the point is)
    #[test]
    fn what_is_near_is_stroked() {
        let zigzag = |closed: bool| {
            let mut path = PathBuilder::new();
            path.move_to(-2000.0, 5.0);
            (0..4000).for_each(|i| path.line_to(i as f32 - 1999.0, if i % 2 == 0 { -5.0 } else { 5.0 }));
            if closed {
                path.close();
            }
            path.finish().unwrap()
        };
        let near = near_origin(&zigzag(false), 2.0).unwrap();
        assert!((2..8).contains(&near.len()), "{}", near.len());
        assert!(near_origin(&zigzag(false).transform(resvg::tiny_skia::Transform::from_translate(0.0, 50.0)).unwrap(), 2.0).is_none());
        // (…the side that closes it at 5 from the point: beside what it was, one run more)
        assert_eq!(near_origin(&zigzag(true), 5.5).unwrap().segments().filter(|s| matches!(s, PathSegment::MoveTo(_))).count(), 2);
    }
    // (…a run through a closed contour's start is one, its join there kept; one that is near all along is closed still)
    #[test]
    fn a_closed_contour_goes_on_through_its_start() {
        let mut square = PathBuilder::new();
        square.move_to(0.0, 0.0);
        [(90.0, 0.0), (90.0, 90.0), (0.0, 90.0)].iter().for_each(|&(x, y)| square.line_to(x, y));
        square.close();
        let square = square.finish().unwrap();
        let corner: Vec<_> = near_origin(&square, 1.0).unwrap().segments().collect();
        let to = |x, y| Point::from_xy(x, y);
        assert_eq!(corner, [PathSegment::MoveTo(to(0.0, 90.0)), PathSegment::LineTo(to(0.0, 0.0)), PathSegment::LineTo(to(90.0, 0.0))]);
        assert!(matches!(near_origin(&square, 200.0).unwrap().segments().last(), Some(PathSegment::Close)));
    }
    #[test]
    fn a_curve_is_near_where_it_goes() {
        let curve = |c1: (f32, f32), c2: (f32, f32), p: (f32, f32), reach| comes_near(Point::from_xy(-50.0, 0.0), &PathSegment::CubicTo(Point::from(c1), Point::from(c2), Point::from(p)), reach);
        // (…its top at 75, under its control points' 100)
        assert!(curve((-50.0, 100.0), (50.0, 100.0), (50.0, 0.0), 75.0));
        assert!(!curve((-50.0, 100.0), (50.0, 100.0), (50.0, 0.0), 49.0));
        assert!(!curve((-50.0, 400.0), (50.0, 400.0), (50.0, 0.0), 30.0));
    }
}

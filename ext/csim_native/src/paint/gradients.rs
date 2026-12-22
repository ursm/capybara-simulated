// A CSS gradient (CSS Images 4 §3) over a box of some size: the line, the ellipse or the turn its colours run along, and
// its stops as the canvas's rasteriser interpolates them (canvas.rs `Paint::Gradient`), premultiplied in sRGB — those of
// another colour space, or past a transition hint, as many stops between as show none.

use style::color::mix::{mix_many, ColorInterpolationMethod, ColorMixItem};
use style::color::{AbsoluteColor, ColorSpace};
use style::properties::ComputedValues;
use style::values::computed::image::{Gradient as CssGradient, LineDirection};
use style::values::computed::{AngleOrPercentage, Color as CssColor, Length, LengthPercentage, Position};
use style::values::generics::image::{Circle, Ellipse, EndingShape, GenericGradientItem, GradientCompatMode, GradientFlags, ShapeExtent};
use style::values::specified::position::{HorizontalPositionKeyword, VerticalPositionKeyword};

use crate::canvas::{Gradient, Stop};

// How many stops stand for the colours between two where the sRGB line between them does not.
const BETWEEN: usize = 24;

// The gradient of an element of style `s` over a box `[w, h]`, whether it repeats, and its stops: None for one that paints
// nothing.
pub(super) fn gradient(gradient: &CssGradient, s: &ComputedValues, size: [f64; 2]) -> Option<(Gradient, Vec<Stop>, bool)> {
    let (kind, stops, repeats) = run(gradient, s, size)?;
    match (stops.first(), stops.last()) {
        (Some(first), Some(last)) if repeats && last.offset <= first.offset => Some((kind, vec![average(&stops)], false)),
        _ => Some((kind, stops, repeats)),
    }
}
// The one colour of a repeating gradient whose first and last stops are at one place (§3.6): the average of its stops'
// colours, spaced equally between the two.
fn average(stops: &[Stop]) -> Stop {
    let last = stops.len() - 1;
    let share = |k: usize| if last == 0 { 1.0 } else if k == 0 || k == last { 0.5 / last as f64 } else { 1.0 / last as f64 };
    let sum = |of: &dyn Fn(&Stop) -> f64| stops.iter().enumerate().map(|(k, stop)| share(k) * of(stop)).sum::<f64>();
    let a = sum(&|stop| stop.a);
    let mean = |of: &dyn Fn(&Stop) -> f64| if a > 0.0 { sum(&|stop| of(stop) * stop.a) / a } else { 0.0 };
    Stop { offset: stops[0].offset, r: mean(&|stop| stop.r), g: mean(&|stop| stop.g), b: mean(&|stop| stop.b), a }
}
fn run(gradient: &CssGradient, s: &ComputedValues, [w, h]: [f64; 2]) -> Option<(Gradient, Vec<Stop>, bool)> {
    match gradient {
        CssGradient::Linear { direction, color_interpolation_method, items, flags, compat_mode } => {
            let (dx, dy) = line(direction, *compat_mode, [w, h]);
            let length = (w * dx).abs() + (h * dy).abs();
            let (dx, dy) = (dx * length, dy * length);
            let kind = Gradient::Linear { x0: (w - dx) / 2.0, y0: (h - dy) / 2.0, dx, dy, len2: length * length };
            let repeats = flags.contains(GradientFlags::REPEATING);
            (length > 0.0).then(|| (kind, stops(items, s, *color_interpolation_method, |at| along(at, length)), repeats))
        }
        CssGradient::Radial { shape, position, color_interpolation_method, items, flags, .. } => {
            let [x, y] = point(position, [w, h]);
            // (…of no size: "an arbitrary very small number greater than zero", §3.2.3)
            let [rx, ry] = radii(shape, [x, y], [w, h]).map(|r| r.max(1e-5));
            let repeats = flags.contains(GradientFlags::REPEATING);
            Some((Gradient::Ellipse { x, y, rx, ry }, stops(items, s, *color_interpolation_method, |at| along(at, rx)), repeats))
        }
        CssGradient::Conic { angle, position, color_interpolation_method, items, flags } => {
            let [x, y] = point(position, [w, h]);
            let turn = |at: &AngleOrPercentage| match at {
                AngleOrPercentage::Percentage(p) => f64::from(p.0),
                AngleOrPercentage::Angle(a) => f64::from(a.degrees()) / 360.0,
            };
            let kind = Gradient::Conic { a0: f64::from(angle.degrees() - 90.0).to_radians(), x, y };
            Some((kind, stops(items, s, *color_interpolation_method, turn), flags.contains(GradientFlags::REPEATING)))
        }
    }
}

fn along(at: &LengthPercentage, length: f64) -> f64 {
    f64::from(at.resolve(Length::new(length as f32)).px()) / length
}
fn point(position: &Position, [w, h]: [f64; 2]) -> [f64; 2] {
    [along(&position.horizontal, w.max(f64::MIN_POSITIVE)) * w, along(&position.vertical, h.max(f64::MIN_POSITIVE)) * h]
}

// The direction of a linear gradient's line, a unit vector: to a corner, the one at right angles to the line between the
// two corners beside it once the box is made square (§3.1.1) — and a prefixed one's from where its keywords say, its angles
// counted from the right, against the clock.
fn line(direction: &LineDirection, compat: GradientCompatMode, [w, h]: [f64; 2]) -> (f64, f64) {
    let across = |x: HorizontalPositionKeyword| if x == HorizontalPositionKeyword::Right { 1.0 } else { -1.0 };
    let down = |y: VerticalPositionKeyword| if y == VerticalPositionKeyword::Bottom { 1.0 } else { -1.0 };
    let modern = compat == GradientCompatMode::Modern;
    let to = |x: f64, y: f64| {
        let length = x.hypot(y).max(f64::MIN_POSITIVE);
        if modern { (x / length, y / length) } else { (-x / length, -y / length) }
    };
    match *direction {
        LineDirection::Angle(angle) => {
            let degrees = f64::from(angle.degrees());
            let radians = if modern { degrees } else { 90.0 - degrees }.to_radians();
            (radians.sin(), -radians.cos())
        }
        LineDirection::Horizontal(x) => to(across(x), 0.0),
        LineDirection::Vertical(y) => to(0.0, down(y)),
        LineDirection::Corner(x, y) => to(across(x) * h, down(y) * w),
    }
}

// A radial gradient's ending shape about its centre, as its two radii (§3.2.1).
fn radii(shape: &EndingShape<style::values::computed::NonNegativeLength, style::values::computed::NonNegativeLengthPercentage>, [x, y]: [f64; 2], [w, h]: [f64; 2]) -> [f64; 2] {
    let (left, right, top, bottom) = (x.abs(), (w - x).abs(), y.abs(), (h - y).abs());
    let nearest = [left.min(right), top.min(bottom)];
    let farthest = [left.max(right), top.max(bottom)];
    match shape {
        EndingShape::Circle(Circle::Radius(r)) => [f64::from(r.0.px()); 2],
        EndingShape::Circle(Circle::Extent(extent)) => {
            let r = match extent {
                ShapeExtent::ClosestSide | ShapeExtent::Contain => nearest[0].min(nearest[1]),
                ShapeExtent::FarthestSide => farthest[0].max(farthest[1]),
                ShapeExtent::ClosestCorner => nearest[0].hypot(nearest[1]),
                ShapeExtent::FarthestCorner | ShapeExtent::Cover => farthest[0].hypot(farthest[1]),
            };
            [r, r]
        }
        EndingShape::Ellipse(Ellipse::Radii(rx, ry)) => [f64::from(rx.0.resolve(Length::new(w as f32)).px()), f64::from(ry.0.resolve(Length::new(h as f32)).px())],
        // (…to a corner: the ratio of the one to the same sides, through it)
        EndingShape::Ellipse(Ellipse::Extent(extent)) => match extent {
            ShapeExtent::ClosestSide | ShapeExtent::Contain => nearest,
            ShapeExtent::FarthestSide => farthest,
            ShapeExtent::ClosestCorner => nearest.map(|r| r * std::f64::consts::SQRT_2),
            ShapeExtent::FarthestCorner | ShapeExtent::Cover => farthest.map(|r| r * std::f64::consts::SQRT_2),
        },
    }
}

// The stops, each `offset` along the gradient where it says: those that do not, "fixed up" as §3.4.3 has it — the first at
// the start, the last at the end, none before the one it follows, the rest spaced between those around them.
fn stops<T>(items: &[GenericGradientItem<CssColor, T>], s: &ComputedValues, method: ColorInterpolationMethod, offset: impl Fn(&T) -> f64) -> Vec<Stop> {
    // (…a hint, which has no colour, among them)
    let mut at: Vec<(Option<AbsoluteColor>, Option<f64>)> = items
        .iter()
        .map(|item| match item {
            GenericGradientItem::SimpleColorStop(color) => (Some(s.resolve_color(color)), None),
            GenericGradientItem::ComplexColorStop { color, position } => (Some(s.resolve_color(color)), Some(offset(position))),
            GenericGradientItem::InterpolationHint(position) => (None, Some(offset(position))),
        })
        .collect();
    let (Some(first), true) = (at.first_mut(), items.len() > 0) else { return Vec::new() };
    first.1.get_or_insert(0.0);
    if let Some(last) = at.last_mut() {
        last.1.get_or_insert(1.0);
    }
    let mut most = f64::NEG_INFINITY;
    for position in at.iter_mut().filter_map(|(_, position)| position.as_mut()) {
        most = most.max(*position);
        *position = most;
    }
    let mut known = 0;
    for i in 1..at.len() {
        let Some(end) = at[i].1 else { continue };
        let start = at[known].1.unwrap_or(0.0);
        for k in known + 1..i {
            at[k].1 = Some(start + (end - start) * (k - known) as f64 / (i - known) as f64);
        }
        known = i;
    }
    let mut out: Vec<Stop> = Vec::new();
    let mut last: Option<(AbsoluteColor, f64)> = None;
    let mut hint = None;
    for (color, position) in at {
        let position = position.unwrap_or(0.0);
        let Some(color) = color else {
            hint = Some(position);
            continue;
        };
        if let Some((from, start)) = last.filter(|&(_, start)| position > start) {
            // (…how far to the next colour a point `t` of the way is: "C = P ^ (log(0.5) / log(H))", §3.4.3)
            let middle = hint.map(|h| ((h - start) / (position - start)).clamp(0.0, 1.0)).filter(|h| (h - 0.5).abs() > 1e-6);
            let curved = |t: f64| match middle {
                Some(h) if h <= 0.0 => 1.0,
                Some(h) if h >= 1.0 => 0.0,
                Some(h) => t.powf(0.5f64.ln() / h.ln()),
                None => t,
            };
            if middle.is_some() || method.space != ColorSpace::Srgb {
                for k in 1..BETWEEN {
                    let t = k as f64 / BETWEEN as f64;
                    let share = curved(t) as f32;
                    out.push(stop(start + (position - start) * t, &mixed(method, [(from, 1.0 - share), (color, share)])));
                }
            }
        }
        hint = None;
        out.push(stop(position, &color));
        last = Some((color, position));
    }
    out
}
fn stop(offset: f64, color: &AbsoluteColor) -> Stop {
    let srgb = color.to_color_space(ColorSpace::Srgb);
    let [r, g, b, a] = srgb.raw_components().map(f64::from);
    let byte = |c: f64| c.clamp(0.0, 1.0) * 255.0;
    Stop { offset, r: byte(r), g: byte(g), b: byte(b), a: a.clamp(0.0, 1.0) }
}
fn mixed(method: ColorInterpolationMethod, colors: [(AbsoluteColor, f32); 2]) -> AbsoluteColor {
    mix_many(method, colors.map(|(color, share)| ColorMixItem::new(color, share)), style::values::generics::color::ColorMixFlags::empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeating_gradient_of_no_length_is_its_average() {
        let stop = |r: f64, b: f64, a: f64| Stop { offset: 0.5, r, g: 0.0, b, a };
        let of = |stops: &[Stop]| { let s = average(stops); [s.r, s.b, s.a] };
        assert_eq!(of(&[stop(255.0, 0.0, 1.0), stop(0.0, 255.0, 1.0)]), [127.5, 127.5, 1.0]);
        assert_eq!(of(&[stop(200.0, 0.0, 1.0), stop(0.0, 200.0, 1.0), stop(200.0, 0.0, 1.0)]), [100.0, 100.0, 1.0]);
        // (…premultiplied)
        assert_eq!(of(&[stop(200.0, 0.0, 1.0), stop(0.0, 200.0, 0.0)]), [200.0, 0.0, 0.5]);
    }
}

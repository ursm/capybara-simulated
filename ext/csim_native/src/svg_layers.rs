// How large a picture the renderer has to draw an SVG document on for none of it to be lost. It draws an isolated group — one
// with a filter, an opacity, a clip, a mask — on a layer of its own, which it cuts to five times the picture's size, from
// twice that before the corner of the layer the group is in: so a filter that brings in what is far out of the picture, and
// one in the layers of others that begin far left of it or above it, lose what shows. Followed here as the renderer does it,
// for the picture to be larger where, and only where, something is lost.
use resvg::usvg::{
    self,
    filter::{CompositeOperator, Input, Kind},
    tiny_skia_path::Transform,
};
use rustc_hash::FxHashMap;

use crate::deep_stack::on_deep_stack;

// `[left, top, right, bottom]`, in pixels from the picture's corner.
type Rect = [f64; 4];

// The most pixels a picture is made larger by each way.
const MOST_PAST: f64 = 1024.0;

// The pixels past the right and the bottom of the `size` ones of `tree` from `at` on that it is drawn on.
pub(crate) fn past(tree: &usvg::Tree, at: [f64; 2], size: [u32; 2]) -> [u32; 2] {
    let mut layers = Layers { at, inks: Vec::new() };
    if !layers.ink(tree.root()).1 {
        return [0; 2];
    }
    let size = size.map(f64::from);
    let mut past = [0.0f64; 2];
    loop {
        let on = [size[0] + past[0], size[1] + past[1]];
        let lost = layers.lost(tree.root(), &mut 0, [0.0, 0.0, size[0], size[1]], [0.0; 2], on);
        if lost == [false; 2] {
            return past.map(|past| past as u32);
        }
        for k in [0, 1] {
            if lost[k] {
                past[k] = (past[k] + on[k] / 4.0 + 16.0).ceil();
                // (…something of it lost whatever the size: no larger for nothing)
                if past[k] > MOST_PAST {
                    return [0; 2];
                }
            }
        }
    }
}

// The region, `[x, y, width, height]` of the user space it is in, that is enough for each filter of `tree` whose id starts with
// `prefix`: what of its own there is something in — what the groups it filters paint on, and as far round that as it spreads it.
pub(crate) fn inked(tree: &usvg::Tree, prefix: &str) -> FxHashMap<String, [f64; 4]> {
    let named = |filter: &usvg::filter::Filter| filter.id().starts_with(prefix);
    let mut regions = FxHashMap::default();
    if !tree.filters().iter().any(|filter| named(filter)) {
        return regions;
    }
    let mut painted: FxHashMap<String, Rect> = FxHashMap::default();
    let mut of = |root: &usvg::Group| {
        let mut layers = Layers { at: [0.0; 2], inks: Vec::new() };
        layers.ink(root);
        layers.painted(root, &mut 0, &mut |group, filter, ink| {
            let Some(back) = Some(filter).filter(|filter| named(filter)).and_then(|_| group.abs_transform().invert()) else { return };
            // (…a tenth of it more, as it goes on by default, and the pixels a resource is drawn smaller by or rounded to)
            let [dx, dy] = [0, 1].map(|k| (ink[k + 2] - ink[k]) / 10.0 + 2.0);
            let r = mapped(back, [ink[0] - dx, ink[1] - dy, ink[2] + dx, ink[3] + dy]);
            painted.entry(filter.id().to_owned()).and_modify(|all| *all = union(*all, r)).or_insert(r);
        });
    };
    of(tree.root());
    tree.patterns().iter().for_each(|pattern| of(pattern.root()));
    tree.masks().iter().for_each(|mask| of(mask.root()));
    for filter in tree.filters() {
        let images = filter.primitives().iter().filter_map(|p| if let Kind::Image(image) = p.kind() { Some(image) } else { None });
        images.for_each(|image| of(image.root()));
    }
    for filter in tree.filters().iter().filter(|filter| named(filter)) {
        let r = filter.rect();
        let own = [r.left(), r.top(), r.right(), r.bottom()].map(f64::from);
        // (…one with nothing in it still one, that its group is what it was to the boxes of those it is in)
        let nothing = [own[0], own[1], own[0] + (own[2] - own[0]) / 1000.0, own[1] + (own[3] - own[1]) / 1000.0];
        let [left, top, right, bottom] = painted.get(filter.id()).and_then(|r| overlap(*r, own)).unwrap_or(nothing);
        regions.insert(filter.id().to_owned(), [left, top, right - left, bottom - top]);
    }
    regions
}

// The patterns of `tree` whose tile has more pixels than any image may, as one is drawn — the renderer draws all of it, whatever is
// shown of it — each with a tile of what is shown alone: None where that has as many.
pub(crate) fn oversized(tree: &usvg::Tree) -> FxHashMap<String, Option<Window>> {
    let mut over = FxHashMap::default();
    if !tree.patterns().is_empty() {
        let (w, h) = (f64::from(tree.size().width()), f64::from(tree.size().height()));
        // (…as far past the picture as a filter may bring what is there in from)
        tiles(tree.root(), Transform::identity(), [-MOST_PAST, -MOST_PAST, w + MOST_PAST, h + MOST_PAST], &mut over);
    }
    over.into_iter().map(|(id, tile)| (id, tile.window())).collect()
}
// A tile that stands in for a larger one: its corner and its size, and the corners of those of the larger that reach into it.
pub(crate) struct Window {
    pub(crate) at: [f64; 2],
    pub(crate) size: [f64; 2],
    pub(crate) corners: [Vec<f64>; 2],
}
// A pattern's tile, `[left, top, right, bottom]` in its own units, the largest scale it is drawn at, and what is shown of all it fills.
struct Tile {
    own: Rect,
    scale: [f32; 2],
    shown: Option<Rect>,
}
impl Tile {
    fn window(self) -> Option<Window> {
        // (…drawn all the same where none of it is shown)
        let shown = self.shown.unwrap_or([self.own[0], self.own[1], self.own[0], self.own[1]]);
        let along = |k: usize| {
            let (corner, whole, scale) = (self.own[k], self.own[k + 2] - self.own[k], f64::from(self.scale[k]));
            // (…in whole pixels, with two past it, for what is smoothed at its edge)
            let (from, to) = ((shown[k] * scale).floor() / scale - 2.0 / scale, (shown[k + 2] * scale).ceil() / scale + 2.0 / scale);
            if to - from >= whole {
                return (corner, whole, vec![corner]);
            }
            let first = ((from - corner) / whole).floor();
            (from, to - from, [first, first + 1.0].map(|n| corner + n * whole).into_iter().filter(|&corner| corner < to).collect())
        };
        let ((x, w, across), (y, h, down)) = (along(0), along(1));
        drawable([w as f32, h as f32], self.scale).then_some(Window { at: [x, y], size: [w, h], corners: [across, down] })
    }
}
fn drawable(size: [f32; 2], scale: [f32; 2]) -> bool {
    let [w, h] = [0, 1].map(|k| (size[k] * scale[k]).round() as u32);
    crate::image_decode::fits(w, h)
}
// …of those `group` and what it is masked and filtered with are painted with, under `m`, on a `canvas`.
fn tiles(group: &usvg::Group, m: Transform, canvas: Rect, over: &mut FxHashMap<String, Tile>) {
    let m = m.pre_concat(group.transform());
    for mask in std::iter::successors(group.mask(), |mask| mask.mask()) {
        on_deep_stack(|| tiles(mask.root(), m, canvas, over));
    }
    for primitive in group.filters().iter().flat_map(|filter| filter.primitives()) {
        if let Kind::Image(image) = primitive.kind() {
            on_deep_stack(|| tiles(image.root(), m, canvas, over));
        }
    }
    for child in group.children() {
        match child {
            usvg::Node::Group(group) => on_deep_stack(|| tiles(group, m, canvas, over)),
            usvg::Node::Path(path) => {
                let fill = path.fill().map(|fill| (fill.paint(), path.bounding_box()));
                let stroke = path.stroke().map(|stroke| (stroke.paint(), path.stroke_bounding_box()));
                for (paint, bounds) in fill.into_iter().chain(stroke) {
                    let usvg::Paint::Pattern(pattern) = paint else { continue };
                    let on = m.pre_concat(pattern.transform());
                    let (scale, rect) = (<[f32; 2]>::from(on.get_scale()), pattern.rect());
                    if drawable([rect.width(), rect.height()], scale) {
                        let tile = [f64::from(rect.width() * scale[0]), f64::from(rect.height() * scale[1])];
                        on_deep_stack(|| tiles(pattern.root(), Transform::from_scale(scale[0], scale[1]), [0.0, 0.0, tile[0], tile[1]], over));
                        continue;
                    }
                    let own = [rect.left(), rect.top(), rect.right(), rect.bottom()].map(f64::from);
                    let filled = mapped(m, [bounds.left(), bounds.top(), bounds.right(), bounds.bottom()].map(f64::from));
                    let shown = overlap(filled, canvas).and_then(|shown| Some(mapped(on.invert()?, shown)));
                    let tile = over.entry(pattern.id().to_owned()).or_insert(Tile { own, scale, shown });
                    tile.scale = [0, 1].map(|k| tile.scale[k].max(scale[k]));
                    tile.shown = match (tile.shown, shown) {
                        (Some(a), Some(b)) => Some(union(a, b)),
                        (a, b) => a.or(b),
                    };
                }
            }
            usvg::Node::Image(image) => {
                if let usvg::ImageKind::SVG(tree) = image.kind() {
                    on_deep_stack(|| tiles(tree.root(), m, canvas, over));
                }
            }
            usvg::Node::Text(_) => {}
        }
    }
}
// The bounds of `r` under `m`.
fn mapped(m: Transform, r: Rect) -> Rect {
    let m = [m.sx, m.ky, m.kx, m.sy, m.tx, m.ty].map(f64::from);
    let [x, y, w, h] = crate::paint::transformed_bounds(&m, [r[0], r[1], r[2] - r[0], r[3] - r[1]]);
    [x, y, x + w, y + h]
}

struct Layers {
    at: [f64; 2],
    // What each group of the tree paints on, in tree order: its content, and that filtered — with the number of the group after
    // the last in it.
    inks: Vec<(Option<Rect>, Option<Rect>, usize)>,
}
impl Layers {
    fn rect(&self, left: f32, top: f32, right: f32, bottom: f32) -> Rect {
        let [x, y] = self.at;
        [f64::from(left) - x, f64::from(top) - y, f64::from(right) - x, f64::from(bottom) - y]
    }
    // What `group` paints on, and whether there is an isolated group in it.
    fn ink(&mut self, group: &usvg::Group) -> (Option<Rect>, bool) {
        let number = self.inks.len();
        self.inks.push((None, None, 0));
        let (mut content, mut isolated): (Option<Rect>, bool) = (None, group.should_isolate());
        for child in group.children() {
            let ink = match child {
                usvg::Node::Group(group) => {
                    let (ink, within) = on_deep_stack(|| self.ink(group));
                    isolated |= within;
                    ink
                }
                child => {
                    let r = child.abs_stroke_bounding_box();
                    Some(self.rect(r.left(), r.top(), r.right(), r.bottom()))
                }
            };
            content = match (content, ink) {
                (Some(a), Some(b)) => Some(union(a, b)),
                (a, b) => a.or(b),
            };
        }
        let mut ink = content;
        for filter in group.filters() {
            let region = self.region(group, filter.rect());
            let Spread { from: [left, top, right, bottom], whole, fills } = Spread::of(group, filter);
            ink = if whole || fills { Some(region) } else { ink.and_then(|ink| overlap([ink[0] - right, ink[1] - bottom, ink[2] + left, ink[3] + top], region)) };
        }
        self.inks[number] = (content, ink, self.inks.len());
        (ink, isolated)
    }
    fn region(&self, group: &usvg::Group, r: usvg::NonZeroRect) -> Rect {
        r.transform(group.abs_transform()).map_or([0.0; 4], |r| self.rect(r.left(), r.top(), r.right(), r.bottom()))
    }
    // Tells `each` of every filter in `group`, the one `number`, that a group with something in it has, and what that paints on
    // through it.
    fn painted(&self, group: &usvg::Group, number: &mut usize, each: &mut impl FnMut(&usvg::Group, &usvg::filter::Filter, Rect)) {
        if let (_, Some(ink), _) = self.inks[*number] {
            group.filters().iter().for_each(|filter| each(group, filter, ink));
        }
        *number += 1;
        for child in group.children() {
            if let usvg::Node::Group(group) = child {
                on_deep_stack(|| self.painted(group, number, each));
            }
        }
    }
    // Whether, along each axis, something `needed` of what is in `group`, the one `number`, is lost, drawn on a layer whose
    // corner is `corner` for a picture of `on` pixels.
    fn lost(&self, group: &usvg::Group, number: &mut usize, needed: Rect, corner: [f64; 2], on: [f64; 2]) -> [bool; 2] {
        *number += 1;
        let mut lost = [false; 2];
        for child in group.children() {
            let usvg::Node::Group(group) = child else { continue };
            let (content, ink, next) = self.inks[*number];
            let mut within = |needed, corner| on_deep_stack(|| self.lost(group, number, needed, corner, on));
            let (mut needed, mut corner) = (needed, corner);
            if group.should_isolate() {
                let Some(shown) = ink.and_then(|ink| overlap(ink, needed)) else {
                    *number = next;
                    continue;
                };
                let r = group.abs_layer_bounding_box();
                let layer = self.rect(r.left(), r.top(), r.right(), r.bottom());
                needed = shown;
                for filter in group.filters().iter().rev() {
                    let region = self.region(group, filter.rect());
                    let Spread { from: [left, top, right, bottom], whole, .. } = Spread::of(group, filter);
                    let wide = if whole { region } else { [needed[0] - left, needed[1] - top, needed[2] + right, needed[3] + bottom] };
                    needed = overlap(wide, region).unwrap_or(needed);
                }
                // (…of the layer itself, what it shows and what of its content that is of)
                let drawn = content.and_then(|content| overlap(overlap(content, needed)?, layer));
                for k in [0, 1] {
                    let (from, to) = (corner[k] - 2.0 * on[k], corner[k] + 3.0 * on[k]);
                    lost[k] |= [Some(shown), drawn].iter().flatten().any(|r| r[k] < from - 1.0 || r[k + 2] > to + 1.0);
                    corner[k] = layer[k].floor().max(from);
                }
            }
            let inside = within(needed, corner);
            lost = [lost[0] || inside[0], lost[1] || inside[1]];
        }
        lost
    }
}
fn union(a: Rect, b: Rect) -> Rect {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}
fn overlap(a: Rect, b: Rect) -> Option<Rect> {
    let r = [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
    (r[2] > r[0] && r[3] > r[1]).then_some(r)
}

// What of its source a filter makes a pixel of: as far `from` it to its left, top, right and bottom, in pixels, or the `whole`
// of its region; and whether it paints where the source does not.
struct Spread {
    from: Rect,
    whole: bool,
    fills: bool,
}
impl Spread {
    fn of(group: &usvg::Group, filter: &usvg::filter::Filter) -> Spread {
        let (sx, sy) = group.abs_transform().get_scale();
        let mut spread = Spread { from: [0.0; 4], whole: false, fills: false };
        for (at, primitive) in filter.primitives().iter().enumerate() {
            let mut even = |x: f32, y: f32| {
                let (x, y) = (f64::from(x * sx).ceil(), f64::from(y * sy).ceil());
                spread.from = std::array::from_fn(|side| spread.from[side] + if side % 2 == 0 { x } else { y });
            };
            let blur = |x: f32, y: f32| (3.0 * x, 3.0 * y);
            match primitive.kind() {
                Kind::GaussianBlur(fe) => {
                    let (x, y) = blur(fe.std_dev_x().get(), fe.std_dev_y().get());
                    even(x, y);
                }
                Kind::DropShadow(fe) => {
                    let (x, y) = blur(fe.std_dev_x().get(), fe.std_dev_y().get());
                    even(x, y);
                    spread.offset(fe.dx() * sx, fe.dy() * sy);
                }
                Kind::Offset(fe) => spread.offset(fe.dx() * sx, fe.dy() * sy),
                Kind::Morphology(fe) => even(fe.radius_x().get(), fe.radius_y().get()),
                Kind::DisplacementMap(fe) => even(fe.scale() * fe.scale(), fe.scale() * fe.scale()),
                Kind::ConvolveMatrix(fe) => even(fe.matrix().columns() as f32 / sx, fe.matrix().rows() as f32 / sy),
                // (…one of the whole region repeats nothing)
                Kind::Tile(fe) => {
                    let of = made(filter, at, fe.input()).map_or(filter.rect(), |of| filter.primitives()[of].rect());
                    let all = filter.rect();
                    spread.whole |= of.left() > all.left() || of.top() > all.top() || of.right() < all.right() || of.bottom() < all.bottom();
                }
                _ => {}
            }
        }
        spread.fills = fills(filter);
        spread
    }
    fn offset(&mut self, dx: f32, dy: f32) {
        let (dx, dy) = (f64::from(dx), f64::from(dy));
        let by = [dx.max(0.0), dy.max(0.0), (-dx).max(0.0), (-dy).max(0.0)];
        self.from = std::array::from_fn(|side| self.from[side] + by[side]);
    }
}
// Which primitive of `filter` made the `input` of the one at `at`: None where it is the source.
fn made(filter: &usvg::filter::Filter, at: usize, input: &Input) -> Option<usize> {
    let Input::Reference(name) = input else { return None };
    filter.primitives()[..at].iter().rposition(|primitive| primitive.result() == name)
}
// Whether `filter` paints where its source does not: its last primitive's result does, by its own doing or its inputs'.
fn fills(filter: &usvg::filter::Filter) -> bool {
    let mut results: Vec<bool> = Vec::new();
    for (at, primitive) in filter.primitives().iter().enumerate() {
        let of = |input: &Input| made(filter, at, input).is_some_and(|of| results[of]);
        let fills = match primitive.kind() {
            Kind::Flood(fe) => fe.opacity().get() > 0.0,
            Kind::Image(_) | Kind::Turbulence(_) | Kind::DiffuseLighting(_) | Kind::SpecularLighting(_) => true,
            Kind::Composite(fe) => {
                let (a, b) = (of(fe.input1()), of(fe.input2()));
                match fe.operator() {
                    CompositeOperator::In => a && b,
                    CompositeOperator::Out => a,
                    CompositeOperator::Atop => b,
                    CompositeOperator::Over | CompositeOperator::Xor => a || b,
                    CompositeOperator::Arithmetic { k4, .. } => a || b || k4 != 0.0,
                }
            }
            Kind::ColorMatrix(fe) => of(fe.input()) || matches!(fe.kind(), usvg::filter::ColorMatrixKind::Matrix(m) if m.last().is_some_and(|&alpha| alpha != 0.0)),
            Kind::ComponentTransfer(fe) => of(fe.input()) || !matches!(fe.func_a(), usvg::filter::TransferFunction::Identity),
            Kind::ConvolveMatrix(fe) => of(fe.input()) || fe.bias() != 0.0,
            Kind::Blend(fe) => of(fe.input1()) || of(fe.input2()),
            Kind::Merge(fe) => fe.inputs().iter().any(of),
            Kind::DisplacementMap(fe) => of(fe.input1()) || of(fe.input2()),
            Kind::GaussianBlur(fe) => of(fe.input()),
            Kind::DropShadow(fe) => of(fe.input()),
            Kind::Offset(fe) => of(fe.input()),
            Kind::Morphology(fe) => of(fe.input()),
            Kind::Tile(fe) => of(fe.input()),
        };
        results.push(fills);
    }
    results.last().is_some_and(|&fills| fills)
}

#[cfg(test)]
mod tests {
    use super::*;

    // …of a 100 × 100 picture of `content`, whose filter `f` is of `primitives` in a region wider than any picture.
    fn past_of(primitives: &str, content: &str) -> [u32; 2] {
        let region = r#"filterUnits="userSpaceOnUse" x="-9999" y="-9999" width="20000" height="20000""#;
        let text = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><filter id="f" {region}>{primitives}</filter>{content}</svg>"#);
        past(&usvg::Tree::from_str(&text, &usvg::Options::default()).unwrap(), [0.0; 2], [100; 2])
    }
    const RECT: &str = r#"<rect x="20" y="20" width="30" height="30"/>"#;

    #[test]
    fn a_picture_is_no_larger_for_a_region_with_nothing_far_out_in_it() {
        let filtered = |content: &str| format!(r#"<g filter="url(#f)">{content}</g>"#);
        for primitives in [r#"<feMorphology operator="dilate" radius="5"/>"#, r#"<feGaussianBlur stdDeviation="9"/>"#, "<feTile/>", r#"<feOffset dx="-90"/>"#] {
            assert_eq!(past_of(primitives, RECT), [0; 2]);
            assert_eq!(past_of(primitives, &filtered(RECT)), [0; 2], "{primitives}");
            assert_eq!(past_of(primitives, &filtered(&filtered(RECT))), [0; 2], "{primitives} twice");
        }
    }

    #[test]
    fn a_picture_is_larger_the_way_something_far_out_is_brought_in_from() {
        let moved = |by: &str, x: i32| past_of(&format!("<feOffset {by}/>"), &format!(r#"<g filter="url(#f)"><rect x="{x}" y="20" width="30" height="30"/></g>"#));
        let [across, down] = moved(r#"dx="-400""#, 420);
        assert!((50..=200).contains(&across), "{across}");
        assert_eq!(down, 0);
        // (…and of what stays out of it, none)
        assert_eq!(moved(r#"dx="-400""#, 900), [0; 2]);
        // (…more than a picture is drawn on for)
        assert_eq!(moved(r#"dx="-9000""#, 9020), [0; 2]);
    }
}

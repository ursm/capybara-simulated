// The FLOAT AREA a `shape-outside` gives a float (CSS Shapes 1): the lines beside it run up to its shape, not to its margin
// box — a basic shape, one of its boxes with its corners round, or the opaque pixels of an image — grown by its
// `shape-margin` and clipped to that margin box. Only lines see it: where the float goes, what it pushes and what `clear` does
// are its margin box's (§6.1: "float positioning and stacking are not affected"), and so is a box beside it that starts a
// formatting context of its own (CSS 2 §9.5; Chrome, where Firefox has that one go by the shape).
//
// The walk says which float has a shape, by a number its record carries (`Input::shape`), and keeps what the shape is made of
// here: its style, and the image it names. The layout, which knows how large the float is, asks for the area (`FloatShape::area`).
// An area is made once a size, so two layouts of the same float have the same one (`FloatItem::same`).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use rustc_hash::FxHashMap;

use crate::canvas_path::Ring;
use crate::clip_path::{insets, outline, reference_box, unit};
use crate::dom::{NodeId, RealmArena};
use crate::image_decode::Bitmap;
use crate::layout::Input;
use crate::paint::{Opaque, ShapePicture};
use crate::svg_image::Vector;
use crate::svg_geometry::{Outline, Shape};
use crate::writing_modes::{is_vertical, physical_sides, WM_SIDEWAYS_LR, WM_SIDEWAYS_RL, WM_VERTICAL_RL};
use style::properties::ComputedValues;
use style::values::computed::basic_shape::ShapeOutside;
use style::values::computed::Length;
use style::values::generics::basic_shape::ShapeGeometryBox;

// What a float's shape is made of.
pub(crate) struct FloatShape {
    pub(crate) id: u32,
    style: style::servo_arc::Arc<ComputedValues>,
    // …the image it names, one with a picture of its own.
    picture: Option<ShapePicture>,
    // The writing mode of the flow the float is in, whose frame the area is in.
    outer: u8,
    // The area last made, and of which size — none for one that holds nothing.
    made: RefCell<Option<(Made, Option<Rc<Area>>)>>,
    // …and the pictures drawn of an SVG image, each at a size.
    drawn: RefCell<Vec<([f64; 2], Option<Arc<Bitmap>>)>>,
}
// The float's margin box, its border box in it, its edges (padding, border, margin: `clip_path::insets`), all physical, and its
// `shape-margin`: to the bit.
#[derive(Clone, Copy, PartialEq)]
struct Made([u64; 17]);

thread_local! {
    static SHAPES: RefCell<FxHashMap<u32, Weak<FloatShape>>> = RefCell::default();
    static LAST_ID: Cell<u32> = const { Cell::new(0) };
    // The SVG images a layout asked for the pixels of and which had none at that size yet: only what has a V8 scope can draw one
    // (`draw_wanted`).
    static WANTED: RefCell<Vec<(Rc<FloatShape>, Arc<Vector>, [f64; 2])>> = const { RefCell::new(Vec::new()) };
}

// The shapes of a document's floats, each for as long as what makes it stays.
#[derive(Default)]
pub(crate) struct FloatShapes(FxHashMap<NodeId, Rc<FloatShape>>);
impl FloatShapes {
    // The number of the shape of the float `id` of style `style`, in a flow of writing mode `outer`: 0 for one with none, or whose
    // image has not come or is none.
    pub(crate) fn of(arena: &RealmArena, id: NodeId, style: &style::servo_arc::Arc<ComputedValues>, outer: u8) -> u32 {
        let picture = match &style.get_box().shape_outside {
            ShapeOutside::None => return 0,
            ShapeOutside::Image(image) => match ShapePicture::of(arena, image) {
                Some(picture) => Some(picture),
                None => return 0,
            },
            _ => None,
        };
        let shapes = &mut arena.float_shapes.borrow_mut().0;
        if let Some(had) = shapes.get(&id).filter(|had| had.outer == outer && same_picture(&had.picture, &picture) && same_style(&had.style, style)) {
            return had.id;
        }
        // (…those of nodes no more, let go as they come to be as many as the rest)
        if shapes.len() == shapes.capacity() {
            shapes.retain(|&id, _| arena.get(id).is_some());
        }
        let number = LAST_ID.with(|last| {
            last.set(last.get().wrapping_add(1).max(1));
            last.get()
        });
        let shape = Rc::new(FloatShape { id: number, style: style.clone(), picture, outer, made: RefCell::default(), drawn: RefCell::default() });
        SHAPES.with(|all| {
            let all = &mut *all.borrow_mut();
            if all.len() == all.capacity() {
                all.retain(|_, shape| shape.strong_count() > 0);
            }
            all.insert(number, Rc::downgrade(&shape));
        });
        shapes.insert(id, shape);
        number
    }
}
fn same_picture(a: &Option<ShapePicture>, b: &Option<ShapePicture>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.same(b),
        (a, b) => a.is_none() && b.is_none(),
    }
}
// Whether two styles make the same shape of a float of one size.
fn same_style(a: &style::servo_arc::Arc<ComputedValues>, b: &style::servo_arc::Arc<ComputedValues>) -> bool {
    if style::servo_arc::Arc::ptr_eq(a, b) {
        return true;
    }
    let (ab, bb) = (a.get_box(), b.get_box());
    let radii = |s: &ComputedValues| {
        let b = s.get_border();
        [b.clone_border_top_left_radius(), b.clone_border_top_right_radius(), b.clone_border_bottom_right_radius(), b.clone_border_bottom_left_radius()]
    };
    ab.shape_outside == bb.shape_outside
        && ab.shape_margin == bb.shape_margin
        && ab.shape_image_threshold == bb.shape_image_threshold
        && a.effective_zoom == b.effective_zoom
        // (…a gradient's colours by the element's own)
        && a.get_inherited_text().color == b.get_inherited_text().color
        && radii(a) == radii(b)
}

// The area of the float whose record is `cn`, its border box `[w, h]` in the flow it is in, whose content is `room` along
// its lines: None where it has no shape. `Some(None)` is a shape that holds nothing.
pub(crate) fn area(cn: &Input, border: [f64; 2], room: f64) -> Option<Option<Rc<Area>>> {
    if cn.shape == 0 {
        return None;
    }
    let shape = SHAPES.with(|all| all.borrow().get(&cn.shape).and_then(Weak::upgrade))?;
    FloatShape::area(&shape, cn, border, room)
}
impl FloatShape {
    fn area(self: &Rc<Self>, cn: &Input, [w, h]: [f64; 2], room: f64) -> Option<Option<Rc<Area>>> {
        let margin = physical_sides(self.outer, [cn.mt, cn.mr, cn.mb, cn.ml].map(Input::m));
        let [padding, border] = [[cn.pt, cn.pr, cn.pb, cn.pl], [cn.bt, cn.br, cn.bb, cn.bl]].map(|sides| physical_sides(cn.wm, sides));
        let [w, h] = if is_vertical(self.outer) { [h, w] } else { [w, h] };
        let grown = f64::from(self.style.get_box().shape_margin.0.resolve(Length::new(room as f32)).px());
        let edges: [f64; 12] = std::array::from_fn(|k| [padding, border, margin][k / 4][k % 4]);
        let mut key = [0; 17];
        for (at, v) in key.iter_mut().zip([w, h, grown].into_iter().chain(edges)) {
            *at = v.to_bits();
        }
        let key = Made(key);
        if let Some((_, area)) = self.made.borrow().as_ref().filter(|(made, _)| *made == key) {
            return Some(area.clone());
        }
        // (…in the margin box, from its corner)
        let margin_box = [margin[3] + w + margin[1], margin[0] + h + margin[2]];
        let frame = Frame { wm: self.outer, size: margin_box };
        let within = [margin[3], margin[0], w, h];
        let held = match &self.style.get_box().shape_outside {
            ShapeOutside::None => return None,
            ShapeOutside::Box(of) => {
                let (rect, corners) = reference_box(&self.style, within, edges, ShapeGeometryBox::ShapeBox(*of));
                Held::Rings(Shape::rounded(rect, corners).rings())
            }
            ShapeOutside::Shape(shape, of) => {
                let ([x, y, w, h], _) = reference_box(&self.style, within, edges, ShapeGeometryBox::ShapeBox(*of));
                let unit = unit(shape, &self.style);
                let (outline, _) = outline(shape, [w, h], [w / 2.0, h / 2.0]);
                let rings = match outline {
                    // (…one of no size too, whose edges a `shape-margin` grows)
                    Outline::Ellipse([cx, cy, rx, ry]) if !(rx > 0.0 && ry > 0.0) => vec![vec![(cx - rx, cy - ry), (cx + rx, cy + ry)]],
                    outline => outline.shape().rings(),
                };
                Held::Rings(rings.into_iter().map(|ring| ring.into_iter().map(|(px, py)| (px * unit + x, py * unit + y)).collect()).collect())
            }
            ShapeOutside::Image(_) => {
                let [top, right, bottom, left] = insets(edges, ShapeGeometryBox::FillBox);
                let size = [(w - left - right).max(0.0), (h - top - bottom).max(0.0)];
                let at = [margin[3] + left, margin[0] + top];
                match self.opaque(size)? {
                    Some(pixels) => Held::Pixels(pixels, at, size),
                    None => Held::Rings(Vec::new()),
                }
            }
        };
        let area = Area::of(held, &frame, grown).map(Rc::new);
        *self.made.borrow_mut() = Some((key, area.clone()));
        Some(area)
    }
    // Which pixels of its image, stretched over a content box of `size`, are more opaque than its `shape-image-threshold`: `Some(None)`
    // for one of nothing — and None for an SVG image's not drawn yet, which is asked for.
    fn opaque(self: &Rc<Self>, size: [f64; 2]) -> Option<Option<Opaque>> {
        let (picture, ShapeOutside::Image(image)) = (self.picture.as_ref()?, &self.style.get_box().shape_outside) else { return None };
        if size.contains(&0.0) {
            return Some(None);
        }
        let threshold = f64::from(self.style.get_box().shape_image_threshold);
        let Some(vector) = picture.vector() else { return Some(picture.opaque(image, &self.style, None, size, threshold)) };
        if let Some((_, drawn)) = self.drawn.borrow().iter().find(|(at, _)| *at == size) {
            return Some(drawn.as_ref().and_then(|drawn| picture.opaque(image, &self.style, Some(drawn), size, threshold)));
        }
        WANTED.with(|wanted| wanted.borrow_mut().push((self.clone(), vector.clone(), size)));
        None
    }
}
// Draws the SVG images the last layout went without: whether there were any, the layout to be made again with them.
pub(crate) fn draw_wanted(scope: &mut v8::PinScope<'_, '_>) -> bool {
    let wanted = WANTED.with(RefCell::take);
    for (shape, vector, size) in &wanted {
        let picture = vector.drawn(scope, *size, [1.0; 2]);
        let mut drawn = shape.drawn.borrow_mut();
        if drawn.len() == MOST_DRAWN {
            drawn.remove(0);
        }
        drawn.push((*size, picture));
    }
    !wanted.is_empty()
}
// …or goes without them for good, in a document no page holds (walk_ops.rs `lay_out_apart`).
pub(crate) fn forget_wanted() {
    WANTED.with(RefCell::take);
}

// The most pictures of an SVG image a float keeps, each of a size it was laid out at.
const MOST_DRAWN: usize = 8;

// What a shape holds, in the margin box as the page has it: rings, their edges — of a shape of no area too (§6.1: "the shape's
// edges are still used to define the float area") — or the pixels of an image, at their corner and as large as they are together.
enum Held {
    Rings(Vec<Ring>),
    Pixels(Opaque, [f64; 2], [f64; 2]),
}
// The frame of the flow the float is in, of the margin box of `size`, physical (writing_modes.rs).
struct Frame {
    wm: u8,
    size: [f64; 2],
}
impl Frame {
    fn point(&self, (x, y): (f64, f64)) -> [f64; 2] {
        let [w, h] = self.size;
        match self.wm {
            WM_VERTICAL_RL | WM_SIDEWAYS_RL => [y, w - x],
            WM_SIDEWAYS_LR => [h - y, x],
            wm if is_vertical(wm) => [y, x],
            _ => [x, y],
        }
    }
    // …its own size.
    fn logical(&self) -> [f64; 2] {
        let [w, h] = self.size;
        if is_vertical(self.wm) { [h, w] } else { [w, h] }
    }
}

// The area of a float in the frame of its flow, from the corner of its margin box, whose `width` it is clipped to. (A line that is
// partly beside the box meets what of the shape is above or below it too, which css-shapes-1 §6.1 clips: Chrome and Firefox.)
pub(crate) struct Area {
    width: f64,
    held: Extents,
    // What `between` last answered, the latest first: every word of a line asks of the same space, and so do the lines of the next
    // layout.
    answered: RefCell<Vec<([u64; 2], Option<[f64; 2]>)>>,
}
// The most answers an area keeps: as many as the few lines beside a float ask for, each at its height as guessed and as it is.
const MOST_ANSWERED: usize = 8;
enum Extents {
    // The edges of a shape, from the highest top down, each with how far down it and those before it go, and how far round them it
    // reaches.
    Edges(Vec<([[f64; 2]; 2], f64)>, f64),
    // An image's rows of pixels, `step` tall from `top` on: from where to where each holds any — nothing where that is backwards.
    Rows { top: f64, step: f64, rows: Vec<[f64; 2]> },
}
impl Area {
    // None for one that holds nothing: a shape of no height, too, which is on no line (§6.1's "horizontal line").
    fn of(held: Held, frame: &Frame, grown: f64) -> Option<Area> {
        let held = match held {
            Held::Rings(rings) => {
                let mut edges: Vec<[[f64; 2]; 2]> = rings
                    .iter()
                    .flat_map(|ring| (0..ring.len()).map(|k| [frame.point(ring[k]), frame.point(ring[(k + 1) % ring.len()])]))
                    .collect();
                // (…of a shape with any area, what runs level goes no further than the edges beside it — unless it goes there and back, and
                // holds none)
                let level = |[a, b]: &[[f64; 2]; 2]| a[1] == b[1];
                if !edges.iter().all(level) {
                    edges.retain(|edge| !level(edge));
                }
                edges.sort_by(|a, b| top_of(a).total_cmp(&top_of(b)));
                let mut down = f64::NEG_INFINITY;
                let edges: Vec<_> = edges
                    .into_iter()
                    .map(|edge| {
                        down = down.max(edge[0][1].max(edge[1][1]));
                        (edge, down)
                    })
                    .collect();
                if down + 2.0 * grown <= top_of(&edges.first()?.0) {
                    return None;
                }
                Extents::Edges(edges, grown)
            }
            Held::Pixels(pixels, at, size) => rows(&pixels, frame, at, size, grown)?,
        };
        Some(Area { width: frame.logical()[0], held, answered: RefCell::default() })
    }
    // From where to where it holds any of the lines' space between `top` and `bottom`: None for nothing.
    pub(crate) fn between(&self, top: f64, bottom: f64) -> Option<[f64; 2]> {
        let asked = [top, bottom].map(f64::to_bits);
        let answered = &mut *self.answered.borrow_mut();
        let known = answered.iter().position(|(of, _)| *of == asked);
        let answer = known.map_or_else(|| (asked, self.measured(top, bottom)), |at| answered.remove(at));
        answered.truncate(MOST_ANSWERED - 1);
        answered.insert(0, answer);
        answer.1
    }
    fn measured(&self, top: f64, bottom: f64) -> Option<[f64; 2]> {
        let [left, right] = match &self.held {
            Extents::Edges(edges, grown) => {
                let from = edges.partition_point(|&(_, down)| down < top - grown);
                let beside = edges[from..].iter().take_while(|(edge, _)| top_of(edge) <= bottom + grown);
                beside.filter_map(|&(edge, _)| reach(edge, *grown, top, bottom)).fold([f64::INFINITY, f64::NEG_INFINITY], meet)
            }
            Extents::Rows { top: first, step, rows } => {
                let row = |y: f64| ((y - first) / step).clamp(0.0, rows.len() as f64);
                // (…a pixel's edge a rounding error past the line's no part of it)
                let (from, to) = ((row(top) + 1e-6).floor() as usize, (row(bottom) - 1e-6).ceil() as usize);
                rows.get(from..to).unwrap_or_default().iter().copied().fold([f64::INFINITY, f64::NEG_INFINITY], meet)
            }
        };
        // (…one all past an edge of the margin box goes to that edge: Chrome and Firefox, where clipped to the box it holds nothing)
        (left <= right).then(|| [left, right].map(|x| x.clamp(0.0, self.width)))
    }
}
fn top_of([a, b]: &[[f64; 2]; 2]) -> f64 {
    a[1].min(b[1])
}
fn meet([l, r]: [f64; 2], [left, right]: [f64; 2]) -> [f64; 2] {
    [l.min(left), r.max(right)]
}
// How far left and right the points within `grown` of the edge from `a` to `b` reach between `top` and `bottom`: None where none
// of them is there.
fn reach([a, b]: [[f64; 2]; 2], grown: f64, top: f64, bottom: f64) -> Option<[f64; 2]> {
    let ([x0, y0], [x1, y1]) = if a[1] <= b[1] { (a, b) } else { (b, a) };
    let slope = if y1 > y0 { (x1 - x0) / (y1 - y0) } else { 0.0 };
    // (…its lower end to the bit)
    let at = |y: f64| if y == y1 { x1 } else { x0 + (y - y0) * slope };
    let mut out = [f64::INFINITY, f64::NEG_INFINITY];
    // (…where the edge itself is beside the line, and not only touches it)
    let (from, to) = (y0.max(top), y1.min(bottom));
    let level = y0 == y1;
    if from < to || level && top < y0 && y0 < bottom {
        let ends = if level { [x0, x1] } else { [at(from), at(to)] };
        for x in ends {
            out = meet(out, [x - grown, x + grown]);
        }
    }
    // …and where it is past the line's `edge`, `away` from it: the points `grown` from one `d` past it reach sqrt(grown² - d²) on,
    // furthest where the edge's slope and the circle's meet.
    let mut past = |edge: f64, down: f64| {
        let ends = [(y0 - edge) * down, (y1 - edge) * down];
        let (nearest, farthest) = (ends[0].min(ends[1]).max(0.0), ends[0].max(ends[1]).min(grown));
        if nearest >= grown || nearest > farthest {
            return;
        }
        let lean = slope * down;
        for side in [-1.0, 1.0] {
            let d = (side * lean * grown / lean.hypot(1.0)).clamp(nearest, farthest);
            let more = (grown * grown - d * d).max(0.0).sqrt();
            let xs = if level { [x0, x1] } else { [at(edge + d * down); 2] };
            for x in xs {
                out = meet(out, [x + side * more; 2]);
            }
        }
    };
    if grown > 0.0 {
        past(top, -1.0);
        past(bottom, 1.0);
    }
    (out[0] <= out[1]).then_some(out)
}
// The rows of an image's `pixels`, laid at `at` over `size` of the margin box, as the lines of the float's flow meet them — grown
// by the whole margin along each, and by whole pixels round its ends (Chrome and Firefox, of whom the one has a margin of part of a
// pixel larger and the other smaller).
fn rows(pixels: &Opaque, frame: &Frame, at: [f64; 2], size: [f64; 2], grown: f64) -> Option<Extents> {
    // (…the frame's own rows, each from its first opaque pixel to its last)
    let vertical = is_vertical(frame.wm);
    let grid = pixels.grid;
    let [columns, count] = if vertical { [grid[1], grid[0]] } else { grid };
    let px = [size[0] / grid[0] as f64, size[1] / grid[1] as f64];
    let [across, step] = if vertical { [px[1], px[0]] } else { px };
    let corners = [frame.point((at[0], at[1])), frame.point((at[0] + size[0], at[1] + size[1]))];
    let [left, top] = [0, 1].map(|k| corners[0][k].min(corners[1][k]));
    let opaque = |i: usize, j: usize| match frame.wm {
        WM_VERTICAL_RL | WM_SIDEWAYS_RL => pixels.at(grid[0] - 1 - j, i),
        WM_SIDEWAYS_LR => pixels.at(j, grid[1] - 1 - i),
        wm if is_vertical(wm) => pixels.at(j, i),
        _ => pixels.at(i, j),
    };
    let own: Vec<Option<[usize; 2]>> = (0..count)
        .map(|j| {
            let first = (0..columns).find(|&i| opaque(i, j))?;
            Some([first, (first..columns).rfind(|&i| opaque(i, j)).unwrap_or(first) + 1])
        })
        .collect();
    if own.iter().all(Option::is_none) {
        return None;
    }
    let around = (grown / step + 1e-6).floor().clamp(0.0, frame.logical()[1] / step + 1.0) as usize;
    let mut rows = vec![[f64::INFINITY, f64::NEG_INFINITY]; count + 2 * around];
    for (j, own) in own.iter().enumerate() {
        let Some([first, last]) = *own else { continue };
        for (k, row) in rows[j..=j + 2 * around].iter_mut().enumerate() {
            let d = k.abs_diff(around) as f64 * step;
            let more = if d == 0.0 { grown } else { (grown * grown - d * d).max(0.0).sqrt().floor() };
            *row = meet(*row, [left + first as f64 * across - more, left + last as f64 * across + more]);
        }
    }
    Some(Extents::Rows { top: top - around as f64 * step, step, rows })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edges(points: &[(f64, f64)], grown: f64) -> Area {
        Area::of(Held::Rings(vec![points.to_vec()]), &Frame { wm: 0, size: [200.0, 200.0] }, grown).expect("holds something")
    }
    #[test]
    fn a_shape_reaches_as_far_as_its_edges_beside_a_line() {
        let area = edges(&[(0.0, 0.0), (100.0, 100.0), (0.0, 100.0)], 0.0);
        assert_eq!(area.between(0.0, 20.0), Some([0.0, 20.0]));
        assert_eq!(area.between(80.0, 120.0), Some([0.0, 100.0]));
        // (…its last edge along the line's top no part of it)
        assert_eq!(area.between(100.0, 120.0), None);
    }
    #[test]
    fn a_margin_grows_it_by_the_circle_round_each_of_its_points() {
        let area = edges(&[(100.0, 50.0), (100.0, 50.0)], 20.0);
        assert_eq!(area.between(40.0, 60.0), Some([80.0, 120.0]));
        let [left, right] = area.between(60.0, 80.0).expect("beside it");
        assert!((right - left - 2.0 * (400.0f64 - 100.0).sqrt()).abs() < 1e-9);
        assert_eq!(area.between(70.0, 90.0), None);
        // (…the side of a triangle moved out along its normal)
        let sloped = edges(&[(20.0, 20.0), (120.0, 120.0), (20.0, 120.0)], 10.0);
        let [_, right] = sloped.between(40.0, 60.0).expect("beside it");
        assert!((right - (60.0 + 10.0 * std::f64::consts::SQRT_2)).abs() < 1e-9);
    }
    #[test]
    fn a_shape_of_no_height_is_beside_no_line() {
        assert!(Area::of(Held::Rings(vec![vec![(0.0, 50.0), (100.0, 50.0)]]), &Frame { wm: 0, size: [100.0, 100.0] }, 0.0).is_none());
        assert_eq!(edges(&[(50.0, 0.0), (50.0, 100.0)], 0.0).between(0.0, 20.0), Some([50.0, 50.0]));
    }
    #[test]
    fn an_images_rows_are_turned_with_the_flow() {
        // (…its first row opaque, and its first pixel alone in the second)
        let pixels = || Opaque { grid: [2, 2], bits: vec![true, true, true, false] };
        let at = |wm: u8| Area::of(Held::Pixels(pixels(), [0.0; 2], [20.0, 20.0]), &Frame { wm, size: [20.0, 20.0] }, 0.0).expect("holds something");
        let both = |wm: u8| [at(wm).between(0.0, 10.0), at(wm).between(10.0, 20.0)].map(Option::unwrap);
        assert_eq!(both(0), [[0.0, 20.0], [0.0, 10.0]]);
        assert_eq!(both(WM_VERTICAL_RL), [[0.0, 10.0], [0.0, 20.0]]);
        assert_eq!(both(crate::writing_modes::WM_VERTICAL_LR), [[0.0, 20.0], [0.0, 10.0]]);
        assert_eq!(both(WM_SIDEWAYS_LR), [[0.0, 20.0], [10.0, 20.0]]);
    }
}

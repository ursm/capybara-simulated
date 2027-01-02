// A box's borders (CSS Backgrounds 3 §4) in each of their styles, its border image (§6) in their place, and its outline
// (CSS UI 4 §3), which is drawn as borders are, outside of them.
//
// The specification leaves a dash's length, a dot's shape at a corner and the two shades of an engraved line to the
// browser: those here are Chrome's.

use style::properties::ComputedValues;
use style::values::computed::{Image as CssImage, Length};
use style::values::generics::border::GenericBorderImageSideWidth;
use style::values::specified::border::BorderImageRepeatKeyword;
use style::values::specified::box_::DisplayInside;
use style::values::specified::outline::OutlineStyle;
use style::values::specified::BorderStyle;

use super::edges::{Piece, Rounded};
use super::images::{source, Tile};
use super::{around, grown, half_plane, Cmd, Painter, Region};
use crate::canvas_path::{line_rings, Ring};
use crate::canvas_state::Color;
use crate::image_requests::NO_CORS;

// Four sides — top, right, bottom, left — between an edge and the one their widths inside it.
pub(super) struct Sides {
    pub(super) outer: Rounded,
    pub(super) width: [f64; 4],
    pub(super) style: [BorderStyle; 4],
    pub(super) color: [Color; 4],
}

impl Sides {
    fn inner(&self) -> Rounded {
        self.outer.inset(self.width)
    }
    // The edge as far in on each side as `of` its width says.
    fn within(&self, of: impl Fn(f64) -> f64) -> Rounded {
        self.outer.inset(self.width.map(of))
    }
    // The style side `k` is drawn in: one of two lines, or of two shades, a plain line where it is too thin for both.
    fn drawn(&self, k: usize) -> BorderStyle {
        match self.style[k] {
            BorderStyle::Double if self.width[k] < 3.0 => BorderStyle::Solid,
            BorderStyle::Groove | BorderStyle::Ridge if self.width[k] < 2.0 => BorderStyle::Solid,
            style => style,
        }
    }
    // Whether the sides of some width are all of one style and colour.
    fn alike(&self) -> bool {
        let shown = |k: &usize| self.width[*k] > 0.0;
        let Some(first) = (0..4).find(shown) else { return true };
        (0..4).filter(shown).all(|k| self.style[k] == self.style[first] && self.color[k] == self.color[first])
    }
    // The part of `rings` that is side `k`'s: where it is nearer than every other of some width, in units of each one's
    // width — the line between two meeting at a corner runs from the corner of the outer edge to that of the inner one, as
    // §4.4 has a colour transition do.
    fn part(&self, k: usize, rings: Vec<Ring>) -> Vec<Ring> {
        let [x, y, w, h] = self.outer.rect;
        let near = |k: usize| -> [f64; 3] {
            let width = self.width[k];
            match k {
                0 => [0.0, 1.0 / width, -y / width],
                1 => [-1.0 / width, 0.0, (x + w) / width],
                2 => [0.0, -1.0 / width, (y + h) / width],
                _ => [1.0 / width, 0.0, -x / width],
            }
        };
        let [a, b, c] = near(k);
        let others: Vec<[f64; 3]> = (0..4).filter(|&o| o != k && self.width[o] > 0.0).map(near).map(|[oa, ob, oc]| [a - oa, b - ob, c - oc]).collect();
        rings.into_iter().map(|ring| others.iter().fold(ring, |ring, &plane| half_plane(&ring, plane))).filter(|ring| ring.len() > 2).collect()
    }
    // The dashes or the dots of side `k` that `reach` shows: along the middle of the line between the two edges, from end to
    // end — all round where the corners are.
    fn dashes(&self, k: usize, reach: [f64; 4]) -> Vec<Ring> {
        let (dotted, width) = (self.style[k] == BorderStyle::Dotted, self.width[k]);
        if !self.outer.is_square() {
            let middle = self.within(|w| w / 2.0).rings().into_iter().next().unwrap_or_default();
            return broken_line(&middle, true, width, dotted, reach);
        }
        let [x, y, w, h] = self.outer.rect;
        let half = width / 2.0;
        let line = match k {
            0 => [(x, y + half), (x + w, y + half)],
            1 => [(x + w - half, y), (x + w - half, y + h)],
            2 => [(x, y + h - half), (x + w, y + h - half)],
            _ => [(x + half, y), (x + half, y + h)],
        };
        broken_line(&line, false, width, dotted, reach)
    }
}

// The dashes or the dots of a line `width` wide, those of them within `reach`: as long as Chrome makes them — a dash twice
// the width and a gap of it, three and two times it for a line thinner than 3px, dots round past 3px — and the gaps
// stretched so that one is at each end.
pub(super) fn broken_line(points: &[(f64, f64)], closed: bool, width: f64, dotted: bool, reach: [f64; 4]) -> Vec<Ring> {
    // The line's sides: each its ends, and how far along the line it starts and how long it is.
    let mut length = 0.0;
    let ends = points.iter().zip(points.iter().skip(1).chain(points.first().filter(|_| closed)));
    let sides: Vec<([(f64, f64); 2], f64, f64)> = ends
        .map(|(&a, &b)| {
            let (from, own) = (length, (b.0 - a.0).hypot(b.1 - a.1));
            length += own;
            ([a, b], from, own)
        })
        .filter(|&(_, _, own)| own > 0.0)
        .collect();
    let round = dotted && width > 3.0;
    let (dash, gap) = match (dotted, width >= 3.0) {
        (true, _) => (width, width),
        (false, true) => (2.0 * width, width),
        (false, false) => (3.0 * width, 2.0 * width),
    };
    let fitted = {
        let room = if closed { length } else { length + gap };
        let few = (room / (dash + gap)).floor();
        let gaps = |dashes: f64| if closed { dashes } else { dashes - 1.0 };
        let wide = (length - few * dash) / gaps(few);
        let narrow = (length - (few + 1.0) * dash) / gaps(few + 1.0);
        if narrow <= 0.0 || (wide.is_finite() && (wide - gap).abs() < (narrow - gap).abs()) { wide } else { narrow }
    };
    if !(fitted > 0.0 && fitted.is_finite()) {
        return line_rings(points, closed, width, Vec::new());
    }
    let step = dash + fitted;
    let count = ((if closed { length } else { length + fitted }) / step).round() as usize;
    // Where on the line is `along` it, on one side of it.
    let on = |([a, b], from, own): ([(f64, f64); 2], f64, f64), along: f64| {
        let t = ((along - from) / own).clamp(0.0, 1.0);
        (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
    };
    let mut out = Vec::new();
    let mut next = 0;
    for &side in &sides {
        let Some([start, end]) = within(side.0, grown(reach, width)).map(|part| part.map(|t| side.1 + t * side.2)) else { continue };
        // (…from the one that ends in the part of the side that shows to the one that starts in it, each once)
        let first = (((start - dash) / step).floor().max(0.0) as usize).max(next);
        next = (((end / step).floor() + 1.0) as usize).clamp(first, count.max(first));
        for k in first..next {
            // (…square dots a whole number of pixels from the start of a straight line, which the browsers draw sharp)
            let from = if dotted && !round && !closed { (k as f64 * step).round() } else { k as f64 * step };
            let to = (from + dash).min(length);
            // (…a dot's middle half a width in from its start, and the first of a closed line's on its own)
            if round {
                let middle = if closed { from } else { from + width / 2.0 };
                let Some(&at) = sides.iter().rev().find(|(_, start, _)| *start <= middle) else { continue };
                let (x, y) = on(at, middle);
                out.extend(crate::svg_geometry::Shape::Ellipse([x, y, width / 2.0, width / 2.0]).rings());
                continue;
            }
            let covered: Vec<_> = sides.iter().skip(sides.partition_point(|(_, start, own)| start + own <= from)).take_while(|(_, start, _)| *start < to).collect();
            let line = covered.first().map(|&&side| on(side, from)).into_iter().chain(covered.iter().map(|&&side| on(side, to)));
            out.extend(line_rings(&line.collect::<Vec<_>>(), false, width, Vec::new()));
        }
    }
    out
}
// The part of the line from `a` to `b` in the rectangle `[x, y, w, h]`, as how far along it that starts and ends: None for
// one that misses it.
fn within([a, b]: [(f64, f64); 2], [x, y, w, h]: [f64; 4]) -> Option<[f64; 2]> {
    let (mut from, mut to) = (0.0f64, 1.0f64);
    for (at, by, near, far) in [(a.0, b.0 - a.0, x, x + w), (a.1, b.1 - a.1, y, y + h)] {
        if by == 0.0 {
            if at < near || at > far {
                return None;
            }
            continue;
        }
        let (enters, leaves) = ((near - at) / by, (far - at) / by);
        from = from.max(enters.min(leaves));
        to = to.min(enters.max(leaves));
    }
    (from <= to).then_some([from, to])
}

// A colour in the shade of an engraved line's side, `dark` or light, each of its channels in proportion — one nearly
// black, which has no darker one, a gray and a lighter gray.
fn shaded(color: &Color, dark: bool) -> Color {
    const STEP: f64 = 0.33;
    let rgb = color.rgb.map(f64::from);
    let most = rgb.iter().fold(0.0, |m: f64, &c| m.max(c)) / 255.0;
    let lit = |rgb: [f64; 3], most: f64| if most == 0.0 { [STEP * 255.0; 3] } else { rgb.map(|c| c * (most + STEP).min(1.0) / most) };
    // (…black to the eye, or white: no lighter, or no darker, than these two grays)
    let shade = if luminance(color.rgb) <= luminance([32; 3]) {
        let once = lit(rgb, most);
        if dark { once } else { lit(once, most + STEP) }
    } else if dark {
        rgb.map(|c| c * ((most - STEP) / most).max(0.0))
    } else if luminance(color.rgb) >= luminance([235; 3]) {
        rgb
    } else {
        lit(rgb, most)
    };
    Color::rgba(shade.map(|c| c.round().clamp(0.0, 255.0) as u8), color.a)
}
// A colour's relative luminance, 0 to 1.
fn luminance(rgb: [u8; 3]) -> f64 {
    let [r, g, b] = rgb.map(|c| {
        let c = f64::from(c) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}
// The colour of a border: an engraved one that names none in the shades of a light gray, whatever its text's, but a table's
// or a cell's (Chrome — an `<hr>`'s, a frame's).
fn border_color(s: &ComputedValues, color: &style::values::computed::Color, style: BorderStyle) -> Color {
    let engraved = matches!(style, BorderStyle::Inset | BorderStyle::Outset | BorderStyle::Groove | BorderStyle::Ridge);
    let of_table = matches!(s.get_box().clone_display().inside(), DisplayInside::Table | DisplayInside::TableCell);
    if engraved && !of_table && color.is_currentcolor() { Color::rgba([238; 3], 1.0) } else { Color::of(s.resolve_color(color)) }
}

pub(crate) fn has_borders(s: &ComputedValues) -> bool {
    crate::walk::used_borders(s).iter().any(|&w| w > 0.0) || has_border_image(s)
}
fn has_border_image(s: &ComputedValues) -> bool {
    !matches!(s.get_border().border_image_source, CssImage::None)
}
// …whose used `border-image-width` some side of has.
pub(crate) fn has_image_width(s: &ComputedValues) -> bool {
    let (border, width) = (crate::walk::used_borders(s), &s.get_border().border_image_width);
    [&width.0, &width.1, &width.2, &width.3].into_iter().zip(border).any(|(width, border)| match width {
        GenericBorderImageSideWidth::Number(n) => n.0 > 0.0 && border > 0.0,
        GenericBorderImageSideWidth::LengthPercentage(v) => v.0.to_length().is_none_or(|v| v.px() > 0.0),
        GenericBorderImageSideWidth::Auto => true,
    })
}
// How far past the border box each side of the border image reaches (`border-image-outset`), its borders as wide as `border`.
fn image_outset(s: &ComputedValues, border: [f64; 4]) -> [f64; 4] {
    use style::values::generics::length::GenericLengthOrNumber;
    let out = &s.get_border().border_image_outset;
    let out = [&out.0, &out.1, &out.2, &out.3];
    std::array::from_fn(|k| match out[k] {
        GenericLengthOrNumber::Number(n) => f64::from(n.0) * border[k],
        GenericLengthOrNumber::Length(l) => f64::from(l.0.px()),
    })
}
// …and the furthest of them.
pub(super) fn image_reach(s: &ComputedValues) -> f64 {
    if has_border_image(s) { image_outset(s, crate::walk::used_borders(s)).into_iter().fold(0.0, f64::max) } else { 0.0 }
}

impl Painter<'_> {
    // The borders of `pieces`, or the border image in their place — a fieldset's all but what is behind its legend.
    pub(super) fn paint_borders(&mut self, s: &ComputedValues, pieces: &[Piece], map: &[f64; 6]) {
        let [Piece { gap: Some(gap), edge, .. }] = pieces else { return self.paint_whole_borders(s, pieces, map) };
        let reached = grown(around(edge.rect, *gap), image_reach(s));
        let rings = [reached, *gap].into_iter().flat_map(|r| Rounded::square(r).rings()).collect();
        self.list.cmds.extend([Cmd::Save, Cmd::Clip(Region::Fill(rings, true))]);
        self.paint_whole_borders(s, pieces, map);
        self.list.cmds.push(Cmd::Restore);
    }
    fn paint_whole_borders(&mut self, s: &ComputedValues, pieces: &[Piece], map: &[f64; 6]) {
        if !self.stencil && has_border_image(s) && pieces.iter().fold(false, |painted, piece| self.paint_border_image(s, piece, map) || painted) {
            return;
        }
        let b = s.get_border();
        for piece in pieces {
            let style = [b.border_top_style, b.border_right_style, b.border_bottom_style, b.border_left_style];
            let color = [&b.border_top_color, &b.border_right_color, &b.border_bottom_color, &b.border_left_color];
            let color = std::array::from_fn(|k| if self.stencil { Color::rgba([0; 3], 1.0) } else { border_color(s, color[k], style[k]) });
            self.paint_sides(&Sides { outer: piece.edge, width: piece.border, style, color }, map);
        }
    }
    // …drawn under `map`.
    pub(super) fn paint_sides(&mut self, sides: &Sides, map: &[f64; 6]) {
        let shown: Vec<usize> = (0..4).filter(|&k| sides.width[k] > 0.0).collect();
        let Some(&first) = shown.first() else { return };
        let alike = sides.alike();
        let ring = |outer: Rounded, inner: Rounded| outer.rings().into_iter().chain(inner.rings()).collect::<Vec<Ring>>();
        // What each colour fills, by the even-odd rule: the parts that meet of one colour filled as one, with no seam — and
        // the dashes and dots of each, as one that they overlap in at a corner.
        let mut fills: Vec<(Color, Vec<Ring>)> = Vec::new();
        let mut broken: Vec<(Color, Vec<Ring>)> = Vec::new();
        let hold = |fills: &mut Vec<(Color, Vec<Ring>)>, color: Color, rings: Vec<Ring>| match fills.iter_mut().find(|(c, _)| *c == color) {
            Some((_, held)) => held.extend(rings),
            None => fills.push((color, rings)),
        };
        let mut add = |color: Color, rings: Vec<Ring>| hold(&mut fills, color, rings);
        // (…one line all round, where the corners are round and the sides as wide)
        let even = alike && sides.width == [sides.width[0]; 4];
        let reach = self.reach_under(map);
        let (outer, inner) = (sides.outer, sides.inner());
        for k in shown {
            // (…one style and colour all round: whole, at once)
            let style = sides.drawn(k);
            if alike && k != first && matches!(style, BorderStyle::Solid | BorderStyle::Double) {
                break;
            }
            let color = &sides.color[k];
            let part = |rings: Vec<Ring>| if alike { rings } else { sides.part(k, rings) };
            // (…lit from the top left)
            let dark = k == 0 || k == 3;
            match style {
                BorderStyle::Double => {
                    add(color.clone(), part(ring(outer, sides.within(|w| (w / 3.0).round()))));
                    add(color.clone(), part(ring(sides.within(|w| w - (w / 3.0).round()), inner)));
                }
                BorderStyle::Dashed | BorderStyle::Dotted => {
                    let dashes = sides.dashes(k, reach);
                    let whole = if outer.is_square() { alike } else { even };
                    hold(&mut broken, color.clone(), if whole { dashes } else { sides.part(k, dashes) });
                    if even && !outer.is_square() {
                        break;
                    }
                }
                BorderStyle::Inset | BorderStyle::Outset => {
                    let dark = dark == (style == BorderStyle::Inset);
                    add(shaded(color, dark), sides.part(k, ring(outer, inner)));
                }
                BorderStyle::Groove | BorderStyle::Ridge => {
                    let dark = dark == (style == BorderStyle::Groove);
                    let middle = sides.within(|w| (w / 2.0).ceil());
                    add(shaded(color, dark), sides.part(k, ring(outer, middle)));
                    add(shaded(color, !dark), sides.part(k, ring(middle, inner)));
                }
                _ => add(color.clone(), part(ring(outer, inner))),
            }
        }
        // (…a round corner's line between its two edges alone: it is as wide as its side all along)
        let cut = !broken.is_empty() && !outer.is_square() && !even;
        for (color, rings) in broken.into_iter().filter(|(color, _)| color.a > 0.0) {
            let color = self.list.color(color);
            let fill = Cmd::Fill(color, rings, false);
            if cut {
                self.list.cmds.extend([Cmd::Save, Cmd::Clip(Region::Fill(ring(outer, inner), true)), fill, Cmd::Restore]);
            } else {
                self.list.cmds.push(fill);
            }
        }
        for (color, rings) in fills.into_iter().filter(|(color, _)| color.a > 0.0) {
            let color = self.list.color(color);
            self.list.cmds.push(Cmd::Fill(color, rings, true));
        }
    }

    // The border image of one piece: nine parts of an image, its corners as they are and its sides and its middle stretched
    // or repeated between them. False for one with no image to draw, whose borders are drawn in its place.
    fn paint_border_image(&mut self, s: &ComputedValues, piece: &Piece, map: &[f64; 6]) -> bool {
        let b = s.get_border();
        let Some((source, density)) = source(&b.border_image_source, NO_CORS) else { return false };
        let Some(natural) = source.natural(self.arena, density) else { return false };
        let border = piece.border;
        let out = image_outset(s, border);
        let [x, y, w, h] = piece.edge.rect;
        let area = [x - out[3], y - out[0], w + out[1] + out[3], h + out[0] + out[2]];
        let image = natural.sized_in([area[2], area[3]]);
        if !(image[0] > 0.0 && image[1] > 0.0 && area[2] > 0.0 && area[3] > 0.0) {
            return false;
        }
        // (…along the way a side's width is measured: down for the top and the bottom one)
        let along = |k: usize| if k % 2 == 0 { 1 } else { 0 };
        let offsets = &b.border_image_slice.offsets;
        let slice = [&offsets.0, &offsets.1, &offsets.2, &offsets.3];
        let slice: [f64; 4] = std::array::from_fn(|k| {
            let whole = image[along(k)];
            match slice[k].0 {
                style::values::computed::NumberOrPercentage::Number(n) => f64::from(n),
                style::values::computed::NumberOrPercentage::Percentage(p) => f64::from(p.0) * whole,
            }
            .clamp(0.0, whole)
        });
        let widths = &b.border_image_width;
        let widths = [&widths.0, &widths.1, &widths.2, &widths.3];
        let mut width: [f64; 4] = std::array::from_fn(|k| match widths[k] {
            GenericBorderImageSideWidth::Number(n) => f64::from(n.0) * border[k],
            GenericBorderImageSideWidth::LengthPercentage(lp) => f64::from(lp.0.resolve(Length::new(area[2 + along(k)] as f32)).px()),
            GenericBorderImageSideWidth::Auto => if natural.width.is_some() || natural.height.is_some() { slice[k] * f64::from(s.effective_zoom.value()) } else { border[k] },
        });
        let fits = (area[2] / (width[1] + width[3])).min(area[3] / (width[0] + width[2]));
        if fits < 1.0 {
            width = width.map(|w| w * fits);
        }
        // The three spans of each axis: in the image and in the area, each `[start, length]`.
        let spans = |whole: f64, near: f64, far: f64, at: f64| [[at, near], [at + near, whole - near - far], [at + whole - far, far]];
        let from = [spans(image[0], slice[3], slice[1], 0.0), spans(image[1], slice[0], slice[2], 0.0)];
        let to = [spans(area[2], width[3], width[1], area[0]), spans(area[3], width[0], width[2], area[1])];
        let repeat = [b.border_image_repeat.0, b.border_image_repeat.1];
        // (…a middle part as large as the sides beside it make it: the first of them that has one, else as it is)
        let ratio_of = |axis: usize| [0, 2].into_iter().find(|&k| from[axis][k][1] > 0.0 && to[axis][k][1] > 0.0).map(|k| to[axis][k][1] / from[axis][k][1]);
        let device = crate::canvas::axes_scale(map);
        for (col, row) in (0..9).map(|i| (i % 3, i / 3)) {
            let cell = [col, row];
            if cell == [1, 1] && !b.border_image_slice.fill {
                continue;
            }
            let (mut at, mut size, mut step, mut scale) = ([0.0; 2], [0.0; 2], [None; 2], [0.0; 2]);
            let part: [[f64; 2]; 2] = std::array::from_fn(|axis| from[axis][cell[axis]]);
            let place: [[f64; 2]; 2] = std::array::from_fn(|axis| to[axis][cell[axis]]);
            if part.iter().chain(&place).any(|span| span[1] <= 0.0) {
                continue;
            }
            for axis in 0..2 {
                let [start, room] = place[axis];
                let other = 1 - axis;
                let natural = part[axis][1] * if cell[other] == 1 { ratio_of(other).unwrap_or(1.0) } else { place[other][1] / part[other][1] };
                let kind = if cell[axis] == 1 { repeat[axis] } else { BorderImageRepeatKeyword::Stretch };
                (at[axis], size[axis], step[axis]) = match kind {
                    BorderImageRepeatKeyword::Stretch => (start, room, None),
                    BorderImageRepeatKeyword::Repeat => (start + (room - natural) / 2.0, natural, Some(natural)),
                    BorderImageRepeatKeyword::Round => {
                        let fitted = room / (room / natural).round().max(1.0);
                        (start, fitted, Some(fitted))
                    }
                    BorderImageRepeatKeyword::Space => {
                        let count = (room / natural).floor();
                        if count < 1.0 {
                            continue;
                        }
                        let gap = (room - count * natural) / (count + 1.0);
                        (start + gap, natural, Some(natural + gap))
                    }
                };
                scale[axis] = part[axis][1] / size[axis];
            }
            if size.contains(&0.0) {
                continue;
            }
            let Some(brush) = source.brush(self.arena, s, image, [device[0] / scale[0], device[1] / scale[1]]) else { return false };
            let brush = brush.parted(part.map(|[start, length]| [start, start + length]));
            let rings = Rounded::square([place[0][0], place[1][0], place[0][1], place[1][1]]).rings();
            self.list.tile(Tile { brush, from: [part[0][0], part[1][0]], scale, at, size, step }, rings, false);
        }
        true
    }

    // The outline of `pieces` (CSS UI 4 §3), as far outside each as its offset says: `auto`, "in the platform's default
    // style", Chrome's focus ring — 2px whatever its width, its corners rounded, half of it over the box's edge.
    pub(super) fn paint_outline(&mut self, s: &ComputedValues, pieces: &[Piece], map: &[f64; 6]) {
        let o = s.get_outline();
        let color = Color::of(s.resolve_color(&o.outline_color));
        let ring = o.outline_style == OutlineStyle::Auto;
        let (style, width) = match o.outline_style {
            OutlineStyle::Auto => (BorderStyle::Solid, 2.0),
            OutlineStyle::BorderStyle(style) => (style, outline_width(s)),
        };
        let offset = f64::from(o.outline_offset.to_f64_px());
        for piece in pieces {
            // (…no further in than its middle)
            let [_, _, w, h] = piece.edge.rect;
            let by = (offset + if ring { width / 2.0 } else { width }).max(-w.min(h) / 2.0);
            let mut edge = piece.edge;
            if ring && edge.is_square() {
                edge.corners = [[1.0; 2]; 4];
            }
            let outer = edge.outset(by);
            self.paint_sides(&Sides { outer, width: [width; 4], style: [style; 4], color: std::array::from_fn(|_| color.clone()) }, map);
        }
    }
}
// How wide the outline of a box of style `s` is, 0 for none; and how far past its border box it reaches.
pub(crate) fn outline_width(s: &ComputedValues) -> f64 {
    let o = s.get_outline();
    if o.outline_style.none_or_hidden() { 0.0 } else { o.outline_width.0.to_f64_px() }
}
pub(super) fn has_outline(s: &ComputedValues) -> bool {
    outline_width(s) > 0.0
}
pub(super) fn outline_reach(s: &ComputedValues) -> f64 {
    if has_outline(s) { (outline_width(s) + s.get_outline().outline_offset.to_f64_px()).max(0.0) } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERYWHERE: [f64; 4] = [-1e9, -1e9, 2e9, 2e9];

    #[test]
    fn a_broken_line_starts_and_ends_with_a_dash() {
        let dashes = broken_line(&[(0.0, 5.0), (100.0, 5.0)], false, 4.0, false, EVERYWHERE);
        let ends = |ring: &Ring| ring.iter().fold((f64::MAX, f64::MIN), |(l, r), p| (l.min(p.0), r.max(p.0)));
        assert_eq!((ends(&dashes[0]).0, ends(&dashes[dashes.len() - 1]).1), (0.0, 100.0));
        assert_eq!(broken_line(&[(0.0, 5.0), (3.0, 5.0)], false, 4.0, false, EVERYWHERE).len(), 1);
    }
    #[test]
    fn a_broken_line_is_made_where_it_shows() {
        let round = [(0.0, 0.0), (1e7, 0.0), (1e7, 40.0), (0.0, 40.0)];
        for (width, dotted) in [(1.0, false), (1.0, true), (4.0, false), (6.0, true)] {
            for closed in [false, true] {
                let points = if closed { &round[..] } else { &round[..2] };
                let near = broken_line(points, closed, width, dotted, [500.0, -10.0, 60.0, 20.0]);
                assert!((3..70).contains(&near.len()), "{}", near.len());
                assert!(near.iter().flatten().all(|p| p.0 > 460.0 && p.0 < 600.0));
            }
        }
    }
    #[test]
    fn a_shade_of_nearly_black_is_lighter() {
        let shades = |rgb| [true, false].map(|dark| shaded(&Color::rgba(rgb, 1.0), dark).rgb);
        assert_eq!(shades([0; 3]), [[84; 3], [168; 3]]);
        assert_eq!(shades([68, 0, 0]), [[152, 0, 0], [236, 0, 0]]);
        assert_eq!(shades([238; 3]), [[154; 3], [238; 3]]);
        assert_eq!(shades([128; 3]), [[44; 3], [212; 3]]);
    }
}

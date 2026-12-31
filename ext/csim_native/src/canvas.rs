// The 2D canvas's rasterizer (HTML §4.12.5.1): what one drawing operation does to a canvas's bitmap. The shape it
// covers — a device box, polygon rings under a winding rule, or a glyph mask — gives each pixel an anti-aliased
// coverage; the paint (a solid colour, a gradient, a pattern, an image, or clearRect's clearing) gives it a colour; the
// compositing operator lays that over what is there, inside the clip mask, a shadow cast first where one is set (§4.12.5.1.17,
// the drawing model). And the colour spaces a bitmap can hold (sRGB / Display P3), converted between.
//
use std::borrow::Cow;

use crate::canvas_filter::{CanvasFilter, PAST};
use crate::canvas_path::{invert, Path, Ring, FOCUS_RING, STROKE};
use crate::canvas_state::CanvasStateHandle;
use crate::text::{Mask, Painting};

// The bitmap is the page's own `Uint8ClampedArray`, written in place; every value lands in it as that array stores one
// (clamped, rounded half to even), and the coverage planes are `f32`, as the arrays that used to hold them were.

// The compositing operators (Compositing and Blending 1): Porter–Duff, `lighter`, and the blend modes — the separable
// ones a function of each channel of the backdrop and the source, the others of the two colours.
#[derive(Clone, Copy)]
pub(crate) enum Op {
    SourceOver,
    SourceIn,
    SourceOut,
    SourceAtop,
    DestinationOver,
    DestinationIn,
    DestinationOut,
    DestinationAtop,
    Copy,
    Xor,
    Lighter,
    Clear,
    Blend(fn(f64, f64) -> f64),
    BlendColors(fn([f64; 3], [f64; 3]) -> [f64; 3]),
}

impl Op {
    pub(crate) fn parse(name: &str) -> Op {
        match name {
            "source-in" => Op::SourceIn,
            "source-out" => Op::SourceOut,
            "source-atop" => Op::SourceAtop,
            "destination-over" => Op::DestinationOver,
            "destination-in" => Op::DestinationIn,
            "destination-out" => Op::DestinationOut,
            "destination-atop" => Op::DestinationAtop,
            "copy" => Op::Copy,
            "xor" => Op::Xor,
            "lighter" | "plus-lighter" => Op::Lighter,
            "clear" => Op::Clear,
            "multiply" => Op::Blend(|b, s| b * s),
            "screen" => Op::Blend(|b, s| b + s - b * s),
            "overlay" => Op::Blend(|b, s| if b <= 0.5 { 2.0 * b * s } else { 1.0 - 2.0 * (1.0 - b) * (1.0 - s) }),
            "darken" => Op::Blend(f64::min),
            "lighten" => Op::Blend(f64::max),
            "color-dodge" => Op::Blend(|b, s| {
                if b == 0.0 {
                    0.0
                } else if s >= 1.0 {
                    1.0
                } else {
                    (b / (1.0 - s)).min(1.0)
                }
            }),
            "color-burn" => Op::Blend(|b, s| {
                if b >= 1.0 {
                    1.0
                } else if s <= 0.0 {
                    0.0
                } else {
                    1.0 - ((1.0 - b) / s).min(1.0)
                }
            }),
            "hard-light" => Op::Blend(|b, s| if s <= 0.5 { 2.0 * s * b } else { 1.0 - 2.0 * (1.0 - s) * (1.0 - b) }),
            "soft-light" => Op::Blend(|b, s| {
                if s <= 0.5 {
                    return b - (1.0 - 2.0 * s) * b * (1.0 - b);
                }
                let d = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
                b + (2.0 * s - 1.0) * (d - b)
            }),
            "difference" => Op::Blend(|b, s| (b - s).abs()),
            "exclusion" => Op::Blend(|b, s| b + s - 2.0 * b * s),
            "hue" => Op::BlendColors(|b, s| with_luminosity(with_saturation(s, saturation(b)), luminosity(b))),
            "saturation" => Op::BlendColors(|b, s| with_luminosity(with_saturation(b, saturation(s)), luminosity(b))),
            "color" => Op::BlendColors(|b, s| with_luminosity(s, luminosity(b))),
            "luminosity" => Op::BlendColors(|b, s| with_luminosity(b, luminosity(s))),
            _ => Op::SourceOver,
        }
    }
    // An operator that defines the result over the WHOLE bitmap: the destination no source covers is cleared too.
    // (`clear`, like `xor`, touches only what the source covers.)
    pub(crate) fn whole_canvas(self) -> bool {
        matches!(self, Op::SourceIn | Op::SourceOut | Op::DestinationIn | Op::DestinationAtop | Op::Copy)
    }
    // …and one a transparent source clears under: those, and `clear` itself.
    fn cleared_by_transparent(self) -> bool {
        self.whole_canvas() || matches!(self, Op::Clear)
    }
}

// What the non-separable blend modes are made of (Compositing 1 §10.2): a colour's luminosity and saturation, and the colour
// with another's.
fn luminosity([r, g, b]: [f64; 3]) -> f64 {
    0.3 * r + 0.59 * g + 0.11 * b
}
fn with_luminosity(c: [f64; 3], l: f64) -> [f64; 3] {
    let d = l - luminosity(c);
    let c = c.map(|v| v + d);
    let (low, high) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
    // (…clipped to the range of a colour, its luminosity kept)
    let c = if low < 0.0 { c.map(|v| l + (v - l) * l / (l - low)) } else { c };
    if high > 1.0 { c.map(|v| l + (v - l) * (1.0 - l) / (high - l)) } else { c }
}
fn saturation([r, g, b]: [f64; 3]) -> f64 {
    r.max(g).max(b) - r.min(g).min(b)
}
fn with_saturation(c: [f64; 3], s: f64) -> [f64; 3] {
    let low = c[0].min(c[1]).min(c[2]);
    let was = saturation(c);
    if was > 0.0 { c.map(|v| (v - low) * s / was) } else { [0.0; 3] }
}

// A colour: straight `r`, `g`, `b` on the byte scale (not necessarily whole), the alpha apart.
#[derive(Clone, Copy)]
pub(crate) struct Rgb {
    pub(crate) r: f64,
    pub(crate) g: f64,
    pub(crate) b: f64,
}

// Each byte as a fraction of 255 — the same quotient a division gives, without one per channel per pixel.
static UNIT: [f64; 256] = {
    let mut t = [0.0; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = i as f64 / 255.0;
        i += 1;
    }
    t
};
fn unit(b: u8) -> f64 {
    UNIT[b as usize]
}

// A value as a `Uint8ClampedArray` stores it: clamped to 0–255 and rounded half to even, NaN as 0.
fn byte(v: f64) -> u8 {
    if v.is_nan() || v <= 0.0 {
        0
    } else if v >= 255.0 {
        255
    } else {
        v.round_ties_even() as u8
    }
}
// JS `Math.round`: half rounds up.
fn js_round(v: f64) -> f64 {
    floor(v + 0.5)
}
// `f64::floor`, inlined: without SSE4.1 the standard one is a call into libm, once per sampled pixel.
#[inline]
fn floor(x: f64) -> f64 {
    // (…past 2⁵² every f64 is whole, and NaN is its own floor)
    if !(x.abs() < 4_503_599_627_370_496.0) {
        return x;
    }
    let t = x as i64 as f64;
    if t > x { t - 1.0 } else { t }
}
fn clamp01(a: f64) -> f64 {
    a.clamp(0.0, 1.0)
}

// Composite `col` at alpha `a` onto the pixel at byte offset `i` under `op`, straight alpha in and out.
fn composite(buf: &mut [u8], i: usize, col: Rgb, a: f64, op: Op) {
    let px = &mut buf[i..i + 4];
    if matches!(op, Op::SourceOver) {
        if a >= 1.0 {
            px.copy_from_slice(&[byte(col.r), byte(col.g), byte(col.b), 255]);
            return;
        }
        let da = unit(px[3]);
        let out_a = a + da * (1.0 - a);
        if out_a <= 0.0 {
            px.fill(0);
            return;
        }
        let keep = da * (1.0 - a);
        px[0] = byte((col.r * a + f64::from(px[0]) * keep) / out_a);
        px[1] = byte((col.g * a + f64::from(px[1]) * keep) / out_a);
        px[2] = byte((col.b * a + f64::from(px[2]) * keep) / out_a);
        px[3] = byte(out_a * 255.0);
        return;
    }
    let (as_, ab) = (a, unit(px[3]));
    let (sr, sg, sb) = (col.r / 255.0, col.g / 255.0, col.b / 255.0);
    let (dr, dg, db) = (unit(px[0]), unit(px[1]), unit(px[2]));
    let (ao, pr, pg, pb);
    match op {
        Op::Blend(_) | Op::BlendColors(_) => {
            let [br, bg, bb] = match op {
                Op::Blend(blend) => [blend(dr, sr), blend(dg, sg), blend(db, sb)],
                Op::BlendColors(blend) => blend([dr, dg, db], [sr, sg, sb]),
                _ => [sr, sg, sb],
            };
            ao = as_ + ab * (1.0 - as_);
            let (c0, c1, c2) = ((1.0 - ab) * as_, (1.0 - as_) * ab, as_ * ab);
            pr = c0 * sr + c1 * dr + c2 * br;
            pg = c0 * sg + c1 * dg + c2 * bg;
            pb = c0 * sb + c1 * db + c2 * bb;
        }
        Op::Lighter => {
            ao = (as_ + ab).min(1.0);
            pr = as_ * sr + ab * dr;
            pg = as_ * sg + ab * dg;
            pb = as_ * sb + ab * db;
        }
        _ => {
            // The Porter–Duff factors; a whole-canvas operator's clearing of what the source does not cover is the
            // caller's, this is the covered pixel's blend.
            let (fa, fb) = match op {
                Op::DestinationOver => (1.0 - ab, 1.0),
                Op::DestinationOut => (0.0, 1.0 - as_),
                Op::SourceAtop => (ab, 1.0 - as_),
                Op::Xor => (1.0 - ab, 1.0 - as_),
                Op::SourceIn => (ab, 0.0),
                Op::SourceOut => (1.0 - ab, 0.0),
                Op::DestinationIn => (0.0, as_),
                Op::DestinationAtop => (1.0 - ab, as_),
                Op::Copy => (1.0, 0.0),
                Op::Clear => (0.0, 0.0),
                _ => (1.0, 1.0 - as_),
            };
            ao = as_ * fa + ab * fb;
            pr = as_ * fa * sr + ab * fb * dr;
            pg = as_ * fa * sg + ab * fb * dg;
            pb = as_ * fa * sb + ab * fb * db;
        }
    }
    if ao <= 0.0 {
        px.fill(0);
        return;
    }
    px.copy_from_slice(&[byte(pr / ao * 255.0), byte(pg / ao * 255.0), byte(pb / ao * 255.0), byte(ao * 255.0)]);
}

// ── colour spaces ──
// The four a bitmap can hold, by their index in canvas_state.rs `COLOR_SPACES`: sRGB and Display P3 — which share sRGB's
// transfer function — and each one's linear counterpart, with none. A conversion is: expand, a 3×3 matrix on linear RGB
// (D65), compress. A P3 colour outside sRGB's gamut is clipped into it, as a browser reads a wide colour back as sRGB.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Space {
    p3: bool,
    linear: bool,
}
const SRGB: Space = Space { p3: false, linear: false };
impl Space {
    pub(crate) fn of_code(code: u8) -> Space {
        Space { p3: code >= 2, linear: code & 1 == 1 }
    }
    pub(crate) fn of_name(name: &str) -> Space {
        let (base, linear) = name.strip_suffix("-linear").map_or((name, false), |b| (b, true));
        Space { p3: base == "display-p3", linear }
    }
    // Its encoded counterpart: what an image file or an ImageBitmap, which keep no linear values, hold of it.
    pub(crate) fn encoded(self) -> Space {
        Space { linear: false, ..self }
    }
    pub(crate) fn is_p3(self) -> bool {
        self.p3
    }
}
const SRGB_TO_P3: [f64; 9] = [0.82246197, 0.17753803, 0.0, 0.03319420, 0.96680580, 0.0, 0.01708263, 0.07239744, 0.91051993];
const P3_TO_SRGB: [f64; 9] = [1.22494018, -0.22494018, 0.0, -0.04205695, 1.04205695, 0.0, -0.01963755, -0.07863605, 1.09827360];
fn eotf(c: f64) -> f64 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}
fn oetf(c: f64) -> f64 {
    if c <= 0.0031308 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}
// The matrix from one space's primaries to the other's, None where they are the same.
fn matrix(from: Space, to: Space) -> Option<&'static [f64; 9]> {
    match (from.p3, to.p3) {
        (false, true) => Some(&SRGB_TO_P3),
        (true, false) => Some(&P3_TO_SRGB),
        _ => None,
    }
}
// Whole bytes converted.
fn convert_bytes(from: Space, to: Space, bytes: [u8; 3]) -> [f64; 3] {
    let lin = bytes.map(|c| if from.linear { unit(c) } else { eotf(unit(c)) });
    let [r, g, b] = lin;
    let lin = matrix(from, to).map_or(lin, |m| [m[0] * r + m[1] * g + m[2] * b, m[3] * r + m[4] * g + m[5] * b, m[6] * r + m[7] * g + m[8] * b]);
    lin.map(|c| js_round(if to.linear { clamp01(c) } else { oetf(clamp01(c)) } * 255.0))
}
// A CSS colour (sRGB, as the state keeps one) in the space a bitmap holds: "converted to the context's color space".
fn in_space(to: Space, c: Rgb) -> Rgb {
    if to == SRGB {
        return c;
    }
    let [r, g, b] = convert_bytes(SRGB, to, [byte(c.r), byte(c.g), byte(c.b)]);
    Rgb { r, g, b }
}
// An RGBA buffer converted in place, its alpha untouched.
pub(crate) fn convert_buffer(from: Space, to: Space, data: &mut [u8]) {
    if from == to {
        return;
    }
    for px in data.chunks_exact_mut(4) {
        let [r, g, b] = convert_bytes(from, to, [px[0], px[1], px[2]]);
        px[0] = byte(r);
        px[1] = byte(g);
        px[2] = byte(b);
    }
}

// ── the affine matrix ──
type Matrix = [f64; 6];
fn apply(m: &Matrix, x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

// A buffer an operation needs that cannot be had — a page's own size asked for one it cannot get (a canvas
// 2147483647 wide): the op throws a RangeError, as the typed array that held it used to, rather than abort.
#[derive(Debug)]
pub(crate) struct Oom;
fn zeroed<T: Copy>(n: usize, v: T) -> Result<Vec<T>, Oom> {
    let mut out = Vec::new();
    out.try_reserve_exact(n).map_err(|_| Oom)?;
    out.resize(n, v);
    Ok(out)
}

// ── the shape: each covered pixel and its coverage ──
pub(crate) enum Shape<'a> {
    // A device box, its edges anti-aliased by area.
    Box([f64; 4]),
    // Polygon rings, under nonzero or (`even_odd`) the even-odd rule.
    Rings { rings: Vec<Ring>, even_odd: bool },
    // A glyph mask (`w` × `h` coverage bytes) placed at (`x`, `y`).
    Mask { mask: &'a [u8], w: usize, h: usize, x: i64, y: i64 },
}

impl Shape<'_> {
    // The device box the shape can cover (left, top, right, bottom) — None for one that covers nothing.
    fn bounds(&self) -> Option<[f64; 4]> {
        match self {
            // (…a box drawn with a negative width or height has its edges the other way round)
            &Shape::Box([x0, y0, x1, y1]) => Some([x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]),
            Shape::Rings { rings, .. } => {
                let mut it = rings.iter().flatten();
                let &(x, y) = it.next()?;
                Some(it.fold([x, y, x, y], |[l, t, r, b], &(x, y)| [l.min(x), t.min(y), r.max(x), b.max(y)]))
            }
            &Shape::Mask { w, h, x, y, .. } => Some([x as f64, y as f64, (x + w as i64) as f64, (y + h as i64) as f64]),
        }
    }
    // Call `emit(px, py, coverage)` for each pixel of a `cw` × `ch` bitmap the shape covers, coverage in (0, 1], the
    // shape moved by `shift` device pixels (a shadow's offset).
    fn cover(&self, cw: usize, ch: usize, shift: (f64, f64), emit: &mut dyn FnMut(usize, usize, f64)) -> Result<(), Oom> {
        if cw == 0 || ch == 0 {
            return Ok(());
        }
        match self {
            Shape::Box(b) => cover_box(*b, cw, ch, shift, emit),
            Shape::Rings { rings, even_odd } => return cover_rings(rings, *even_odd, cw, ch, shift, emit),
            &Shape::Mask { mask, w, h, x, y } => {
                let (sx, sy) = (shift.0 as i64, shift.1 as i64);
                for my in 0..h {
                    let dy = y + my as i64 + sy;
                    if dy < 0 || dy >= ch as i64 {
                        continue;
                    }
                    for mx in 0..w {
                        let cov = mask[my * w + mx];
                        if cov == 0 {
                            continue;
                        }
                        let dx = x + mx as i64 + sx;
                        if dx < 0 || dx >= cw as i64 {
                            continue;
                        }
                        emit(dx as usize, dy as usize, unit(cov));
                    }
                }
            }
        }
        Ok(())
    }
}

// Each pixel's coverage is its area of overlap with the box: a fractional edge anti-aliased, an integer-aligned box
// whole pixels.
fn cover_box(b: [f64; 4], cw: usize, ch: usize, shift: (f64, f64), emit: &mut dyn FnMut(usize, usize, f64)) {
    let (mut x0, mut y0, mut x1, mut y1) = (b[0] + shift.0, b[1] + shift.1, b[2] + shift.0, b[3] + shift.1);
    // (…a box with no finite edge covers nothing — `f64::max` would take a NaN edge for the canvas's)
    if ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) {
        return;
    }
    if x1 < x0 {
        std::mem::swap(&mut x0, &mut x1);
    }
    if y1 < y0 {
        std::mem::swap(&mut y0, &mut y1);
    }
    let (xl, xr) = (x0.floor().max(0.0), (x1.ceil() - 1.0).min(cw as f64 - 1.0));
    let (yt, yb) = (y0.floor().max(0.0), (y1.ceil() - 1.0).min(ch as f64 - 1.0));
    if !(xl <= xr && yt <= yb) {
        return;
    }
    for py in yt as usize..=yb as usize {
        let p = py as f64;
        let oy = (p + 1.0).min(y1) - p.max(y0);
        if oy <= 0.0 {
            continue;
        }
        for px in xl as usize..=xr as usize {
            let q = px as f64;
            let ox = (q + 1.0).min(x1) - q.max(x0);
            if ox > 0.0 {
                emit(px, py, (ox * oy).min(1.0));
            }
        }
    }
}

// An edge of a ring that crosses scanlines — from `from` to `to`, a horizontal one is none — and the half-open range of
// `y` it crosses them in.
struct Edge {
    from: (f64, f64),
    to: (f64, f64),
    top: f64,
    bottom: f64,
}
// Pixels `x0..x1` of a row, every one of them at coverage `cov`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Run {
    x0: usize,
    x1: usize,
    cov: f32,
}
// Rings filled by scanline: each pixel row sampled at four sub-scanlines, each covered span adding its exact
// horizontal overlap into the row's coverage — a quarter of a pixel's area for each sub-scanline it covers the pixel
// at. Nonzero merges each region of nonzero winding (overlapping pieces of a stroke cover a pixel once); even-odd
// alternates. Each covered pixel emitted with its coverage, in (0, 1].
pub(crate) fn cover_rings(rings: &[Ring], even_odd: bool, cw: usize, ch: usize, shift: (f64, f64), emit: &mut dyn FnMut(usize, usize, f64)) -> Result<(), Oom> {
    ring_rows(rings, even_odd, cw, ch, shift, &mut |py, runs| {
        for run in runs {
            let c = f64::from(run.cov);
            if c > 0.0 {
                for px in run.x0..run.x1 {
                    emit(px, py, c.min(1.0));
                }
            }
        }
    })
}
// …each row they cover handed to `row` as its runs, in `x` order: a pixel some span covers only in part is a run of
// its own, its quarters summed as the spans that cover it go (sub-scanline by sub-scanline, left to right); every
// other pixel a span reaches it covers whole, so pixels the same sub-scanlines cover are one run — what a row costs is
// its spans, not its width (a clip of a chart's area, every frame, was a fifth of what a chart-drawing app ran).
fn ring_rows(rings: &[Ring], even_odd: bool, cw: usize, ch: usize, shift: (f64, f64), row: &mut dyn FnMut(usize, &[Run])) -> Result<(), Oom> {
    let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
    for &(_, y) in rings.iter().flatten() {
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    if !min_y.is_finite() || !max_y.is_finite() {
        return Ok(());
    }
    let y_start = (min_y + shift.1).floor().max(0.0);
    let y_end = ((max_y + shift.1).ceil() - 1.0).min(ch as f64 - 1.0);
    if y_start > y_end {
        return Ok(());
    }
    const S: usize = 4;
    let inv_s = 1.0 / S as f64;
    let mut edges: Vec<Edge> = Vec::new();
    for ring in rings {
        for (i, &from) in ring.iter().enumerate() {
            let to = ring[if i + 1 == ring.len() { 0 } else { i + 1 }];
            // (…one with a NaN `y` crosses none either)
            if from.1 < to.1 || to.1 < from.1 {
                edges.push(Edge { from, to, top: from.1.min(to.1), bottom: from.1.max(to.1) });
            }
        }
    }
    let sub_y = |py: usize, s: usize| py as f64 + (s as f64 + 0.5) * inv_s - shift.1;
    let mut gathered: Vec<&Edge> = Vec::new();
    let mut xs: Vec<(f64, i32)> = Vec::new();
    // Each sub-scanline's spans, on the row and in `x` order; the pixels some span covers only in part, and theirs.
    let mut spans: [Vec<(f64, f64)>; S] = Default::default();
    let (mut part, mut part_cov): (Vec<usize>, Vec<f32>) = (Vec::new(), Vec::new());
    // Where the number of sub-scanlines that reach a pixel changes, and by how much; the row's runs.
    let mut steps: Vec<(usize, i32)> = Vec::new();
    let mut runs: Vec<Run> = Vec::new();
    for py in y_start as usize..=y_end as usize {
        let (first, last) = (sub_y(py, 0), sub_y(py, S - 1));
        gathered.clear();
        gathered.extend(edges.iter().filter(|e| e.top <= last && e.bottom > first));
        if gathered.is_empty() {
            continue;
        }
        for (s, spans) in spans.iter_mut().enumerate() {
            spans.clear();
            let sy = sub_y(py, s);
            xs.clear();
            for &&Edge { from: p1, to: p2, top, bottom } in &gathered {
                if top <= sy && bottom > sy {
                    xs.push((shift.0 + p1.0 + (sy - p1.1) / (p2.1 - p1.1) * (p2.0 - p1.0), if p2.1 > p1.1 { 1 } else { -1 }));
                }
            }
            if xs.len() < 2 {
                continue;
            }
            xs.sort_by(|a, b| a.0.total_cmp(&b.0));
            // (…as much of the span as lies on the row: none of one with a NaN end)
            let mut span = |xa: f64, xb: f64| {
                if xa.is_nan() || xb.is_nan() {
                    return;
                }
                let (xa, xb) = (xa.max(0.0), xb.min(cw as f64));
                if xb > xa {
                    spans.push((xa, xb));
                }
            };
            if even_odd {
                for pair in xs.chunks_exact(2) {
                    span(pair[0].0, pair[1].0);
                }
            } else {
                let (mut w, mut start) = (0, 0.0);
                for &(x, dir) in &xs {
                    let prev = w;
                    w += dir;
                    if prev == 0 && w != 0 {
                        start = x;
                    } else if prev != 0 && w == 0 {
                        span(start, x);
                    }
                }
            }
        }
        // A span reaches pixels `first..=last`, covering all but its two end ones whole.
        let reach = |(xa, xb): (f64, f64)| (xa.floor() as usize, (xb.ceil() - 1.0) as usize);
        let overlap = |(xa, xb): (f64, f64), px: usize| xb.min(px as f64 + 1.0) - xa.max(px as f64);
        steps.clear();
        part.clear();
        for &span in spans.iter().flatten() {
            let (first, last) = reach(span);
            steps.push((first, 1));
            steps.push((last + 1, -1));
            part.extend([first, last].into_iter().filter(|&px| overlap(span, px) != 1.0));
        }
        if steps.is_empty() {
            continue;
        }
        part.sort_unstable();
        part.dedup();
        part_cov.clear();
        part_cov.resize(part.len(), 0.0);
        for &span in spans.iter().flatten() {
            let (first, last) = reach(span);
            let mut i = part.partition_point(|&px| px < first);
            while let Some(&px) = part.get(i).filter(|&&px| px <= last) {
                part_cov[i] = (f64::from(part_cov[i]) + overlap(span, px) * inv_s) as f32;
                i += 1;
            }
        }
        // (…sweeping the steps: between two, the pixels the same number of sub-scanlines cover, a quarter each — the
        // pixels covered in part split out, each with its own sum)
        steps.sort_unstable_by_key(|&(x, _)| x);
        runs.clear();
        let (mut depth, mut at, mut next_part) = (0, 0, 0);
        let mut i = 0;
        while let Some(&(x, _)) = steps.get(i) {
            if depth > 0 && x > at {
                let cov = depth as f32 * inv_s as f32;
                while let Some(&px) = part.get(next_part).filter(|&&px| px < x) {
                    if px > at {
                        runs.push(Run { x0: at, x1: px, cov });
                    }
                    runs.push(Run { x0: px, x1: px + 1, cov: part_cov[next_part] });
                    (at, next_part) = (px + 1, next_part + 1);
                }
                if x > at {
                    runs.push(Run { x0: at, x1: x, cov });
                }
            }
            while let Some(&(_, step)) = steps.get(i).filter(|&&(at, _)| at == x) {
                depth += step;
                i += 1;
            }
            at = x;
        }
        row(py, &runs);
    }
    Ok(())
}

// ── the paint ──
#[derive(Clone, Copy)]
pub(crate) struct Stop {
    pub(crate) offset: f64,
    pub(crate) r: f64,
    pub(crate) g: f64,
    pub(crate) b: f64,
    pub(crate) a: f64,
}
#[derive(Clone, Copy)]
pub(crate) enum Gradient {
    Linear { x0: f64, y0: f64, dx: f64, dy: f64, len2: f64 },
    Radial { x0: f64, y0: f64, r0: f64, dcx: f64, dcy: f64, dr: f64, a: f64 },
    Conic { a0: f64, x: f64, y: f64 },
    // A CSS radial gradient's: 0 at its centre, 1 on the ellipse of its semi-axes.
    Ellipse { x: f64, y: f64, rx: f64, ry: f64 },
}
// How a gradient goes from stop to stop: a canvas's, straight alpha, "the RGBA components … linearly interpolated"; or a
// CSS one's, premultiplied — repeating past its end stops or not.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Blending {
    Canvas,
    Css { repeats: bool },
}

pub(crate) enum Paint<'a> {
    Solid { col: Rgb, a: f64 },
    // clearRect: what it covers cleared, an edge in proportion.
    Clear,
    // A gradient: its stops, sorted, in the bitmap's space, where it interpolates them.
    Gradient { kind: Gradient, stops: Vec<Stop>, blending: Blending },
    // A pattern's tile, in the bitmap's space already, tiled on the axes it repeats; sampled through `inv` (its own
    // transform, inverted).
    Pattern { px: Cow<'a, [u8]>, w: usize, h: usize, rep_x: bool, rep_y: bool, inv: Matrix },
    // drawImage: the image's (sx, sy, sw, sh) drawn into the user-space rectangle (dx, dy, dw, dh) — nearest, or with
    // `smooth`, bilinear.
    Image(Image<'a>),
    // The painter's (paint.rs): the rectangle `size` of a paint from its point `from` on, `scale` of its units a px, laid at
    // `at` — and again every `step` on an axis it repeats on — with none between two or around them.
    Tiled { paint: Box<Paint<'a>>, from: [f64; 2], scale: [f64; 2], at: [f64; 2], size: [f64; 2], step: [Option<f64>; 2] },
    // …and a colour as deep as a blurred box is there, or as it is not (`inset`).
    Blurred { mask: &'a Blurred, at: [f64; 2], inset: bool, col: Rgb, a: f64 },
    // A line of text some of whose glyphs have colours of their own: the others in `ink`, those at its alpha where that is one
    // colour's (`opacity`) — placed in the bitmap's pixels, `ctm` the way from the user space.
    Lettering { line: Lettering<'a>, ink: Box<Paint<'a>>, opacity: f64, ctm: Matrix },
}

// A colour over another, neither premultiplied.
fn over_other((over, a): (Rgb, f64), (under, under_a): (Rgb, f64)) -> (Rgb, f64) {
    let keep = under_a * (1.0 - a);
    let all = a + keep;
    if all <= 0.0 {
        return (under, 0.0);
    }
    let mix = |over: f64, under: f64| (over * a + under * keep) / all;
    (Rgb { r: mix(over.r, under.r), g: mix(over.g, under.g), b: mix(over.b, under.b) }, all)
}

// …its coverage, its coloured glyphs, and those in the canvas's colour space.
pub(crate) struct Lettering<'a> {
    mask: &'a Mask,
    painting: &'a Painting,
    rgba: Cow<'a, [u8]>,
}

pub(crate) struct Image<'a> {
    pub(crate) px: Cow<'a, [u8]>,
    pub(crate) iw: usize,
    pub(crate) ih: usize,
    pub(crate) src: [f64; 4],
    pub(crate) dst: [f64; 4],
    // The source pixels per user-space unit, each axis (negative: mirrored).
    pub(crate) scale: (f64, f64),
    pub(crate) smooth: bool,
    // What a point next to its edge is mixed with, each axis.
    pub(crate) past: [Past; 2],
}
// The pixels a unit is long on each axis, under the matrix `m`.
pub(crate) fn axes_scale(m: &[f64; 6]) -> [f64; 2] {
    [m[0].hypot(m[1]), m[2].hypot(m[3])]
}
impl Image<'_> {
    // The whole of the `iw` × `ih` pixels `px`, smoothly stretched over `dst`.
    pub(crate) fn whole(px: &[u8], [iw, ih]: [u32; 2], dst: [f64; 4]) -> Image<'_> {
        let [w, h] = [iw, ih].map(f64::from);
        let (iw, ih) = (iw as usize, ih as usize);
        Image { px: px.into(), iw, ih, src: [0.0, 0.0, w, h], dst, scale: (w / dst[2], h / dst[3]), smooth: true, past: [Past::Held(0, iw), Past::Held(0, ih)] }
    }
}
// …past an image's edge: the pixel at the edge of these of its columns or rows, the first to the one after the last, or its
// other side's, where it is laid out again beside itself.
#[derive(Clone, Copy)]
pub(crate) enum Past {
    Held(usize, usize),
    Around(usize),
}
impl Past {
    // The column or row an index names.
    fn at(self, v: i64) -> usize {
        match self {
            Past::Held(first, end) => v.clamp(first as i64, end as i64 - 1) as usize,
            Past::Around(n) => v.rem_euclid(n as i64) as usize,
        }
    }
}

impl Image<'_> {
    // The source point a user-space point samples, on the image — where a destination too small for its scale to be a
    // number leaves none, the image's edge: a NaN would reach `composite`, which would store it as 0.
    fn source(&self, ux: f64, uy: f64) -> (f64, f64) {
        let on = |p: f64, extent: usize| if p.is_nan() { 0.0 } else { p.clamp(0.0, extent as f64) };
        (on(self.src[0] + (ux - self.dst[0]) * self.scale.0, self.iw), on(self.src[1] + (uy - self.dst[1]) * self.scale.1, self.ih))
    }
    // The byte offset of the source's nearest pixel to the user-space point — held at the image's edge: the destination
    // rectangle is clipped with the source (canvas_image.rs `clipped_rects`), so only a pixel its edge partly covers can
    // have a centre past it, and such a pixel takes the edge's colour in proportion to its coverage.
    fn nearest(&self, ux: f64, uy: f64) -> usize {
        let (sx, sy) = self.source(ux, uy);
        (self.past[1].at(floor(sy) as i64) * self.iw + self.past[0].at(floor(sx) as i64)) * 4
    }
    // The colour and alpha at the user-space point; `whole` as `Paint::sample`.
    fn sample(&self, ux: f64, uy: f64, whole: bool) -> Option<(Rgb, f64)> {
        let px = &self.px;
        if !self.smooth {
            let j = self.nearest(ux, uy);
            return if px[j + 3] > 0 {
                Some((Rgb { r: f64::from(px[j]), g: f64::from(px[j + 1]), b: f64::from(px[j + 2]) }, unit(px[j + 3])))
            } else {
                whole.then_some((Rgb { r: 0.0, g: 0.0, b: 0.0 }, 0.0))
            };
        }
        // The four pixels around the point, weighted by their nearness and premultiplied, so a transparent one
        // does not bleed its colour in — from the image, whatever the source rectangle: "When the filtering algorithm
        // requires a pixel value from outside the source rectangle but inside the original image data, then the value
        // from the original image data must be used", and from outside the image "the value from the nearest edge pixel".
        let (sx, sy) = self.source(ux, uy);
        let (gx, gy) = (sx - 0.5, sy - 0.5);
        let (fx, fy) = (floor(gx), floor(gy));
        let (tx, ty) = (gx - fx, gy - fy);
        let (x0, y0) = (fx as i64, fy as i64);
        let xs = [self.past[0].at(x0), self.past[0].at(x0 + 1)];
        let ys = [self.past[1].at(y0), self.past[1].at(y0 + 1)];
        let (mut r, mut g, mut b, mut a) = (0.0, 0.0, 0.0, 0.0);
        for k in 0..4 {
            let w = (if k & 1 == 1 { tx } else { 1.0 - tx }) * (if k >> 1 == 1 { ty } else { 1.0 - ty });
            if w <= 0.0 {
                continue;
            }
            let j = (ys[k >> 1] * self.iw + xs[k & 1]) * 4;
            let na = unit(px[j + 3]);
            r += f64::from(px[j]) * na * w;
            g += f64::from(px[j + 1]) * na * w;
            b += f64::from(px[j + 2]) * na * w;
            a += na * w;
        }
        if a <= 0.0 && !whole {
            return None;
        }
        let un = |c: f64| if a > 0.0 { c / a } else { 0.0 };
        Some((Rgb { r: un(r), g: un(g), b: un(b) }, a))
    }
}

impl Paint<'_> {
    // How opaque it is at the user-space point.
    pub(crate) fn alpha(&self, ux: f64, uy: f64) -> f64 {
        self.sample(ux, uy, false).map_or(0.0, |(_, a)| a)
    }
    // Whether the paint needs the user-space point of a pixel (the CTM inverted).
    fn sampled(&self) -> bool {
        !matches!(self, Paint::Solid { .. } | Paint::Clear)
    }

    // The colour and alpha the paint gives the user-space point (ux, uy) — None where it gives none (outside a
    // pattern that does not repeat, a degenerate gradient). `whole`: an image gives transparent black outside itself,
    // which a whole-canvas operator still composites.
    fn sample(&self, ux: f64, uy: f64, whole: bool) -> Option<(Rgb, f64)> {
        match self {
            Paint::Solid { col, a } => Some((*col, *a)),
            Paint::Clear => None,
            Paint::Gradient { kind, stops, blending } => Some(stop_colour(stops, gradient_t(kind, ux, uy)?, *blending)),
            &Paint::Pattern { ref px, w, h, rep_x, rep_y, inv } => {
                let (x, y) = apply(&inv, ux, uy);
                let (ix, iy) = (floor(x), floor(y));
                let ix = if rep_x { ix.rem_euclid(w as f64) } else if ix < 0.0 || ix >= w as f64 { return None } else { ix };
                let iy = if rep_y { iy.rem_euclid(h as f64) } else if iy < 0.0 || iy >= h as f64 { return None } else { iy };
                let i = (iy as usize * w + ix as usize) * 4;
                Some((Rgb { r: f64::from(px[i]), g: f64::from(px[i + 1]), b: f64::from(px[i + 2]) }, unit(px[i + 3])))
            }
            Paint::Image(image) => image.sample(ux, uy, whole),
            Paint::Tiled { paint, from, scale, at, size, step } => {
                let on = |p: f64, k: usize| {
                    let p = p - at[k];
                    let p = step[k].map_or(p, |step| p - floor(p / step) * step);
                    (p >= 0.0 && p < size[k]).then_some(p * scale[k] + from[k])
                };
                paint.sample(on(ux, 0)?, on(uy, 1)?, whole)
            }
            Paint::Blurred { mask, at, inset, col, a } => {
                let depth = mask.depth(ux - at[0], uy - at[1]);
                let depth = if *inset { 1.0 - depth } else { depth };
                (depth > 0.0).then_some((*col, a * depth))
            }
            Paint::Lettering { line, ink, opacity, ctm } => {
                let (x, y) = apply(ctm, ux, uy);
                let mask = line.mask;
                let [x, y] = [floor(x) - mask.x as f64, floor(y) - mask.y as f64];
                if x < 0.0 || y < 0.0 || x >= mask.width as f64 || y >= mask.height as f64 {
                    return None;
                }
                let i = y as usize * mask.width + x as usize;
                let px = &line.rgba[i * 4..i * 4 + 4];
                let own = (Rgb { r: f64::from(px[0]), g: f64::from(px[1]), b: f64::from(px[2]) }, unit(px[3]) * opacity);
                let Some((col, a)) = ink.sample(ux, uy, whole) else { return Some(own) };
                // (…the ink of the glyphs before a coloured one under it, that of those after it over it)
                let after = line.painting.over[i];
                let [under, over] = [mask.bytes[i].saturating_sub(after), after].map(|cover| (col, a * unit(cover)));
                Some(over_other(over, over_other(own, under)))
            }
        }
    }

    // The alpha the paint deposits at (ux, uy) before `globalAlpha`, which weights the shadow it casts: an image's
    // nearest source pixel's even where it draws smoothed.
    fn shadow_alpha(&self, ux: f64, uy: f64) -> f64 {
        match self {
            Paint::Image(image) => unit(image.px[image.nearest(ux, uy) + 3]),
            _ => self.sample(ux, uy, false).map_or(0.0, |(_, a)| a),
        }
    }
}
// A gradient's parameter at the user-space point, None where it paints nothing there.
fn gradient_t(kind: &Gradient, ux: f64, uy: f64) -> Option<f64> {
    match *kind {
        Gradient::Linear { x0, y0, dx, dy, len2 } => Some(((ux - x0) * dx + (uy - y0) * dy) / len2),
        Gradient::Conic { a0, x, y } => {
            let tau = std::f64::consts::TAU;
            let mut ang = ((uy - y).atan2(ux - x) - a0) % tau;
            if ang < 0.0 {
                ang += tau;
            }
            Some(ang / tau)
        }
        Gradient::Ellipse { x, y, rx, ry } => Some(((ux - x) / rx).hypot((uy - y) / ry)),
        // The largest ω that puts the point on the circle interpolated from the start circle to the end one, with a
        // radius ≥ 0 (§4.12.5.1.9).
        Gradient::Radial { x0, y0, r0, dcx, dcy, dr, a } => {
            let (px, py) = (ux - x0, uy - y0);
            let b = 2.0 * (px * dcx + py * dcy + r0 * dr);
            let c = px * px + py * py - r0 * r0;
            if a.abs() < 1e-9 {
                if b == 0.0 {
                    return None;
                }
                let omega = c / b;
                return (r0 + omega * dr >= 0.0).then_some(omega);
            }
            let disc = b * b - 4.0 * a * c;
            if disc < 0.0 {
                return None;
            }
            let sq = disc.sqrt();
            let (p, q) = ((b + sq) / (2.0 * a), (b - sq) / (2.0 * a));
            let (hi, lo) = (p.max(q), p.min(q));
            if r0 + hi * dr >= 0.0 {
                Some(hi)
            } else if r0 + lo * dr >= 0.0 {
                Some(lo)
            } else {
                None
            }
        }
    }
}
// The colour at `t`: interpolated between the stops around it, the end stops' outside them — or, repeating, theirs over
// again.
fn stop_colour(stops: &[Stop], t: f64, blending: Blending) -> (Rgb, f64) {
    let own = |s: &Stop| (Rgb { r: s.r, g: s.g, b: s.b }, s.a);
    let (first, last) = (&stops[0], &stops[stops.len() - 1]);
    let length = last.offset - first.offset;
    let t = if blending == (Blending::Css { repeats: true }) && length > 0.0 { t - floor((t - first.offset) / length) * length } else { t };
    if t <= first.offset {
        return own(first);
    }
    if t >= last.offset {
        return own(last);
    }
    for pair in stops.windows(2) {
        let (p, q) = (&pair[0], &pair[1]);
        // (…at a CSS one's hard edge, the colour after it: "the last color stop" there)
        if t + 1e-9 < q.offset || (blending == Blending::Canvas && t <= q.offset) {
            let span = q.offset - p.offset;
            let f = (t - p.offset) / if span == 0.0 { 1.0 } else { span };
            let a = p.a + (q.a - p.a) * f;
            if blending != Blending::Canvas {
                let mix = |c: f64, d: f64| if a > 0.0 { (c * p.a * (1.0 - f) + d * q.a * f) / a } else { 0.0 };
                return (Rgb { r: mix(p.r, q.r), g: mix(p.g, q.g), b: mix(p.b, q.b) }, a);
            }
            let lerp = |a: f64, b: f64| js_round(a + (b - a) * f);
            return (Rgb { r: lerp(p.r, q.r), g: lerp(p.g, q.g), b: lerp(p.b, q.b) }, a);
        }
    }
    own(last)
}

// How deep a box's blurred coverage is at each point of the plane: the painter's shadows (paint/shadows.rs). Its middle is
// as deep all along a side longer than the blur reaches, so it is kept for a box no longer than that — one for every box of
// the same corners and blur — at a resolution the blur leaves nothing finer than.
pub(crate) struct Blurred {
    depths: std::rc::Rc<Vec<f32>>,
    columns: usize,
    rows: usize,
    // How far around the box it goes, and its samples a px.
    reach: f64,
    scale: f64,
    // The box's own size, and that of the one it is kept for.
    size: [f64; 2],
    kept: [f64; 2],
}
impl Blurred {
    // How far a blur of the standard deviation `sigma` reaches.
    pub(crate) fn reach(sigma: f64) -> f64 {
        (3.0 * sigma).ceil()
    }
    // The size the box `size` of these `corners` (their radii from the top left clockwise) is kept at.
    pub(crate) fn kept(size: [f64; 2], corners: &[[f64; 2]; 4], sigma: f64) -> [f64; 2] {
        std::array::from_fn(|k| size[k].min(2.0 * (Blurred::reach(sigma) + corners.iter().map(|c| c[k]).fold(0.0, f64::max).ceil() + 1.0)))
    }
    // …blurred by the Gaussian of `sigma`: `rings` is the outline of a box of its `kept` size at the origin, `scale` how
    // many samples a px it is worth at the most.
    pub(crate) fn new(rings: &[Ring], size: [f64; 2], kept: [f64; 2], sigma: f64, scale: f64) -> Blurred {
        // (…a blur is as smooth sampled at an eighth of its deviation)
        const FINEST: f64 = 8.0;
        let longest = kept[0].max(kept[1]) + 2.0 * Blurred::reach(sigma);
        let most = if sigma >= 2.0 { 512.0 } else { 4096.0 } / longest;
        let scale = if sigma > 0.0 { scale.min(FINEST / sigma) } else { scale }.min(most);
        let reach = Blurred::reach(sigma) + 1.0 / scale;
        let [columns, rows] = kept.map(|k| ((k + 2.0 * reach) * scale).ceil() as usize + 1);
        let mut depths = vec![0f32; columns * rows];
        let placed: Vec<Ring> = rings.iter().map(|ring| ring.iter().map(|&(x, y)| ((x + reach) * scale, (y + reach) * scale)).collect()).collect();
        let _ = cover_rings(&placed, false, columns, rows, (0.0, 0.0), &mut |x, y, cov| depths[y * columns + x] = cov as f32);
        let depths = std::rc::Rc::new(gaussian(depths, columns, rows, sigma * scale));
        Blurred { depths, columns, rows, reach, scale, size, kept }
    }
    // …with the size of another box it is kept for.
    pub(crate) fn sized(&self, size: [f64; 2]) -> Blurred {
        Blurred { depths: self.depths.clone(), size, ..*self }
    }
    // The depth at a point from the box's top left corner: 1 where only the box reaches, 0 where it does not.
    fn depth(&self, x: f64, y: f64) -> f64 {
        let at = |p: f64, k: usize| {
            let half = self.kept[k] / 2.0;
            let p = if p > self.size[k] - half { p - self.size[k] + self.kept[k] } else { p.min(half) };
            (p + self.reach) * self.scale - 0.5
        };
        let (x, y) = (at(x, 0), at(y, 1));
        let (left, top) = (floor(x), floor(y));
        let (tx, ty) = (x - left, y - top);
        let sample = |x: f64, y: f64| {
            let inside = x >= 0.0 && y >= 0.0 && x < self.columns as f64 && y < self.rows as f64;
            if inside { f64::from(self.depths[y as usize * self.columns + x as usize]) } else { 0.0 }
        };
        let row = |y: f64| sample(left, y) * (1.0 - tx) + sample(left + 1.0, y) * tx;
        row(top) * (1.0 - ty) + row(top + 1.0) * ty
    }
}

// A plane blurred by a Gaussian of `sigma` samples, nothing beyond its edges.
fn gaussian(plane: Vec<f32>, columns: usize, rows: usize, sigma: f64) -> Vec<f32> {
    if sigma <= 0.0 {
        return plane;
    }
    gaussian_pass(&gaussian_pass(&plane, columns, rows, sigma, true), columns, rows, sigma, false)
}
// …along its rows (`horiz`) or its columns.
fn gaussian_pass(plane: &[f32], columns: usize, rows: usize, sigma: f64, horiz: bool) -> Vec<f32> {
    let radius = (3.0 * sigma).ceil() as isize;
    let weights: Vec<f32> = (-radius..=radius).map(|i| (-(i * i) as f64 / (2.0 * sigma * sigma)).exp() as f32).collect();
    let sum: f32 = weights.iter().sum();
    let (lines, length, line_step, step) = if horiz { (rows, columns, columns, 1) } else { (columns, rows, 1, columns) };
    let mut out = vec![0f32; plane.len()];
    for line in 0..lines {
        let base = line * line_step;
        for i in 0..length as isize {
            let (first, last) = ((i - radius).max(0), (i + radius).min(length as isize - 1));
            let total: f32 = (first..=last).map(|j| plane[base + j as usize * step] * weights[(j - i + radius) as usize]).sum();
            out[base + i as usize * step] = total / sum;
        }
    }
    out
}

// A pixel as much itself as `kept` says, and for the rest what it was, premultiplied.
fn mix(px: &mut [u8], was: [u8; 4], kept: f64) {
    let (now_a, was_a) = (f64::from(px[3]) * kept, f64::from(was[3]) * (1.0 - kept));
    let a = now_a + was_a;
    for (now, was) in px.iter_mut().zip(was).take(3) {
        *now = if a > 0.0 { byte((f64::from(*now) * now_a + f64::from(was) * was_a) / a) } else { 0 };
    }
    px[3] = byte(a);
}

// ── one drawing operation ──
struct Draw<'a> {
    cw: usize,
    ch: usize,
    clip: Option<&'a [u8]>,
    alpha: f64,
    op: Op,
    // The CTM inverted: a device pixel's user-space point.
    inv: Option<Matrix>,
    // The device pixel its first is: the canvas's own first, but in a picture of part of it (`filtered`).
    corner: (f64, f64),
}

impl Draw<'_> {
    fn user(&self, px: usize, py: usize) -> (f64, f64) {
        let inv = self.inv.as_ref().expect("a sampled paint has an invertible CTM");
        apply(inv, px as f64 + self.corner.0 + 0.5, py as f64 + self.corner.1 + 0.5)
    }
    // How much of a pixel the clip leaves, of 1.
    fn inside(&self, idx: usize) -> f64 {
        self.clip.map_or(1.0, |c| f64::from(c.get(idx).copied().unwrap_or(0)) / 255.0)
    }

    // Paint `shape` with `paint` into `buf`: its shadow first, then the shape itself, under the operator.
    fn run(&self, buf: &mut [u8], shape: &Shape<'_>, paint: &Paint<'_>, shadow: Option<&Shadow>) -> Result<(), Oom> {
        if let Some(shadow) = shadow.filter(|_| !matches!(paint, Paint::Clear)) {
            self.cast(buf, shape, paint, shadow)?;
        }
        // (…cleared where the shape is, whatever colour a paint of the `clear` operator is there)
        if matches!(paint, Paint::Clear) || matches!(self.op, Op::Clear) {
            shape.cover(self.cw, self.ch, (0.0, 0.0), &mut |px, py, cov| {
                let idx = py * self.cw + px;
                let cov = cov * self.inside(idx);
                let i = idx * 4;
                if cov >= 1.0 {
                    buf[i..i + 4].fill(0);
                } else {
                    buf[i + 3] = byte(f64::from(buf[i + 3]) * (1.0 - cov));
                }
            })?;
            return Ok(());
        }
        let whole = self.op.whole_canvas();
        let paint_px = |buf: &mut [u8], idx: usize, px: usize, py: usize, cov: f64| {
            let (ux, uy) = if paint.sampled() { self.user(px, py) } else { (0.0, 0.0) };
            match paint.sample(ux, uy, whole) {
                Some((col, a)) => composite(buf, idx * 4, col, clamp01(a * self.alpha * cov), self.op),
                // (…a point it gives no colour is one of the shape's that is clear)
                None if whole => buf[idx * 4..idx * 4 + 4].fill(0),
                None => {}
            }
        };
        if !whole {
            // (…what a solid colour leaves of a pixel it covers and hides whole, worked out once)
            let hidden = match paint {
                Paint::Solid { col, a } if matches!(self.op, Op::SourceOver) && a * self.alpha >= 1.0 => Some([byte(col.r), byte(col.g), byte(col.b), 255]),
                _ => None,
            };
            shape.cover(self.cw, self.ch, (-self.corner.0, -self.corner.1), &mut |px, py, cov| {
                let idx = py * self.cw + px;
                let inside = self.inside(idx);
                if let Some(color) = hidden.filter(|_| cov * inside >= 1.0) {
                    buf[idx * 4..idx * 4 + 4].copy_from_slice(&color);
                } else if inside > 0.0 {
                    paint_px(buf, idx, px, py, cov * inside);
                }
            })?;
            return Ok(());
        }
        // A whole-canvas operator: every pixel inside the clip is the operator's — blended where covered, cleared
        // where not.
        let mut plane = zeroed(self.cw * self.ch, 0f32)?;
        shape.cover(self.cw, self.ch, (0.0, 0.0), &mut |px, py, c| {
            let idx = py * self.cw + px;
            if c > f64::from(plane[idx]) {
                plane[idx] = c as f32;
            }
        })?;
        self.over_all(buf, |px, py| plane[py * self.cw + px], |buf, idx, c| paint_px(buf, idx, idx % self.cw, idx / self.cw, c));
        Ok(())
    }
    // Every pixel inside the clip `paint`ed where `cover` has it covered, by how much, and cleared where not.
    fn over_all(&self, buf: &mut [u8], cover: impl Fn(usize, usize) -> f32, paint: impl Fn(&mut [u8], usize, f64)) {
        for idx in 0..self.cw * self.ch {
            let inside = self.inside(idx);
            if inside <= 0.0 {
                continue;
            }
            let i = idx * 4;
            let was = [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]];
            let c = cover(idx % self.cw, idx / self.cw);
            if c > 0.0 {
                paint(buf, idx, f64::from(c));
            } else {
                buf[i..i + 4].fill(0);
            }
            if inside < 1.0 {
                mix(&mut buf[i..i + 4], was, inside);
            }
        }
    }

    // Cast the shadow (§4.12.5.1.17): the shape's coverage, moved by the offset and weighted by the alpha the paint
    // deposits, blurred, tinted with the shadow colour and composited under the operator, before the shape is: a
    // whole-canvas one leaves the shape no more of the canvas than the shadow did. The coverage is gathered on a plane that
    // reaches past the canvas by the blur's reach (`Shadow::reach`), so ink just off the canvas still blurs onto it. One cast
    // under `clear` clears all of the canvas the clip leaves (Chrome 159, Firefox 162) — a shape of no size, none of it (Firefox;
    // HTML has a `fillRect()` of one do nothing).
    fn cast(&self, buf: &mut [u8], shape: &Shape<'_>, paint: &Paint<'_>, shadow: &Shadow) -> Result<(), Oom> {
        if matches!(self.op, Op::Clear) {
            if shape.bounds().is_some_and(|[l, t, r, b]| l < r && t < b) {
                self.over_all(buf, |_, _| 0.0, |_, _, _| ());
            }
            return Ok(());
        }
        let (cw, ch) = (self.cw, self.ch);
        let m = shadow.reach(cw, ch) as f64;
        let whole = self.op.whole_canvas();
        let none = |buf: &mut [u8]| {
            if whole {
                self.over_all(buf, |_, _| 0.0, |_, _, _| ());
            }
            Ok(())
        };
        // (…only where the moved shape, grown by the reach, meets the canvas grown by it: a plane of that, its device
        // origin at (x0, y0) — whatever lies outside it is coverage none of the canvas's pixels can receive)
        let Some([l, t, r, b]) = shape.bounds() else { return none(buf) };
        let (ox, oy) = shadow.offset;
        let span = |lo: f64, hi: f64, n: usize| ((lo.floor() - m).max(-m), (hi.ceil() + m).min(n as f64 + m));
        let ((x0, x1), (y0, y1)) = (span(l + ox, r + ox, cw), span(t + oy, b + oy, ch));
        if !(x0 < x1 && y0 < y1 && x1 > 0.0 && y1 > 0.0 && x0 < cw as f64 && y0 < ch as f64) {
            return none(buf);
        }
        let (pw, ph) = ((x1 - x0) as usize, (y1 - y0) as usize);
        let mut plane = zeroed(pw * ph, 0f32)?;
        let shift = (ox - x0, oy - y0);
        shape.cover(pw, ph, shift, &mut |px, py, cov| {
            let a = match paint {
                Paint::Solid { a, .. } => *a,
                _ => {
                    let (ux, uy) = apply(self.inv.as_ref().expect("a sampled paint has an invertible CTM"), px as f64 - shift.0 + 0.5, py as f64 - shift.1 + 0.5);
                    paint.shadow_alpha(ux, uy)
                }
            };
            if a > 0.0 {
                let idx = py * pw + px;
                let c = cov * a;
                if c > f64::from(plane[idx]) {
                    plane[idx] = c as f32;
                }
            }
        })?;
        let plane = blur(plane, pw, ph, shadow.width)?;
        let tint = |buf: &mut [u8], idx: usize, cov: f64| composite(buf, idx * 4, shadow.col, clamp01(shadow.a * self.alpha * cov), self.op);
        if whole {
            let cover = |x: usize, y: usize| {
                let (x, y) = (x as f64 - x0, y as f64 - y0);
                if x >= 0.0 && y >= 0.0 && x < pw as f64 && y < ph as f64 { plane[y as usize * pw + x as usize] } else { 0.0 }
            };
            self.over_all(buf, cover, tint);
            return Ok(());
        }
        let (cx0, cy0) = (x0.max(0.0) as usize, y0.max(0.0) as usize);
        let (cx1, cy1) = (x1.min(cw as f64) as usize, y1.min(ch as f64) as usize);
        for y in cy0..cy1 {
            for x in cx0..cx1 {
                let sc = plane[(y as f64 - y0) as usize * pw + (x as f64 - x0) as usize];
                let idx = y * cw + x;
                let inside = self.inside(idx);
                if sc <= 0.0 || inside <= 0.0 {
                    continue;
                }
                tint(buf, idx, f64::from(sc) * inside);
            }
        }
        Ok(())
    }
}

struct Shadow {
    col: Rgb,
    a: f64,
    offset: (f64, f64),
    width: usize,
}

impl Shadow {
    fn reach(&self, cw: usize, ch: usize) -> usize {
        blur_reach(self.width, cw, ch)
    }
}

// The width of the box whose three passes blur as the Gaussian a `shadowBlur` of `blur` asks for (§4.12.5.1.17: σ is half
// the blur): the one Filter Effects 1 gives `feGaussianBlur`, and Skia and Firefox take for a shadow's blur too.
pub(crate) fn blur_box(blur: f64) -> usize {
    let sigma = blur.max(0.0) / 2.0;
    (sigma * 3.0 * std::f64::consts::TAU.sqrt() / 4.0 + 0.5).floor() as usize
}
// How far a blur by boxes `width` wide carries coverage onto a `cw` × `ch` canvas, px: half a box in each pass — no
// further than the canvas is long, past which a blur that wide has spread whatever lies there thinner than it shows.
pub(crate) fn blur_reach(width: usize, cw: usize, ch: usize) -> usize {
    (3 * width.div_ceil(2)).min(cw.max(ch))
}

// A Gaussian approximated by three separable box blurs `width` wide.
fn blur(plane: Vec<f32>, w: usize, h: usize, width: usize) -> Result<Vec<f32>, Oom> {
    boxed(boxed(plane, w, h, width, true)?, w, h, width, false)
}
// …along rows (`horiz`) or columns: where the box is even, one half a pixel to the left, one half a pixel to the right, and
// one a pixel wider.
fn boxed(plane: Vec<f32>, w: usize, h: usize, width: usize, horiz: bool) -> Result<Vec<f32>, Oom> {
    if width < 2 {
        return Ok(plane);
    }
    let (mut a, mut b) = (plane, zeroed(w * h, 0f32)?);
    let half = width / 2;
    let boxes = if width % 2 == 1 { [(half, half); 3] } else { [(half, half - 1), (half - 1, half), (half, half)] };
    for reach in boxes {
        box_blur(&a, &mut b, w, h, reach, horiz);
        std::mem::swap(&mut a, &mut b);
    }
    Ok(a)
}
// What is past the edges of a picture a filter blurs: what is at them — nothing, where the picture has room for its ink — or
// the picture again, mirrored.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Edges {
    Held,
    Mirrored,
}
// How far the blur of a filter of the deviation `sigma` px reaches.
pub(crate) fn filter_reach(sigma: f64) -> f64 {
    (3.0 * sigma).ceil() + 1.0
}
// RGBA pixels, rows of `w`, blurred by a Gaussian of `sigma` px each way (Filter Effects 1 `feGaussianBlur`), premultiplied.
pub(crate) fn blur_pixels(rgba: &mut [u8], w: usize, sigma: [f64; 2], edges: Edges) -> Result<(), Oom> {
    let h = rgba.len() / 4 / w.max(1);
    let plane = |rgba: &[u8], channel: Option<usize>| {
        let mut plane = zeroed(w * h, 0f32)?;
        for (depth, px) in plane.iter_mut().zip(rgba.chunks_exact(4)) {
            *depth = channel.map_or(1.0, |c| f32::from(px[c])) * f32::from(px[3]);
        }
        smoothed(plane, w, h, sigma, edges)
    };
    let depths = plane(rgba, None)?;
    for channel in 0..3 {
        let colors = plane(rgba, Some(channel))?;
        for ((px, color), depth) in rgba.chunks_exact_mut(4).zip(colors).zip(&depths) {
            px[channel] = if *depth > 0.0 { byte(f64::from(color) / f64::from(*depth)) } else { 0 };
        }
    }
    for (px, depth) in rgba.chunks_exact_mut(4).zip(depths) {
        px[3] = byte(f64::from(depth));
    }
    Ok(())
}
// The shadow of RGBA pixels, rows of `w`, drawn under them: as deep as they are, `offset` px from them, blurred, in a colour.
pub(crate) fn drop_shadow(rgba: &mut [u8], w: usize, [dx, dy]: [f64; 2], sigma: [f64; 2], col: Rgb, a: f64) -> Result<(), Oom> {
    let h = rgba.len() / 4 / w.max(1);
    let mut plane = zeroed(w * h, 0f32)?;
    // (…half a pixel to the left and up, as Chrome and Firefox move one)
    let (dx, dy) = ((dx - 0.5).ceil() as i64, (dy - 0.5).ceil() as i64);
    let from = |to: usize, by: i64, n: usize| usize::try_from((to as i64).saturating_sub(by)).ok().filter(|&v| v < n);
    for y in 0..h {
        let Some(sy) = from(y, dy, h) else { continue };
        for x in 0..w {
            let Some(sx) = from(x, dx, w) else { continue };
            plane[y * w + x] = f32::from(rgba[(sy * w + sx) * 4 + 3]);
        }
    }
    for (i, depth) in smoothed(plane, w, h, sigma, Edges::Held)?.into_iter().enumerate().filter(|&(_, depth)| depth > 0.0) {
        composite(rgba, i * 4, col, clamp01(f64::from(depth) / 255.0 * a), Op::DestinationOver);
    }
    Ok(())
}
// A plane blurred as a filter blurs: by the Gaussian itself where a deviation is under two pixels, which boxes of whole ones are
// too coarse for.
fn smoothed(mut plane: Vec<f32>, w: usize, h: usize, sigma: [f64; 2], edges: Edges) -> Result<Vec<f32>, Oom> {
    const COARSE: f64 = 2.0;
    for (sigma, horiz) in [(sigma[0], true), (sigma[1], false)] {
        if sigma <= 0.0 {
            continue;
        }
        // (…a mirrored picture is its mean blurred any further than its own length and a half)
        let n = if horiz { w } else { h };
        let sigma = sigma.min(1e6);
        let sigma = if edges == Edges::Mirrored { sigma.min(1.5 * n as f64) } else { sigma };
        let past = if edges == Edges::Mirrored { filter_reach(sigma) as usize } else { 0 };
        let (pw, ph) = if horiz { (w + 2 * past, h) } else { (w, h + 2 * past) };
        if past > 0 {
            let at = |i: usize| {
                let i = (i as i64 - past as i64).rem_euclid(2 * n as i64) as usize;
                if i < n { i } else { 2 * n - 1 - i }
            };
            plane = sampled(&plane, w, [pw, ph], |x, y| if horiz { (at(x), y) } else { (x, at(y)) })?;
        }
        plane = if sigma < COARSE { gaussian_pass(&plane, pw, ph, sigma, horiz) } else { boxed(plane, pw, ph, blur_box(2.0 * sigma), horiz)? };
        if past > 0 {
            plane = sampled(&plane, pw, [w, h], |x, y| if horiz { (x + past, y) } else { (x, y + past) })?;
        }
    }
    Ok(plane)
}
// The plane `w` × `h` of the samples of `plane`, rows of `columns`, at the places `at` says.
fn sampled(plane: &[f32], columns: usize, [w, h]: [usize; 2], at: impl Fn(usize, usize) -> (usize, usize)) -> Result<Vec<f32>, Oom> {
    let mut out = zeroed(w * h, 0f32)?;
    for (i, v) in out.iter_mut().enumerate() {
        let (x, y) = at(i % w, i / w);
        *v = plane[y * columns + x];
    }
    Ok(out)
}
// RGBA pixels, rows of `w`, made the shadow of what they show: as deep as they are, blurred by a shadow's `blur`, in one
// colour — a text's for the painter (paint/text.rs), which its line and its decorations cast together. As they are where
// that is too large to allocate.
pub(crate) fn shadow_of(rgba: &mut [u8], w: usize, amount: f64, rgb: [u8; 3]) {
    let h = rgba.len() / 4 / w.max(1);
    let plane: Vec<f32> = rgba.chunks_exact(4).map(|px| f32::from(px[3])).collect();
    let Ok(plane) = blur(plane, w, h, blur_box(amount)) else { return };
    for (px, depth) in rgba.chunks_exact_mut(4).zip(plane) {
        px[..3].copy_from_slice(&rgb);
        px[3] = depth.round() as u8;
    }
}
// One box-blur pass along rows (`horiz`) or columns, a window of so many samples `before` and `after` each sliding along
// them, edges clamped.
fn box_blur(src: &[f32], dst: &mut [f32], w: usize, h: usize, (before, after): (usize, usize), horiz: bool) {
    let win = (before + after + 1) as f64;
    let (lines, len, step) = if horiz { (h, w, 1) } else { (w, h, w) };
    let (before, after) = (before as isize, after as isize);
    let at = |base: usize, i: isize| f64::from(src[base + step * i.clamp(0, len as isize - 1) as usize]);
    for line in 0..lines {
        let base = if horiz { line * w } else { line };
        // (…a window wider than the line no longer to add up than it is)
        let last = len as isize - 1;
        let mut sum = at(base, 0) * before as f64 + at(base, last) * (after - last).max(0) as f64;
        for i in 0..=after.min(last) {
            sum += at(base, i);
        }
        for i in 0..len as isize {
            dst[base + step * i as usize] = (sum / win) as f32;
            sum += at(base, i + after + 1) - at(base, i - before);
        }
    }
}

// ── the ops ──
pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "canvasRect", canvas_rect);
    crate::dom::register(scope, ns, "canvasDrawPath", canvas_draw_path);
    crate::dom::register(scope, ns, "canvasClip", canvas_clip);
    crate::dom::register(scope, ns, "imageDataAllocate", image_data_allocate);
    crate::dom::register(scope, ns, "imageDataCheck", image_data_check);
    crate::dom::register(scope, ns, "imageDataArrayOver", image_data_array_over);
    crate::dom::register(scope, ns, "canvasFocusRing", canvas_focus_ring);
    crate::dom::register(scope, ns, "canvasGetImageData", canvas_get_image_data);
    crate::dom::register(scope, ns, "canvasPutImageData", canvas_put_image_data);
}

// The bytes of a `Uint8ClampedArray` / `Uint8Array`: where they lie, and how many there are (none for a detached one).
pub(crate) fn bytes_span(val: v8::Local<'_, v8::Value>) -> Option<(*mut u8, usize)> {
    let view = v8::Local::<v8::ArrayBufferView>::try_from(val).ok()?;
    let (ptr, n) = (view.data() as *mut u8, view.byte_length());
    (n != 0 && !ptr.is_null()).then_some((ptr, n))
}
// …to write in place. An op takes at most ONE array so: every other it reads is `bytes_read`, which copies one that
// shares its bytes.
pub(crate) fn bytes_mut<'a>(val: v8::Local<'a, v8::Value>) -> Option<&'a mut [u8]> {
    let (ptr, n) = bytes_span(val)?;
    // SAFETY: the view's own bytes past its offset, valid for the op (no JS runs while it holds them), and borrowed by
    // nothing else (`bytes_read` copies whatever overlaps them).
    Some(unsafe { std::slice::from_raw_parts_mut(ptr, n) })
}
// …to read: borrowed where they do not overlap `written` (the array the op writes, if any), copied where they do — a
// canvas drawn onto itself reads its pixels from before the draw.
pub(crate) fn bytes_read<'a>(val: v8::Local<'a, v8::Value>, written: Option<(*mut u8, usize)>) -> Option<Cow<'a, [u8]>> {
    let (ptr, n) = bytes_span(val)?;
    // SAFETY: as `bytes_mut`, read only while the op runs.
    let bytes: &'a [u8] = unsafe { std::slice::from_raw_parts(ptr, n) };
    let overlaps = written.is_some_and(|(w, wn)| (ptr as usize) < w as usize + wn && (w as usize) < ptr as usize + n);
    Some(if overlaps { Cow::Owned(bytes.to_vec()) } else { Cow::Borrowed(bytes) })
}
// Throw a RangeError for a buffer an op could not have (`Oom`).
pub(crate) fn throw_oom(scope: &mut v8::PinScope<'_, '_>) {
    if let Some(msg) = v8::String::new(scope, "the canvas's pixels are too large to hold") {
        let e = v8::Exception::range_error(scope, msg);
        scope.throw_exception(e);
    }
}

// The stops of a flat `[count, offset, r, g, b, a, …]`, "the color specified for that stop, converted to the context's
// color space".
fn stops_of(flat: &[f64], to: Space) -> Vec<Stop> {
    let n = flat.first().map_or(0, |&n| n as usize);
    let stop = |s: &[f64]| {
        let Rgb { r, g, b } = in_space(to, Rgb { r: s[1], g: s[2], b: s[3] });
        Stop { offset: s[0], r, g, b, a: s[4] }
    };
    flat.get(1..1 + 5 * n).unwrap_or(&[]).chunks_exact(5).map(stop).collect()
}

// The paint of a drawing op, flat: `[0, r, g, b, a]` a solid sRGB colour; `[1]` clearRect; `[2, x0, y0, x1, y1, …stops]`
// linear, `[3, x0, y0, r0, x1, y1, r1, …stops]` radial, `[4, angle, x, y, …stops]` conic, stops `[count, offset, r, g, b,
// a, …]` sRGB; `[5, w, h, repeatX, repeatY, space, …matrix]` the pattern tile `pixels` in its colour space and under its own
// transform; `[6, w, h, space, sx, sy, sw, sh, dx, dy, dw, dh, smoothing]` drawImage of `pixels`, a pattern's and an image's
// `space` the colour space of their pixels (`Space::of_code`).
const CLEAR: [f64; 1] = [1.0];
const FOCUS_RING_PAINT: [f64; 5] = [0.0, 0.0, 0.0, 0.0, 1.0];

// What `canvasRect` draws, and whether it draws at all: no rectangle with an argument that is not finite, nor a clear of one
// with no area — a stroke's is the line it is, as long as it has a width or a height, and so is a fill's, of which a
// whole-canvas operator leaves nothing (Chrome and Firefox, where HTML has it do nothing).
pub(crate) const FILL_RECT: u32 = 0;
const CLEAR_RECT: u32 = 1;
const STROKE_RECT: u32 = 2;
fn rect_draws(how: u32, [x, y, w, h]: [f64; 4]) -> bool {
    [x, y, w, h].iter().all(|v| v.is_finite()) && if how == CLEAR_RECT { w != 0.0 && h != 0.0 } else { w != 0.0 || h != 0.0 }
}
// …the shape a user-space rectangle fills: its device box where the CTM keeps it axis-aligned (no rotation or shear), its
// corners' ring otherwise.
fn rect_shape(m: Matrix, rect @ [x, y, w, h]: [f64; 4]) -> Shape<'static> {
    if m[1] == 0.0 && m[2] == 0.0 {
        return Shape::Box([m[0] * x + m[4], m[3] * y + m[5], m[0] * (x + w) + m[4], m[3] * (y + h) + m[5]]);
    }
    Shape::Rings { rings: Path::rect(m, rect).fill_rings(), even_odd: false }
}

// __dom.canvasRect(state, how, x, y, w, h): `draw_rect`, every number one already, as the binding converted it.
fn canvas_rect(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = crate::canvas_state::handle(scope, args.get(0)) else { return };
    let how = args.get(1).uint32_value(scope).unwrap_or(FILL_RECT);
    let rect: [f64; 4] = std::array::from_fn(|i| v8::Local::<v8::Number>::try_from(args.get(i as i32 + 2)).map_or(f64::NAN, |n| n.value()));
    draw_rect(scope, h, how, rect);
}
// `fillRect` (`FILL_RECT`), `clearRect` (`CLEAR_RECT`: the covered pixels cleared, a partly covered edge in proportion,
// inside the clip — whatever the fill style, `globalAlpha` or the shadow) or `strokeRect` (`STROKE_RECT`: the rectangle's
// closed path stroked as `stroke()` would, its corners honouring `lineJoin` and `miterLimit`, the stroke scaling and
// rotating with the CTM) — a page's, and the painter's backgrounds and borders (paint.rs).
pub(crate) fn draw_rect(scope: &mut v8::PinScope<'_, '_>, h: &CanvasStateHandle, how: u32, rect: [f64; 4]) {
    if !rect_draws(how, rect) {
        return;
    }
    if how == STROKE_RECT {
        let (rings, _) = { let s = h.state(); Path::rect(s.m, rect).rings(STROKE, &s) };
        return draw_style(scope, h, crate::canvas_state::STROKE, &Shape::Rings { rings, even_odd: false });
    }
    let m = h.state().m;
    let shape = rect_shape(m, rect);
    if how == CLEAR_RECT {
        let none = v8::null(scope).into();
        draw(scope, h, false, &shape, &CLEAR, none);
    } else {
        draw_style(scope, h, crate::canvas_state::FILL, &shape);
    }
}

// __dom.canvasDrawPath(state, how, path, baked): a path array — a Path2D's, or the context's current default path, whose
// points are device space already (`baked`) — filled by the nonzero or the even-odd rule with the fill style or stroked with
// the stroke style. Nothing for a path of no subpaths.
fn canvas_draw_path(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = crate::canvas_state::handle(scope, args.get(0)) else { return };
    let how = args.get(1).uint32_value(scope).unwrap_or(crate::canvas_path::FILL_NONZERO);
    let baked = args.get(3).boolean_value(scope);
    draw_path(scope, h, how, args.get(2), baked);
}
// __dom.canvasFocusRing(state, canvas, element, path, baked): `drawFocusIfNeeded()`: "If element is not focused or is not a
// descendant of context's canvas element, then return" — else the path's focus ring (`FOCUS_RING`: a UA decoration, not an
// author stroke: a plain line, opaque and source-over, the clip alone applying).
fn canvas_focus_ring(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = crate::canvas_state::handle(scope, args.get(0)) else { return };
    let (Some(canvas), Some(element)) = (crate::node_handle::nid_of(scope, args.get(1)), crate::node_handle::nid_of(scope, args.get(2))) else { return };
    let arena = &crate::dom::dom(scope).arena;
    if element == canvas || crate::focus::document_focus(arena, canvas) != Some(element) || !arena.is_inclusive_ancestor(canvas, element) {
        return;
    }
    let baked = args.get(4).boolean_value(scope);
    draw_path(scope, h, FOCUS_RING, args.get(3), baked);
}
fn draw_path(scope: &mut v8::PinScope<'_, '_>, h: &CanvasStateHandle, how: u32, path: v8::Local<'_, v8::Value>, baked: bool) {
    let (rings, even_odd) = {
        let path = crate::dom::f64_arg(path);
        if crate::canvas_path::path_empty(&path) {
            return;
        }
        let s = h.state();
        let Some(path) = Path::of(&path, s.m, baked) else { return };
        path.rings(how, &s)
    };
    let shape = Shape::Rings { rings, even_odd };
    match how {
        FOCUS_RING => {
            let none = v8::null(scope).into();
            draw(scope, h, true, &shape, &FOCUS_RING_PAINT, none);
        }
        STROKE => draw_style(scope, h, crate::canvas_state::STROKE, &shape),
        _ => draw_style(scope, h, crate::canvas_state::FILL, &shape),
    }
}

// A shape drawn with the state's fill or stroke style (`slot`): its gradient's or its pattern's paint (canvas_paint.rs
// `paint_data`), else its solid colour.
pub(crate) fn draw_style(scope: &mut v8::PinScope<'_, '_>, h: &CanvasStateHandle, slot: usize, shape: &Shape<'_>) {
    let (data, own) = style_data(scope, h, slot);
    draw(scope, h, false, shape, &data, own);
}
// …and a line of text's masks, each over the last, and all of them over the shadows of all (Chrome and Firefox).
// — but to an operator that clears what is outside of a shape the line is one source, its glyphs in it each over the last:
// Firefox's, and Chrome's but that it has `globalAlpha` thin each glyph, and `copy` keep one shape of them. And so it is to any
// but `source-over` where it casts a shadow, each glyph thinned by `globalAlpha` first (both).
pub(crate) fn draw_text(scope: &mut v8::PinScope<'_, '_>, h: &CanvasStateHandle, slot: usize, masks: &[Mask]) {
    let (op, casts) = (h.state().op(), h.state().shadow.a > 0.0);
    if masks.len() > 1 && (op.whole_canvas() || casts && !matches!(op, Op::SourceOver)) {
        return draw_as_one(scope, h, slot, masks, casts);
    }
    let parts: &[Part] = if masks.len() > 1 && casts { &[Part::Shadow, Part::Shape] } else { &[Part::Whole] };
    for &part in parts {
        for mask in masks {
            draw_mask(scope, h, slot, mask, part);
        }
    }
}
fn draw_as_one(scope: &mut v8::PinScope<'_, '_>, h: &CanvasStateHandle, slot: usize, masks: &[Mask], thinned: bool) {
    // (…as far as its glyphs go: one off the canvas has its shadow on it)
    let left = masks.iter().map(|mask| mask.x).min().unwrap_or(0);
    let top = masks.iter().map(|mask| mask.y).min().unwrap_or(0);
    let right = masks.iter().map(|mask| mask.x + mask.width as i64).max().unwrap_or(0);
    let bottom = masks.iter().map(|mask| mask.y + mask.height as i64).max().unwrap_or(0);
    let (w, hgt) = ((right - left) as usize, (bottom - top) as usize);
    let [l, t, r, b] = [left, top, right, bottom].map(|v| v as f64);
    let Ok(mut px) = zeroed(w * hgt * 4, 0u8) else { return throw_oom(scope) };
    let (data, own) = style_data(scope, h, slot);
    let ctm = h.state().m;
    let alpha = if thinned { h.state().alpha } else { 1.0 };
    let to = Target { own: Space::of_code(h.color_space_code()), written: None, ctm, alpha, op: Op::SourceOver };
    let draw = Draw { cw: w, ch: hgt, clip: None, alpha, op: Op::SourceOver, inv: invert(&ctm), corner: (l, t) };
    for mask in masks {
        let Some(paint) = mask.paint(&to, &data, own) else { continue };
        if draw.run(&mut px, &mask.shape(&mask.covered()), &paint, None).is_err() {
            return throw_oom(scope);
        }
    }
    // (…a tile of the canvas's own pixels)
    let inv = [ctm[0], ctm[1], ctm[2], ctm[3], ctm[4] - l, ctm[5] - t];
    let line = Paint::Pattern { px: px.into(), w, h: hgt, rep_x: false, rep_y: false, inv };
    draw_with(scope, h, if thinned { Part::Thinned } else { Part::Whole }, &Shape::Box([l, t, r, b]), |_| Some(line));
}
fn draw_mask(scope: &mut v8::PinScope<'_, '_>, h: &CanvasStateHandle, slot: usize, mask: &Mask, part: Part) {
    let (data, own) = style_data(scope, h, slot);
    draw_with(scope, h, part, &mask.shape(&mask.covered()), |to| mask.paint(to, &data, own));
}
impl Mask {
    // What it covers: its ink, and, where some of its glyphs have colours of their own, all that they reach.
    fn covered(&self) -> Cow<'_, [u8]> {
        self.painting.as_ref().map_or(Cow::Borrowed(&self.bytes[..]), |painting| {
            self.bytes.iter().zip(painting.rgba.chunks_exact(4)).map(|(&ink, px)| if ink > 0 || px[3] > 0 { 255 } else { 0 }).collect()
        })
    }
    fn shape<'a>(&self, covered: &'a [u8]) -> Shape<'a> {
        Shape::Mask { mask: covered, w: self.width, h: self.height, x: self.x, y: self.y }
    }
    // …and what that is painted with: the paint of `data`, those glyphs in their own colours.
    fn paint<'p>(&'p self, to: &Target, data: &[f64], pixels: v8::Local<'p, v8::Value>) -> Option<Paint<'p>> {
        let ink = to.paint_of(data, pixels)?;
        let Some(painting) = &self.painting else { return Some(ink) };
        let mut rgba = Cow::Borrowed(&painting.rgba[..]);
        if to.own != SRGB {
            convert_buffer(SRGB, to.own, rgba.to_mut());
        }
        let opacity = if let Paint::Solid { a, .. } = ink { a } else { 1.0 };
        Some(Paint::Lettering { line: Lettering { mask: self, painting, rgba }, ink: Box::new(ink), opacity, ctm: to.ctm })
    }
}
// The paint in the slot, as `Target::paint_of` takes it.
fn style_data<'s>(scope: &mut v8::PinScope<'s, '_>, h: &CanvasStateHandle, slot: usize) -> (Vec<f64>, v8::Local<'s, v8::Value>) {
    if let Some((data, own)) = h.object(scope, slot).and_then(|p| crate::canvas_paint::paint_data(scope, p)) {
        return (data, own.map_or_else(|| v8::null(scope).into(), Into::into));
    }
    let s = h.state();
    let c = if slot == crate::canvas_state::FILL { &s.fill } else { &s.stroke };
    (vec![0.0, f64::from(c.rgb[0]), f64::from(c.rgb[1]), f64::from(c.rgb[2]), c.a], v8::null(scope).into())
}

// What of a drawing operation is drawn: the shape over its shadow, `globalAlpha` in its paint already or not, one of them
// alone, or the shape as if the state had no more than its clip and its CTM.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Whole,
    Thinned,
    Shadow,
    Shape,
    Plain,
}

// One drawing operation on the context's bitmap, in its colour space, made now where it has none (`Draw::run`): under
// its state (canvas_state.rs) — its clip, CTM, `globalAlpha`, compositing operator, filter and shadow — or, `plain`, opaque and
// source-over with no shadow or filter, the clip still applying. `pixels` a pattern's or an image's.
pub(crate) fn draw(scope: &mut v8::PinScope<'_, '_>, h: &CanvasStateHandle, plain: bool, shape: &Shape<'_>, paint: &[f64], pixels: v8::Local<'_, v8::Value>) {
    draw_with(scope, h, if plain { Part::Plain } else { Part::Whole }, shape, |to| to.paint_of(paint, pixels));
}
// …with the paint `paint` makes for it.
fn draw_with<'p>(scope: &mut v8::PinScope<'_, '_>, h: &CanvasStateHandle, part: Part, shape: &Shape<'_>, paint: impl FnOnce(&Target) -> Option<Paint<'p>>) {
    let bitmap = match h.drawable_bitmap(scope) {
        Ok(Some(bitmap)) => bitmap,
        Ok(None) => return,
        Err(Oom) => return throw_oom(scope),
    };
    let [cw, ch] = h.size();
    let own = Space::of_code(h.color_space_code());
    let plain = part == Part::Plain;
    // (…copied out of the state: none of its strings or its dash list, on an op a draw loop makes by the thousand)
    let (ctm, alpha, op, shadow_color, shadow_a, shadow_blur, shadow_offset, filter) = {
        let s = h.state();
        (s.m, s.alpha, s.op(), s.shadow.rgb, s.shadow.a, s.shadow_blur, (s.shadow_x, s.shadow_y), s.filter.clone().filter(|f| !plain && f.applies()))
    };
    let alpha = if plain || part == Part::Thinned { 1.0 } else { alpha };
    let shadow_a = if matches!(part, Part::Plain | Part::Shape) { 0.0 } else { shadow_a };
    let op = if plain { Op::SourceOver } else { op };
    let clip_object = h.object(scope, crate::canvas_state::CLIP);
    // (…a transform past what a double holds — `scale(1e200)` twice — maps everything off any canvas: nothing is drawn)
    // — and so nothing is under one that maps the plane onto a line, not even what a whole-canvas operator clears (Chrome and
    // Firefox)
    if !ctm.iter().all(|v| v.is_finite()) {
        return;
    }
    let inv = invert(&ctm);
    if inv.is_none() {
        return;
    }
    let written = bytes_span(bitmap);
    let clip = clip_object.and_then(|c| bytes_read(c.into(), written));
    let Some(paint) = paint(&Target { own, written, ctm, alpha, op }) else { return };
    // (…a filter's picture of the shape, which is what is composited then: `globalAlpha` in it already)
    let whole;
    let (shape, paint, alpha, inv) = match filter.filter(|_| !matches!(paint, Paint::Clear)) {
        None => (shape, paint, alpha, inv),
        Some(filter) => {
            let cast = if shadow_a > 0.0 { shadow_offset.0.abs().max(shadow_offset.1.abs()) + blur_reach(blur_box(shadow_blur), cw, ch) as f64 } else { 0.0 };
            let (image, tainted) = match filtered(scope, &filter, [cw, ch], cast, shape, &paint, alpha, inv) {
                Ok(made) => made,
                Err(Oom) => return throw_oom(scope),
            };
            if tainted {
                h.taint();
            }
            let [x, y, w, h] = image.dst;
            whole = Shape::Box([x, y, x + w, y + h]);
            (&whole, Paint::Image(image), 1.0, Some([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]))
        }
    };
    let shadow = (shadow_a > 0.0 && (shadow_blur > 0.0 || shadow_offset.0 != 0.0 || shadow_offset.1 != 0.0)).then(|| Shadow {
        col: in_space(own, Rgb { r: f64::from(shadow_color[0]), g: f64::from(shadow_color[1]), b: f64::from(shadow_color[2]) }),
        a: shadow_a,
        offset: (js_round(shadow_offset.0), js_round(shadow_offset.1)),
        width: blur_box(shadow_blur),
    });
    let Some(buf) = bytes_mut(bitmap) else { return };
    if buf.len() < cw * ch * 4 {
        return;
    }
    let lowers_alpha = matches!(paint, Paint::Clear) || !matches!(op, Op::SourceOver);
    // (…where it did: a whole-canvas operator's and a shadow's reach is the bitmap)
    let reach = if op.whole_canvas() || shadow.is_some() { None } else { shape.bounds() };
    let draw = Draw { cw, ch, clip: clip.as_deref(), alpha, op, inv, corner: (0.0, 0.0) };
    let drawn = match (part, &shadow) {
        (Part::Shadow, None) => Ok(()),
        (Part::Shadow, Some(shadow)) => draw.cast(buf, shape, &paint, shadow),
        _ => draw.run(buf, shape, &paint, shadow.as_ref()),
    };
    if drawn.is_err() {
        return throw_oom(scope);
    }
    // (…over an opaque bitmap source-over leaves it opaque, a draw loop's usual case: nothing to look at)
    if lowers_alpha && !h.alpha() {
        for row in pixel_rows(buf, cw, ch, reach) {
            over_black(row);
        }
    }
}

// The picture a context's `filter` makes of `shape` painted with `paint`, in the canvas's own pixels, `inv` the CTM inverted: as
// much of it as the canvas of `size` px shows, and a shadow that reaches `cast` px. Of one transparent pixel where that is none —
// and whether an image in it taints the canvas.
#[allow(clippy::too_many_arguments)]
fn filtered(scope: &mut v8::PinScope<'_, '_>, filter: &CanvasFilter, size: [usize; 2], cast: f64, shape: &Shape<'_>, paint: &Paint<'_>, alpha: f64, inv: Option<Matrix>) -> Result<(Image<'static>, bool), Oom> {
    let reach = filter.reach();
    let round = |past: f64| [-past, -past, size[0] as f64 + past, size[1] as f64 + past];
    let shared = |a: [f64; 4], b: [f64; 4]| [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
    let shown = round((reach + cast).min(PAST));
    let ink = shape.bounds().map(|[l, t, r, b]| [l - reach, t - reach, r + reach, b + reach]);
    let made = match filter.region(scope, size) {
        None => ink.map(|ink| shared(ink, shown)),
        // (…all that shows, whatever the shape is, and what of it a `<filter>` may bring there)
        Some(region) => {
            let brought = ink.map(|ink| shared(shared(ink, region), round(PAST))).filter(|[l, t, r, b]| l < r && t < b);
            Some(brought.map_or(shown, |[l, t, r, b]| [l.min(shown[0]), t.min(shown[1]), r.max(shown[2]), b.max(shown[3])]))
        }
    };
    let made = made.map(|[l, t, r, b]| [l.floor(), t.floor(), r.ceil(), b.ceil()]);
    let [l, t, r, b] = made.filter(|[l, t, r, b]| l < r && t < b).unwrap_or([0.0, 0.0, 1.0, 1.0]);
    let (w, h) = ((r - l) as usize, (b - t) as usize);
    let mut px = zeroed(w * h * 4, 0u8)?;
    Draw { cw: w, ch: h, clip: None, alpha, op: Op::SourceOver, inv, corner: (l, t) }.run(&mut px, shape, paint, None)?;
    let tainted = filter.take(scope, &mut px, [l, t], [w, h], size)?;
    let dst = [l, t, w as f64, h as f64];
    Ok((Image { px: px.into(), iw: w, ih: h, src: [0.0, 0.0, dst[2], dst[3]], dst, scale: (1.0, 1.0), smooth: false, past: [Past::Held(0, w), Past::Held(0, h)] }, tainted))
}

// What a drawing op's paint is made for: the bitmap's colour space and its bytes, and the state it draws under.
struct Target {
    own: Space,
    written: Option<(*mut u8, usize)>,
    ctm: Matrix,
    alpha: f64,
    op: Op,
}
impl Target {
    // …the paint a flat array and its pixels are; None for one that paints nothing.
    fn paint_of<'p>(&self, paint: &[f64], pixels: v8::Local<'p, v8::Value>) -> Option<Paint<'p>> {
        // (…a pattern's or an image's pixels, copied where they share the bitmap's bytes or need converting)
        let pixels = |space: f64| {
            let mut px = bytes_read(pixels, self.written).unwrap_or_default();
            let from = Space::of_code(space as u8);
            if from != self.own {
                convert_buffer(from, self.own, px.to_mut());
            }
            px
        };
        let (&kind, p) = paint.split_first()?;
        Some(match kind as i32 {
            0 if p.len() >= 4 => {
                let col = in_space(self.own, Rgb { r: p[0], g: p[1], b: p[2] });
                // (…a transparent one paints nothing, but under an operator where it clears)
                if clamp01(p[3] * self.alpha) <= 0.0 && !self.op.cleared_by_transparent() {
                    return None;
                }
                Paint::Solid { col, a: p[3] }
            }
            1 => Paint::Clear,
            kind @ 2..=4 => {
                let (kind, rest) = match kind {
                    2 if p.len() >= 4 => {
                        let (dx, dy) = (p[2] - p[0], p[3] - p[1]);
                        (Gradient::Linear { x0: p[0], y0: p[1], dx, dy, len2: dx * dx + dy * dy }, &p[4..])
                    }
                    3 if p.len() >= 6 => {
                        let (dcx, dcy, dr) = (p[3] - p[0], p[4] - p[1], p[5] - p[2]);
                        (Gradient::Radial { x0: p[0], y0: p[1], r0: p[2], dcx, dcy, dr, a: dcx * dcx + dcy * dcy - dr * dr }, &p[6..])
                    }
                    4 if p.len() >= 3 => (Gradient::Conic { a0: p[0], x: p[1], y: p[2] }, &p[3..]),
                    _ => return None,
                };
                let stops = stops_of(rest, self.own);
                // (…no stops, or a linear one of zero length, paints nothing, as a transparent colour does)
                if stops.is_empty() || matches!(kind, Gradient::Linear { len2, .. } if len2 == 0.0) {
                    return self.op.cleared_by_transparent().then_some(Paint::Solid { col: Rgb { r: 0.0, g: 0.0, b: 0.0 }, a: 0.0 });
                }
                Paint::Gradient { kind, stops, blending: Blending::Canvas }
            }
            5 if p.len() >= 11 => {
                let (w, h) = (p[0] as usize, p[1] as usize);
                let px = pixels(p[4]);
                if w == 0 || h == 0 || px.len() < w * h * 4 {
                    return None;
                }
                let own: Matrix = p[5..11].try_into().unwrap();
                Paint::Pattern { px, w, h, rep_x: p[2] != 0.0, rep_y: p[3] != 0.0, inv: invert(&own).unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]) }
            }
            6 if p.len() >= 12 => {
                let (iw, ih) = (p[0] as usize, p[1] as usize);
                if iw == 0 || ih == 0 || !p[3..11].iter().all(|v| v.is_finite()) {
                    return None;
                }
                let px = pixels(p[2]);
                if px.len() < iw * ih * 4 {
                    return None;
                }
                let (src, dst) = ([p[3], p[4], p[5], p[6]], [p[7], p[8], p[9], p[10]]);
                // Bilinear only where smoothing is on AND the image is scaled or rotated on its way to the bitmap: an
                // aligned 1:1 (or mirrored) draw samples the same either way.
                let m = &self.ctm;
                let smooth = p[11] != 0.0
                    && (m[1] != 0.0
                        || m[2] != 0.0
                        || (dst[2].abs() * m[0].hypot(m[1]) - src[2].abs()).abs() > 1e-3
                        || (dst[3].abs() * m[2].hypot(m[3]) - src[3].abs()).abs() > 1e-3);
                Paint::Image(Image { px, iw, ih, src, dst, scale: (src[2] / dst[2], src[3] / dst[3]), smooth, past: [Past::Held(0, iw), Past::Held(0, ih)] })
            }
            _ => return None,
        })
    }
}

// The rows of a `cw` × `ch` bitmap a device box (left, top, right, bottom) touches, each as far as it does — all of it for
// none.
fn pixel_rows(buf: &mut [u8], cw: usize, ch: usize, reach: Option<[f64; 4]>) -> impl Iterator<Item = &mut [u8]> {
    let [l, t, r, b] = reach.unwrap_or([0.0, 0.0, cw as f64, ch as f64]);
    let (x0, x1) = ((l.floor().max(0.0) as usize).min(cw), (r.ceil().min(cw as f64).max(0.0) as usize));
    let (y0, y1) = ((t.floor().max(0.0) as usize).min(ch), (b.ceil().min(ch as f64).max(0.0) as usize));
    let x1 = x1.max(x0);
    buf.chunks_exact_mut(cw * 4).take(y1).skip(y0).map(move |row| &mut row[x0 * 4..x1 * 4])
}

// A bitmap with its alpha `false` after an operation that may have lowered some of it: "attempts to change the alpha
// component of any pixel must be silently ignored", but what is drawn is "honoured up to the point where [it] would impact
// the output bitmap's alpha component" — each pixel as it shows over the black the bitmap starts as.
fn over_black(buf: &mut [u8]) {
    for px in buf.chunks_exact_mut(4) {
        if px[3] != 255 {
            let a = unit(px[3]);
            px[..3].iter_mut().for_each(|c| *c = byte(f64::from(*c) * a));
            px[3] = 255;
        }
    }
}

// __dom.canvasClip(state, how, path, baked): `clip`, of a path array (`baked` as `canvasDrawPath`).
fn canvas_clip(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = crate::canvas_state::handle(scope, args.get(0)) else { return };
    let how = args.get(1).uint32_value(scope).unwrap_or(crate::canvas_path::FILL_NONZERO);
    let baked = args.get(3).boolean_value(scope);
    let path = Path::of(&crate::dom::f64_arg(args.get(2)), h.state().m, baked);
    clip(scope, h, path.as_ref(), how);
}
// The clip mask a path's fill (`Path::rings`, `how` the rule; none: an empty one) makes of the context's
// bitmap, intersected with its clip and made its clip from then on (`clip_to`).
pub(crate) fn clip(scope: &mut v8::PinScope<'_, '_>, h: &CanvasStateHandle, path: Option<&Path>, how: u32) {
    let (rings, even_odd) = path.map_or_else(Default::default, |path| path.rings(how, &h.state()));
    clip_to(scope, h, &Region::Fill(rings, even_odd));
}
// How deep a pixel is in both of two regions, and in either.
fn both(a: u8, b: u8) -> u8 {
    ((u32::from(a) * u32::from(b) + 127) / 255) as u8
}
fn either(a: u8, b: u8) -> u8 {
    255 - both(255 - a, 255 - b)
}
// A region of the bitmap: the fill of rings (even-odd or not), what a box clips to its edges — its corners, and
// rings in it, its curve where it is rounded: on whole pixels where it is upright, as Chrome and Firefox snap one — every pixel of any of some regions, or the pixels all of
// them have — rings in device space where the bitmap is clipped to one, and in any other as they are made.
#[derive(Clone, PartialEq)]
pub(crate) enum Region {
    Fill(Vec<Ring>, bool),
    Box(Ring, Vec<Ring>),
    Any(Vec<Region>),
    All(Vec<Region>),
}
impl Region {
    // A rectangle `[x, y, w, h]`, as a box clips to it.
    pub(crate) fn rect([x, y, w, h]: [f64; 4]) -> Region {
        let corners = vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)];
        Region::Box(corners.clone(), vec![corners])
    }
    // …the box whose edge `rings` are, rounded.
    pub(crate) fn rounded(rings: Vec<Ring>) -> Region {
        let [x0, y0, x1, y1] = Region::Fill(rings.clone(), false).bounds().unwrap_or_default();
        Region::Box(vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)], rings)
    }
    // …the region with every point mapped by the matrix `m`.
    pub(crate) fn under(&self, m: &Matrix) -> Region {
        self.map(&|(x, y)| apply(m, x, y))
    }
    // The same region with every point mapped by `f`.
    pub(crate) fn map(&self, f: &impl Fn((f64, f64)) -> (f64, f64)) -> Region {
        match self {
            Region::Fill(rings, even_odd) => Region::Fill(rings.iter().map(|ring| ring.iter().map(|&p| f(p)).collect()).collect(), *even_odd),
            Region::Box(corners, rings) => {
                let mapped = |ring: &Ring| ring.iter().map(|&p| f(p)).collect();
                Region::Box(mapped(corners), rings.iter().map(mapped).collect())
            }
            Region::Any(regions) => Region::Any(regions.iter().map(|r| r.map(f)).collect()),
            Region::All(regions) => Region::All(regions.iter().map(|r| r.map(f)).collect()),
        }
    }
    // The rectangle around the region, `[left, top, right, bottom]`: None for one of no point — and one as wide as any
    // page for one nothing bounds.
    pub(crate) fn bounds(&self) -> Option<[f64; 4]> {
        match self {
            Region::Fill(rings, _) => rings.iter().flatten().map(|&(x, y)| [x, y, x, y]).reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]),
            Region::Box(corners, _) => Region::Fill(vec![corners.clone()], false).bounds(),
            Region::Any(regions) => regions.iter().filter_map(Region::bounds).reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]),
            Region::All(regions) => {
                const FAR: f64 = 1e7;
                let all: Option<Vec<[f64; 4]>> = regions.iter().map(Region::bounds).collect();
                all?.into_iter().reduce(|a, b| [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]).or(Some([-FAR, -FAR, FAR, FAR])).filter(|b| b[0] <= b[2] && b[1] <= b[3])
            }
        }
    }
    // Mark the region's pixels of a `cw` × `ch` bitmap in `mask`, each as deep as it is covered, of 255 — no deeper than its
    // byte `within` — leaving every other as it is, and one marked already as deep as the two cover it together.
    fn mark(&self, mask: &mut [u8], cw: usize, ch: usize, within: Option<&[u8]>) -> Result<(), Oom> {
        let fill = |mask: &mut [u8], rings: &[Ring], even_odd: bool| {
            ring_rows(rings, even_odd, cw, ch, (0.0, 0.0), &mut |py, runs| {
                for run in runs {
                    let depth = byte(f64::from(run.cov) * 255.0);
                    let pixels = py * cw + run.x0..py * cw + run.x1;
                    let inside = &mut mask[pixels.clone()];
                    match within {
                        // (…one shorter than the bitmap has nothing past its end inside it)
                        Some(within) => {
                            for (m, &w) in inside.iter_mut().zip(within.get(pixels).unwrap_or_default()) {
                                *m = either(*m, both(w, depth)).min(w);
                            }
                        }
                        None if depth == 255 => inside.fill(255),
                        None => inside.iter_mut().for_each(|m| *m = either(*m, depth)),
                    }
                }
            })
        };
        match self {
            Region::Fill(rings, even_odd) => fill(mask, rings, *even_odd),
            Region::Box(corners, rings) => match self.bounds().filter(|_| upright(corners)) {
                Some([x0, y0, x1, y1]) => {
                    // (…what is between its edges stretched with them)
                    let snap = |v: f64, low: f64, high: f64| {
                        let [to, end] = [low, high].map(|v| (v + 0.5).floor());
                        if high > low { to + (v - low) * (end - to) / (high - low) } else { to }
                    };
                    let snapped: Vec<Ring> = rings.iter().map(|ring| ring.iter().map(|&(x, y)| (snap(x, x0, x1), snap(y, y0, y1))).collect()).collect();
                    fill(mask, &snapped, false)
                }
                None => fill(mask, rings, false),
            },
            Region::Any(regions) => regions.iter().try_for_each(|r| r.mark(mask, cw, ch, within)),
            Region::All(regions) if regions.len() == 1 => regions[0].mark(mask, cw, ch, within),
            Region::All(regions) => {
                // (…each inside what the ones before it left; none of them: the whole bitmap)
                let Some((first, rest)) = regions.split_first() else {
                    match within {
                        Some(within) => mask.iter_mut().zip(within).for_each(|(m, &w)| *m = (*m).max(w)),
                        None => mask.fill(255),
                    }
                    return Ok(());
                };
                let mut left = zeroed(cw * ch, 0u8)?;
                first.mark(&mut left, cw, ch, within)?;
                for r in rest {
                    let mut next = zeroed(cw * ch, 0u8)?;
                    r.mark(&mut next, cw, ch, Some(&left))?;
                    left = next;
                }
                mask.iter_mut().zip(left).for_each(|(m, l)| *m = (*m).max(l));
                Ok(())
            }
        }
    }
}
// Whether the corners of a rectangle are of one with its sides along the axes.
fn upright(corners: &[(f64, f64)]) -> bool {
    let [a, b, c, d] = *corners else { return false };
    (a.0 == b.0 && b.1 == c.1 && c.0 == d.0 && d.1 == a.1) || (a.1 == b.1 && b.0 == c.0 && c.1 == d.1 && d.0 == a.0)
}
// Rings of the user space filled — under the context's matrix, by the even-odd rule or the nonzero one — with its fill
// style: the painter's (paint.rs), which has rings to fill and no path to build them from.
pub(crate) fn fill_rings(scope: &mut v8::PinScope<'_, '_>, h: &CanvasStateHandle, rings: &[Ring], even_odd: bool) {
    let m = h.state().m;
    let rings = rings.iter().map(|ring| ring.iter().map(|&(x, y)| apply(&m, x, y)).collect()).collect();
    draw_style(scope, h, crate::canvas_state::FILL, &Shape::Rings { rings, even_odd });
}
// …with a paint of the painter's own, in the same space.
pub(crate) fn paint_rings(scope: &mut v8::PinScope<'_, '_>, h: &CanvasStateHandle, rings: &[Ring], even_odd: bool, paint: Paint<'_>) {
    let m = h.state().m;
    let rings = rings.iter().map(|ring| ring.iter().map(|&(x, y)| apply(&m, x, y)).collect()).collect();
    draw_with(scope, h, Part::Whole, &Shape::Rings { rings, even_odd }, |_| Some(paint));
}
// The clip mask (how deep each pixel is inside, of 255) a region in device space makes of the context's bitmap, intersected with its clip and made its
// clip from then on. Nothing on a bitmap of no area.
pub(crate) fn clip_to(scope: &mut v8::PinScope<'_, '_>, h: &CanvasStateHandle, region: &Region) {
    let [cw, ch] = h.size();
    if cw == 0 || ch == 0 {
        return;
    }
    let Some(made) = crate::dom::zeroed_clamped_array(scope, cw * ch) else { return throw_oom(scope) };
    let Some(mask) = bytes_mut(made) else { return };
    let old_object = h.object(scope, crate::canvas_state::CLIP);
    let old = old_object.and_then(|o| bytes_read(o.into(), None));
    if region.mark(mask, cw, ch, old.as_deref()).is_err() {
        return throw_oom(scope);
    }
    h.set_object(scope, crate::canvas_state::CLIP, v8::Local::<v8::Object>::try_from(made).ok());
}

// An ImageData's components between its two pixel formats (HTML §4.12.5.1.15): "rgba-float16" ones — IEEE half-precision,
// as a Float16Array holds them (in the platform's byte order) — and "rgba-unorm8" ones, a byte each.
// A half's value.
fn half_value(bits: u16) -> f64 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let fraction = f64::from(bits & 0x3ff);
    sign * match exponent {
        0 => fraction * 2f64.powi(-24),
        0x1f if fraction == 0.0 => f64::INFINITY,
        0x1f => f64::NAN,
        _ => (1024.0 + fraction) * 2f64.powi(exponent - 25),
    }
}
// …and a value's half, rounded to the nearest, ties to even (ECMA-262 ToFloat16 — what writing to a Float16Array does).
fn half_bits(value: f64) -> u16 {
    let sign: u16 = if value.is_sign_negative() { 0x8000 } else { 0 };
    let a = value.abs();
    if a.is_nan() {
        return 0x7e00;
    }
    if a < 2f64.powi(-14) {
        // (…a subnormal, its step 2^-24: one that rounds up to 1024 steps is the least normal half, which those bits are)
        return sign | (a * 2f64.powi(24)).round_ties_even() as u16;
    }
    let mut exponent = a.log2().floor() as i32;
    // (…log2's rounding on the edge of a power of two put right)
    if 2f64.powi(exponent) > a {
        exponent -= 1;
    } else if 2f64.powi(exponent + 1) <= a {
        exponent += 1;
    }
    let mut significand = (a * 2f64.powi(10 - exponent)).round_ties_even();
    if significand >= 2048.0 {
        significand /= 2.0;
        exponent += 1;
    }
    if exponent > 15 {
        return sign | 0x7c00;
    }
    sign | (((exponent + 15) as u16) << 10) | (significand as u16 - 1024)
}
// "rgba-float16" components, each scaled to a byte (`byte(v * 255)`): what `Uint8ClampedArray.from(data, (v) => v * 255)`
// makes, at no call per component.
pub(crate) fn unorm8(halves: &[u8]) -> Vec<u8> {
    halves.chunks_exact(2).map(|h| byte(half_value(u16::from_ne_bytes([h[0], h[1]])) * 255.0)).collect()
}
// The components of a Float16Array of `bytes`: each byte over 255 as a half (`half_bits(v / 255)`), what
// `Float16Array.from(bytes, (v) => v / 255)` makes.
fn float16_into(bytes: &[u8], halves: &mut [u8]) {
    for (&b, half) in bytes.iter().zip(halves.chunks_exact_mut(2)) {
        half.copy_from_slice(&half_bits(f64::from(b) / 255.0).to_ne_bytes());
    }
}

// A rectangle `[x, y, w, h]` with a negative width or height moved rather than mirrored: HTML's getImageData (by way of
// "initialize an ImageData", the magnitudes), "put pixels from an ImageData onto a bitmap", and drawImage.
pub(crate) fn normalized([mut x, mut y, mut w, mut h]: [f64; 4]) -> [f64; 4] {
    if w < 0.0 {
        (x, w) = (x + w, -w);
    }
    if h < 0.0 {
        (y, h) = (y + h, -h);
    }
    [x, y, w, h]
}

// The `w` × `h` rectangle at (sx, sy) of `src` copied to (dx, dy) of `dst`, whole rows at a time, what falls outside
// either left alone. Each buffer is `[width, height]` of RGBA; nothing for one shorter than that.
fn copy_rect(src: &[u8], src_size: [i64; 2], [sx, sy, w, h]: [i64; 4], dst: &mut [u8], dst_size: [i64; 2], [dx, dy]: [i64; 2]) {
    if (src.len() as i64) < src_size[0] * src_size[1] * 4 || (dst.len() as i64) < dst_size[0] * dst_size[1] * 4 {
        return;
    }
    let (off_x, off_y) = (dx - sx, dy - sy);
    let (x0, x1) = (sx.max(0).max(-off_x), (sx + w).min(src_size[0]).min(dst_size[0] - off_x));
    let (y0, y1) = (sy.max(0).max(-off_y), (sy + h).min(src_size[1]).min(dst_size[1] - off_y));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let bytes = ((x1 - x0) * 4) as usize;
    for y in y0..y1 {
        let from = ((y * src_size[0] + x0) * 4) as usize;
        let to = (((y + off_y) * dst_size[0] + x0 + off_x) * 4) as usize;
        dst[to..to + bytes].copy_from_slice(&src[from..from + bytes]);
    }
}

// Why an ImageData is not made (HTML §4.12.5.1.15), the bindings' to throw, as the object is theirs to make: an
// IndexSizeError for no area; a SecurityError for a bitmap that is not origin-clean; "initialize an ImageData"'s RangeError,
// for a pixel array past any (whatwg/html#520), the check before the attempt, as an absurd size would abort the isolate
// rather than throw; for an array given, an InvalidStateError for a length no whole number of pixels, an IndexSizeError for
// one that is no multiple of its width or does not make its height, and an InvalidStateError for an array of the other
// pixel format's type, refused only after those; and an IndexSizeError for a side past a signed 32-bit integer, as Chrome
// and Firefox have it, where the text's allocation fails with the RangeError (which Chrome keeps for a smaller one of too
// many bytes, Firefox for none).
const IMAGE_DATA_NO_AREA: u32 = 1;
const IMAGE_DATA_TAINTED: u32 = 2;
const IMAGE_DATA_TOO_LARGE: u32 = 3;
const IMAGE_DATA_BAD_LENGTH: u32 = 4;
const IMAGE_DATA_BAD_WIDTH: u32 = 5;
const IMAGE_DATA_BAD_HEIGHT: u32 = 6;
const IMAGE_DATA_BAD_TYPE: u32 = 7;
const IMAGE_DATA_PAST_INT: u32 = 8;
fn image_data_area_refusal([w, h]: [f64; 2], float16: bool) -> Option<u32> {
    if w == 0.0 || h == 0.0 {
        return Some(IMAGE_DATA_NO_AREA);
    }
    if w.max(h) > f64::from(i32::MAX) {
        return Some(IMAGE_DATA_PAST_INT);
    }
    let component_bytes = if float16 { 2.0 } else { 1.0 };
    (w.abs() * h.abs() * 4.0 * component_bytes > crate::canvas_image::MAX_IMAGE_BYTES as f64).then_some(IMAGE_DATA_TOO_LARGE)
}
fn get_image_data_refusal(origin_clean: bool, size: [f64; 2], float16: bool) -> Option<u32> {
    match image_data_area_refusal(size, float16) {
        Some(IMAGE_DATA_NO_AREA) => Some(IMAGE_DATA_NO_AREA),
        _ if !origin_clean => Some(IMAGE_DATA_TAINTED),
        refusal => refusal,
    }
}
// …of an array of `bytes`, of its pixel format's type or not: its height, or why not.
fn image_data_height(bytes: usize, width: f64, height: Option<f64>, float16: bool, of_type: bool) -> Result<f64, u32> {
    let pixels = bytes as f64 / if float16 { 8.0 } else { 4.0 };
    if pixels == 0.0 || pixels.fract() != 0.0 {
        return Err(IMAGE_DATA_BAD_LENGTH);
    }
    if width == 0.0 || pixels % width != 0.0 {
        return Err(IMAGE_DATA_BAD_WIDTH);
    }
    let rows = pixels / width;
    if height.is_some_and(|h| h != rows) {
        return Err(IMAGE_DATA_BAD_HEIGHT);
    }
    if of_type { Ok(rows) } else { Err(IMAGE_DATA_BAD_TYPE) }
}
// __dom.imageDataAllocate(width, height, float16) -> a new pixel array of transparent black, of its pixel format's type,
// or why not (`IMAGE_DATA_NO_AREA`, `IMAGE_DATA_TOO_LARGE`).
fn image_data_allocate(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let [w, h] = [0, 1].map(|i| args.get(i).number_value(scope).unwrap_or(0.0));
    let float16 = args.get(2).is_true();
    if let Some(refusal) = image_data_area_refusal([w, h], float16) {
        return rv.set_uint32(refusal);
    }
    let n = (w * h * 4.0) as usize;
    let made = if float16 { crate::dom::zeroed_float16_array(scope, n) } else { crate::dom::zeroed_clamped_array(scope, n) };
    match made {
        Some(array) => rv.set(array),
        None => throw_oom(scope),
    }
}
// __dom.imageDataCheck(data, width, height | undefined, float16) -> the height of an ImageData of the array `data`, or
// minus why not.
fn image_data_check(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let data = args.get(0);
    let bytes = v8::Local::<v8::ArrayBufferView>::try_from(data).map_or(0, |v| v.byte_length());
    let width = args.get(1).number_value(scope).unwrap_or(0.0);
    let height = (!args.get(2).is_undefined()).then(|| args.get(2).number_value(scope).unwrap_or(0.0));
    let float16 = args.get(3).is_true();
    let of_type = if float16 { data.is_float16_array() } else { data.is_uint8_clamped_array() };
    match image_data_height(bytes, width, height, float16, of_type) {
        Ok(rows) => rv.set_double(rows),
        Err(refusal) => rv.set_double(-f64::from(refusal)),
    }
}
// __dom.imageDataArrayOver(view, float16) -> a pixel array over the bytes of `view`, as a worker's message carried them.
fn image_data_array_over(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(args.get(0)) else { return };
    let Some(buffer) = view.buffer(scope) else { return };
    let (offset, bytes) = (view.byte_offset(), view.byte_length());
    let made: Option<v8::Local<'_, v8::Value>> = if args.get(1).is_true() {
        crate::dom::float16_array(scope, buffer, offset, bytes / 2)
    } else {
        v8::Uint8ClampedArray::new(scope, buffer, offset, bytes).map(Into::into)
    };
    if let Some(array) = made {
        rv.set(array);
    }
}

// __dom.canvasGetImageData(state, x, y, w, h, float16, colorSpace) -> the rectangle's pixels in a new pixel array of its
// magnitudes, in the colour space given and its pixel format's type (`float16`: each byte over 255) — transparent black
// outside the bitmap — or why it refuses (`IMAGE_DATA_NO_AREA` …).
fn canvas_get_image_data(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = crate::canvas_state::handle(scope, args.get(0)) else { return };
    let rect: [f64; 4] = std::array::from_fn(|i| args.get(i as i32 + 1).number_value(scope).unwrap_or(0.0));
    let float16 = args.get(5).is_true();
    if let Some(refusal) = get_image_data_refusal(h.origin_clean(), [rect[2], rect[3]], float16) {
        return rv.set_uint32(refusal);
    }
    let target = Space::of_name(&args.get(6).to_rust_string_lossy(scope));
    let [x, y, w, hgt] = normalized(rect).map(|v| v as i64);
    let Some(made) = crate::dom::zeroed_clamped_array(scope, (w * hgt * 4) as usize) else { return throw_oom(scope) };
    let bitmap = h.bitmap(scope);
    let [cw, ch] = h.size().map(|v| v as i64);
    if let (Some(bytes), Some(out)) = (bytes_read(bitmap, None), bytes_mut(made)) {
        copy_rect(&bytes, [cw, ch], [x, y, w, hgt], out, [w, hgt], [0, 0]);
        convert_buffer(Space::of_code(h.color_space_code()), target, out);
    } else if !h.alpha() {
        // (…an untouched bitmap with its alpha `false` reads opaque black where it lies, with no need to make it)
        if let Some(out) = bytes_mut(made) {
            let reach = [-x as f64, -y as f64, (cw - x) as f64, (ch - y) as f64];
            for row in pixel_rows(out, w as usize, hgt as usize, Some(reach)) {
                row.chunks_exact_mut(4).for_each(|px| px[3] = 255);
            }
        }
    }
    if !float16 {
        return rv.set(made);
    }
    let Some(halves) = crate::dom::zeroed_float16_array(scope, (w * hgt * 4) as usize) else { return throw_oom(scope) };
    if let (Some(bytes), Some(out)) = (bytes_read(made, None), bytes_mut(halves)) {
        float16_into(&bytes, out);
    }
    rv.set(halves);
}

// __dom.canvasPutImageData(state, data, float16, colorSpace, width, height, dx, dy, dirtyX, dirtyY, dirtyWidth,
// dirtyHeight) -> HTML's "put pixels from an ImageData onto a bitmap": `data` its pixel array, in that colour space, of
// that size and of "rgba-float16" components where `float16`, its dirty rectangle's pixels replacing those at (dx, dy) on
// the bitmap, in the context's colour space, what falls outside either left alone — whether its buffer was detached, the
// bindings' to throw for.
fn canvas_put_image_data(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = crate::canvas_state::handle(scope, args.get(0)) else { return };
    if bytes_span(args.get(1)).is_none() {
        return rv.set_bool(true);
    }
    rv.set_bool(false);
    let number = |scope: &mut v8::PinScope<'_, '_>, i: i32| args.get(i).number_value(scope).unwrap_or(0.0);
    let image = [number(scope, 4) as i64, number(scope, 5) as i64];
    let (dx, dy) = (number(scope, 6) as i64, number(scope, 7) as i64);
    let dirty = [number(scope, 8), number(scope, 9), number(scope, 10), number(scope, 11)];
    let [x, y, w, hgt] = normalized(dirty).map(|v| v as i64);
    let bitmap = match h.drawable_bitmap(scope) {
        Ok(Some(bitmap)) => bitmap,
        Ok(None) => return,
        Err(Oom) => return throw_oom(scope),
    };
    let (from, own) = (Space::of_name(&args.get(3).to_rust_string_lossy(scope)), Space::of_code(h.color_space_code()));
    let Some(mut px) = bytes_read(args.get(1), bytes_span(bitmap)) else { return };
    if args.get(2).is_true() {
        px = Cow::Owned(unorm8(&px));
    }
    if from != own {
        convert_buffer(from, own, px.to_mut());
    }
    let Some(dst) = bytes_mut(bitmap) else { return };
    let [cw, ch] = h.size().map(|v| v as i64);
    let (at_x, at_y) = (dx + x, dy + y);
    copy_rect(&px, image, [x, y, w, hgt], dst, [cw, ch], [at_x, at_y]);
    // (…"the putImageData() method effectively ignores every fourth byte in its input" where its alpha is `false`)
    if !h.alpha() {
        let reach = [at_x as f64, at_y as f64, (at_x + w) as f64, (at_y + hgt) as f64];
        for row in pixel_rows(dst, cw as usize, ch as usize, Some(reach)) {
            row.chunks_exact_mut(4).for_each(|px| px[3] = 255);
        }
    }
}

// The largest bitmap createImageBitmap densely materializes (RGBA, ≈512 MB): a crop or a resize past it can't be backed
// by a real buffer, and is refused — as a browser's max-texture limit would.
const MAX_BITMAP_AREA: f64 = (1u64 << 27) as f64;

// How a bitmap is resized. `Pixelated`: each pixel the nearest one's, the earlier of two as near, whatever the size — Chrome and Firefox alike, where HTML
// scales by an integer so and "the rest of the way to the target size using bilinear interpolation". `Low`: bilinear, as both
// have it. `High`, for "medium" too, for neither of which HTML names an algorithm: bilinear, of the image halved to no more
// than twice the size first, so that a small one is of all its pixels — Chrome's, Firefox having a cubic filter (2027-01-01).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ResizeQuality {
    Pixelated,
    Low,
    High,
}
impl ResizeQuality {
    fn scaled(self, px: Vec<u8>, size @ [w, h]: [u32; 2], to @ [ow, oh]: [u32; 2]) -> Vec<u8> {
        if size == to || size.contains(&0) {
            return px;
        }
        let halved = |from: u32, to: u32| if self == ResizeQuality::High && from / 2 >= to { (from >> (from / to).ilog2()).max(1) } else { from };
        let near = [halved(w, ow), halved(h, oh)];
        let px = if near == size { px } else { crate::image_decode::shrunk(&px, size, near) };
        let image = Image { smooth: self != ResizeQuality::Pixelated, ..Image::whole(&px, near, [0.0, 0.0, f64::from(ow), f64::from(oh)]) };
        let centre = |v: u32| f64::from(v) + if image.smooth { 0.5 } else { 0.5 - 1e-9 };
        let mut out = Vec::with_capacity(ow as usize * oh as usize * 4);
        for y in 0..oh {
            for x in 0..ow {
                let (c, a) = image.sample(centre(x), centre(y), true).unwrap_or((Rgb { r: 0.0, g: 0.0, b: 0.0 }, 0.0));
                out.extend([c.r, c.g, c.b, a * 255.0].map(|v| v.round() as u8));
            }
        }
        out
    }
}

// createImageBitmap's steps on the source's pixels (HTML §8.10 "crop the image to the source rectangle, scaled to the
// resize size, flipped"): `geometry` is `[width, height, crop, sx, sy, sw, sh, resizeWidth, resizeHeight, flipY]`, `crop`
// and `flipY` 0 or 1 and a resize size NaN when the options give none. The source rectangle's negative width or height
// moves it rather than mirroring it; one resize size alone keeps the aspect ratio; what falls outside the source is
// transparent black. `None` when the output would be too large to hold.
pub(crate) fn bitmap_pixels(src: &[u8], g: [f64; 10], quality: ResizeQuality) -> Option<(Vec<u8>, f64, f64)> {
    let [w, h, crop, mut sx, mut sy, mut sw, mut sh, rw, rh, flip] = g;
    if crop == 0.0 {
        (sx, sy, sw, sh) = (0.0, 0.0, w, h);
    }
    if sw < 0.0 {
        (sx, sw) = (sx + sw, -sw);
    }
    if sh < 0.0 {
        (sy, sh) = (sy + sh, -sh);
    }
    let (ow, oh) = match (rw.is_nan(), rh.is_nan()) {
        (true, true) => (sw, sh),
        // (…"rounded up to the nearest integer")
        (false, true) => (rw, (sh * rw / sw).ceil()),
        (true, false) => ((sw * rh / sh).ceil(), rh),
        (false, false) => (rw, rh),
    };
    if sw * sh > MAX_BITMAP_AREA || ow * oh > MAX_BITMAP_AREA {
        return None;
    }
    let mut out = vec![0; (sw * sh * 4.0) as usize];
    copy_rect(src, [w as i64, h as i64], [sx, sy, sw, sh].map(|v| v as i64), &mut out, [sw as i64, sh as i64], [0, 0]);
    out = quality.scaled(out, [sw as u32, sh as u32], [ow as u32, oh as u32]);
    if flip != 0.0 {
        let row = ow as usize * 4;
        let rows: Vec<&[u8]> = out.chunks_exact(row).rev().collect();
        out = rows.concat();
    }
    Some((out, ow, oh))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Rings covered as a walk of every edge of every ring at every sub-scanline, adding every span into every pixel it
    // touches, covers them — the rule `cover_rings` implements by runs — to the bit: overlapping rings, both fill rules,
    // a shift, shapes off the buffer on every side, a horizontal edge, a point, a NaN, a box with fractional edges, two
    // slivers in one pixel and a comb of spans narrower than one; the runs of a row apart and in order.
    #[test]
    fn covers_rings_as_a_walk_of_every_edge_at_every_sub_scanline_does() {
        fn add_span(cov: &mut [f32], xa: f64, xb: f64, w: f64, cw: usize) {
            if xa.is_nan() || xb.is_nan() {
                return;
            }
            let (xa, xb) = (xa.max(0.0), xb.min(cw as f64));
            if xb <= xa {
                return;
            }
            for px in xa.floor() as usize..=(xb.ceil() - 1.0) as usize {
                let p = px as f64;
                let (l, r) = (xa.max(p), xb.min(p + 1.0));
                if r > l {
                    cov[px] = (f64::from(cov[px]) + (r - l) * w) as f32;
                }
            }
        }
        fn walked(rings: &[Ring], even_odd: bool, cw: usize, ch: usize, shift: (f64, f64)) -> Vec<f32> {
            let mut out = vec![0f32; cw * ch];
            for py in 0..ch {
                let mut cov = vec![0f32; cw];
                for s in 0..4 {
                    let sy = py as f64 + (s as f64 + 0.5) * 0.25 - shift.1;
                    let mut xs: Vec<(f64, i32)> = Vec::new();
                    for ring in rings {
                        for i in 0..ring.len() {
                            let (p1, p2) = (ring[i], ring[(i + 1) % ring.len()]);
                            if (p1.1 <= sy && p2.1 > sy) || (p2.1 <= sy && p1.1 > sy) {
                                xs.push((shift.0 + p1.0 + (sy - p1.1) / (p2.1 - p1.1) * (p2.0 - p1.0), if p2.1 > p1.1 { 1 } else { -1 }));
                            }
                        }
                    }
                    xs.sort_by(|a, b| a.0.total_cmp(&b.0));
                    let mut w = 0;
                    let mut start = 0.0;
                    for (i, &(x, dir)) in xs.iter().enumerate() {
                        let prev = if even_odd { (i % 2) as i32 } else { w };
                        w = if even_odd { ((i + 1) % 2) as i32 } else { w + dir };
                        if prev == 0 && w != 0 {
                            start = x;
                        } else if prev != 0 && w == 0 {
                            add_span(&mut cov, start, x, 0.25, cw);
                        }
                    }
                }
                for (px, &c) in cov.iter().enumerate() {
                    out[py * cw + px] = f64::from(c).min(1.0) as f32;
                }
            }
            out
        }
        let star: Ring = (0..10).map(|i| (f64::from(i) * 0.6283).sin_cos()).enumerate().map(|(i, (s, c))| (20.0 + s * [17.3, 6.1][i % 2], 15.0 - c * [13.7, 5.2][i % 2])).collect();
        let cases: [Vec<Ring>; 8] = [
            vec![star.clone()],
            vec![star.clone(), vec![(5.5, 2.25), (30.0, 2.25), (30.0, 21.5), (5.5, 21.5)], vec![(12.0, 8.0), (12.0, 18.0), (26.0, 18.0), (26.0, 8.0)]],
            vec![vec![(-9.0, -7.5), (55.0, 3.0), (48.0, 44.0), (-3.0, 39.0)], star.iter().rev().copied().collect()],
            vec![vec![(3.0, 3.0)], vec![(4.0, 4.0), (9.0, 4.0)], vec![(2.0, 2.0), (f64::NAN, 9.0), (14.0, f64::NAN), (11.0, 13.0), (1.0, 12.0)]],
            vec![],
            vec![vec![(3.3, 1.6), (36.7, 1.6), (36.7, 27.1), (3.3, 27.1)], vec![(7.1, 4.2), (7.3, 4.2), (7.3, 9.9), (7.1, 9.9)], vec![(7.6, 4.0), (7.9, 4.0), (7.9, 9.0), (7.6, 9.0)]],
            vec![(0..60).map(|i| (f64::from(i / 2) * 1.3 + if i % 4 < 2 { 0.0 } else { 0.4 }, if i % 2 == 0 { 2.0 } else { 26.0 })).chain([(40.0, 26.0), (0.0, 29.0)]).collect()],
            // (…a rect carried to infinity, whose edges cross each row at NaN: nothing covered)
            vec![vec![(f64::INFINITY, 10.0), (f64::INFINITY, 10.0), (f64::INFINITY, 20.0), (f64::INFINITY, 20.0)]],
        ];
        for rings in &cases {
            for even_odd in [false, true] {
                for shift in [(0.0, 0.0), (-3.25, 2.6)] {
                    let (cw, ch) = (40, 30);
                    let mut covered = vec![0f32; cw * ch];
                    assert!(cover_rings(rings, even_odd, cw, ch, shift, &mut |x, y, c| covered[y * cw + x] = c as f32).is_ok());
                    assert!(covered.iter().zip(&walked(rings, even_odd, cw, ch, shift)).all(|(a, b)| a.to_bits() == b.to_bits()), "{rings:?} {even_odd} {shift:?}");
                    assert!(ring_rows(rings, even_odd, cw, ch, shift, &mut |_, runs| assert!(runs.windows(2).all(|w| w[0].x1 <= w[1].x0) && runs.iter().all(|r| r.x0 < r.x1 && r.x1 <= cw), "{runs:?}")).is_ok());
                }
            }
        }
    }

    // A rectangle of pixels copied as one pixel after another is — wherever the two rectangles lie, off either buffer on any
    // side.
    #[test]
    fn copies_a_rectangle_as_its_pixels_one_by_one() {
        let src: Vec<u8> = (0..4 * 3 * 4).map(|i| i as u8 + 1).collect();
        let cases = [
            ([0, 0, 4, 3], [0, 0]),
            ([1, 1, 2, 2], [0, 0]),
            ([-2, -1, 4, 3], [0, 0]),
            ([2, 1, 9, 9], [1, 1]),
            ([0, 0, 4, 3], [-1, -1]),
            ([0, 0, 4, 3], [3, 4]),
            ([9, 9, 2, 2], [0, 0]),
            ([0, 0, 2, 2], [9, 9]),
            ([0, 0, 0, 2], [0, 0]),
        ];
        for ([sx, sy, w, h], [dx, dy]) in cases {
            let (mut copied, mut one_by_one) = (vec![0; 5 * 5 * 4], vec![0; 5 * 5 * 4]);
            copy_rect(&src, [4, 3], [sx, sy, w, h], &mut copied, [5, 5], [dx, dy]);
            for (x, y) in (0..h).flat_map(|y| (0..w).map(move |x| (x, y))) {
                let (from, to) = ([sx + x, sy + y], [dx + x, dy + y]);
                if (0..4).contains(&from[0]) && (0..3).contains(&from[1]) && (0..5).contains(&to[0]) && (0..5).contains(&to[1]) {
                    let (from, to) = (((from[1] * 4 + from[0]) * 4) as usize, ((to[1] * 5 + to[0]) * 4) as usize);
                    one_by_one[to..to + 4].copy_from_slice(&src[from..from + 4]);
                }
            }
            assert_eq!(copied, one_by_one, "{sx},{sy} {w}x{h} to {dx},{dy}");
        }
        // (…a buffer shorter than its size, a resizable one shrunk: nothing)
        let mut dst = vec![0; 4];
        copy_rect(&src[..4], [4, 3], [0, 0, 1, 1], &mut dst, [1, 1], [0, 0]);
        assert_eq!(dst, vec![0; 4]);
    }

    // HTML's getImageData refuses no area first, a bitmap not origin-clean next, a size past any array last.
    #[test]
    fn get_image_data_refuses_in_html_s_order() {
        assert_eq!(get_image_data_refusal(true, [1.0, 1.0], false), None);
        assert_eq!(get_image_data_refusal(true, [-1.0, 1.0], false), None);
        assert_eq!(get_image_data_refusal(false, [0.0, 1.0], false), Some(IMAGE_DATA_NO_AREA));
        assert_eq!(get_image_data_refusal(false, [1e9, 1e9], false), Some(IMAGE_DATA_TAINTED));
        assert_eq!(get_image_data_refusal(true, [1e9, -1e9], false), Some(IMAGE_DATA_TOO_LARGE));
        assert_eq!(image_data_area_refusal([1.0, 2147483648.0], false), Some(IMAGE_DATA_PAST_INT));
        assert_eq!(get_image_data_refusal(true, [2147483647.0, 1.0], false), Some(IMAGE_DATA_TOO_LARGE));
        // (…a float16 array's bytes twice an 8-bit one's)
        assert_eq!(get_image_data_refusal(true, [32767.0, 32767.0], false), None);
        assert_eq!(get_image_data_refusal(true, [32767.0, 32767.0], true), Some(IMAGE_DATA_TOO_LARGE));
    }

    // An array given to `new ImageData`: its length first, its width, its height, and last its type.
    #[test]
    fn an_image_data_array_is_refused_in_html_s_order() {
        assert_eq!(image_data_height(16, 2.0, None, false, true), Ok(2.0));
        assert_eq!(image_data_height(16, 2.0, Some(2.0), false, true), Ok(2.0));
        assert_eq!(image_data_height(16, 1.0, None, true, true), Ok(2.0));
        assert_eq!(image_data_height(0, 1.0, None, false, true), Err(IMAGE_DATA_BAD_LENGTH));
        assert_eq!(image_data_height(6, 1.0, None, false, false), Err(IMAGE_DATA_BAD_LENGTH));
        assert_eq!(image_data_height(12, 0.0, None, false, false), Err(IMAGE_DATA_BAD_WIDTH));
        assert_eq!(image_data_height(12, 2.0, None, false, false), Err(IMAGE_DATA_BAD_WIDTH));
        assert_eq!(image_data_height(16, 2.0, Some(3.0), false, false), Err(IMAGE_DATA_BAD_HEIGHT));
        assert_eq!(image_data_height(16, 2.0, None, false, false), Err(IMAGE_DATA_BAD_TYPE));
    }

    // A sample takes its neighbours from the image, past the source rectangle (HTML: "the value from the original image data
    // must be used"), and holds at its edge: what a partly covered pixel with its centre past the edge takes.
    #[test]
    fn samples_past_the_source_rectangle_and_holds_at_the_image_s_edge() {
        let px: Cow<'_, [u8]> = Cow::Owned(vec![255, 0, 0, 255, 0, 0, 255, 255]);
        let image = Image { px, iw: 2, ih: 1, src: [0.0, 0.0, 1.0, 1.0], dst: [0.0, 0.0, 40.0, 40.0], scale: (1.0 / 40.0, 1.0 / 40.0), smooth: true, past: [Past::Held(0, 2), Past::Held(0, 1)] };
        let (c, a) = image.sample(39.5, 20.0, false).unwrap();
        assert!((c.r - 130.7).abs() < 0.1 && (c.b - 124.3).abs() < 0.1 && (a - 1.0).abs() < 1e-9, "{} {} {a}", c.r, c.b);
        let (c, _) = image.sample(0.5, 20.0, false).unwrap();
        assert_eq!((c.r, c.b), (255.0, 0.0));
        let (c, _) = image.sample(-3.0, 20.0, false).unwrap();
        assert_eq!((c.r, c.b), (255.0, 0.0));
        let nearest = Image { smooth: false, ..image };
        assert_eq!(nearest.nearest(-3.0, -3.0), 0);
        assert_eq!(nearest.nearest(500.0, 500.0), 4);
        // (…a destination too small for its scale to be a number: a colour all the same, at the point itself and past it)
        let tiny = Image { smooth: true, dst: [0.0, 0.0, 1e-320, 1e-320], scale: (f64::INFINITY, f64::INFINITY), ..nearest };
        for at in [0.0, 1.0, -1.0] {
            let (c, a) = tiny.sample(at, at, false).unwrap();
            assert!(!c.r.is_nan() && !c.b.is_nan() && !a.is_nan(), "{at}");
        }
    }

    #[test]
    fn rows_are_held_to_what_a_box_touches() {
        let mut buf = vec![0u8; 4 * 3 * 4];
        let rows: Vec<usize> = pixel_rows(&mut buf, 4, 3, Some([0.5, 1.0, 2.0, 2.0])).map(|row| row.len()).collect();
        assert_eq!(rows, vec![8]);
        assert_eq!(pixel_rows(&mut buf, 4, 3, None).count(), 3);
        assert_eq!(pixel_rows(&mut buf, 4, 3, Some([-9.0, -9.0, 99.0, 99.0])).map(|row| row.len()).sum::<usize>(), 48);
        assert_eq!(pixel_rows(&mut buf, 4, 3, Some([9.0, 9.0, 99.0, 99.0])).count(), 0);
        assert_eq!(pixel_rows(&mut buf, 4, 3, Some([f64::NAN, 0.0, f64::NAN, 1.0])).count(), 1);
    }

    #[test]
    fn a_pixel_with_its_alpha_fixed_shows_over_black() {
        let mut px = [255, 0, 100, 255, 255, 0, 100, 0, 200, 100, 0, 51];
        over_black(&mut px);
        assert_eq!(px, [255, 0, 100, 255, 0, 0, 0, 255, 40, 20, 0, 255]);
    }

    // A linear space has no transfer function: a CSS gray of 128 is 55 in `srgb-linear` and in `display-p3-linear`, whose
    // primaries leave a gray a gray; a conversion and its inverse come back; one between a space and itself does nothing.
    #[test]
    fn converts_between_the_four_spaces() {
        let (srgb, linear, p3, p3_linear) = (Space::of_code(0), Space::of_code(1), Space::of_code(2), Space::of_code(3));
        assert_eq!(Space::of_name("display-p3-linear"), p3_linear);
        assert_eq!(p3_linear.encoded(), p3);
        assert_eq!(convert_bytes(srgb, linear, [128, 128, 128]), [55.0, 55.0, 55.0]);
        assert_eq!(convert_bytes(srgb, p3_linear, [128, 128, 128]), [55.0, 55.0, 55.0]);
        assert_eq!(convert_bytes(linear, srgb, [55, 55, 55]), [128.0, 128.0, 128.0]);
        assert_eq!(convert_bytes(srgb, p3, [128, 128, 128]), [128.0, 128.0, 128.0]);
        let mut px = [255, 0, 0, 7];
        convert_buffer(srgb, p3, &mut px);
        assert_ne!(px, [255, 0, 0, 7]);
        assert_eq!(px[3], 7);
        let mut same = [1, 2, 3, 4];
        convert_buffer(linear, linear, &mut same);
        assert_eq!(same, [1, 2, 3, 4]);
        // (…a colour on the way to a bitmap: none for sRGB's)
        let c = Rgb { r: 128.0, g: 0.0, b: 0.0 };
        assert_eq!(in_space(srgb, c).r, 128.0);
        assert_eq!(in_space(linear, c).r, 55.0);
    }

    #[test]
    fn a_negative_extent_moves_a_rectangle() {
        assert_eq!(normalized([5.0, 6.0, -2.0, -3.0]), [3.0, 3.0, 2.0, 3.0]);
        assert_eq!(normalized([5.0, 6.0, 2.0, 3.0]), [5.0, 6.0, 2.0, 3.0]);
    }

    // HTML's early returns of fillRect, clearRect and strokeRect: non-finite first, no area for the two that fill, no
    // width AND no height for the one that strokes.
    #[test]
    fn a_rect_op_draws_what_html_says() {
        for how in [FILL_RECT, CLEAR_RECT, STROKE_RECT] {
            assert!(rect_draws(how, [0.0, 0.0, 1.0, 1.0]));
            assert!(rect_draws(how, [0.0, 0.0, -1.0, -1.0]));
            for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                assert!(!rect_draws(how, [bad, 0.0, 1.0, 1.0]));
                assert!(!rect_draws(how, [0.0, 0.0, 1.0, bad]));
            }
            assert!(!rect_draws(how, [0.0, 0.0, 0.0, 0.0]));
            assert!(!rect_draws(how, [0.0, 0.0, -0.0, 0.0]));
        }
        assert!(rect_draws(FILL_RECT, [0.0, 0.0, 0.0, 1.0]));
        assert!(!rect_draws(CLEAR_RECT, [0.0, 0.0, 1.0, 0.0]));
        assert!(rect_draws(STROKE_RECT, [0.0, 0.0, 0.0, 1.0]));
        assert!(rect_draws(STROKE_RECT, [0.0, 0.0, 1.0, 0.0]));
    }

    // Under a CTM with no rotation or shear a rectangle is a device box, whatever its scale (a -0 entry no rotation at
    // all); under any other, its corners' ring.
    #[test]
    fn a_rect_is_a_box_while_the_ctm_keeps_it_axis_aligned() {
        let rect = [1.0, 2.0, 3.0, 4.0];
        assert!(matches!(rect_shape([2.0, 0.0, 0.0, 3.0, 10.0, 20.0], rect), Shape::Box([12.0, 26.0, 18.0, 38.0])));
        assert!(matches!(rect_shape([2.0, -0.0, -0.0, 3.0, 0.0, 0.0], rect), Shape::Box(_)));
        match rect_shape([0.0, 1.0, -1.0, 0.0, 0.0, 0.0], rect) {
            Shape::Rings { rings, even_odd } => {
                assert_eq!(rings, vec![vec![(-2.0, 1.0), (-2.0, 4.0), (-6.0, 4.0), (-6.0, 1.0)]]);
                assert!(!even_odd);
            }
            _ => panic!("a rotated rectangle is a ring"),
        }
    }


    // A half: 1, a half, the largest, past it infinity, the least subnormal; ties to even; every byte over 255 back to
    // itself through a half, as a float16 ImageData keeps an 8-bit canvas's pixels.
    #[test]
    fn halves_round_to_the_nearest_even_and_keep_every_byte() {
        assert_eq!((half_bits(1.0), half_bits(0.5), half_bits(65504.0), half_bits(65520.0)), (0x3c00, 0x3800, 0x7bff, 0x7c00));
        assert_eq!((half_bits(2f64.powi(-24)), half_bits(-0.0), half_bits(f64::NAN) & 0x7c00), (1, 0x8000, 0x7c00));
        assert_eq!(half_bits(1.0 + 2f64.powi(-11)), 0x3c00);
        assert_eq!(half_bits(1.0 + 3.0 * 2f64.powi(-11)), 0x3c02);
        assert_eq!((half_value(0x3c00), half_value(0x0001), half_value(0xfc00)), (1.0, 2f64.powi(-24), f64::NEG_INFINITY));
        for b in 0..=255u8 {
            assert_eq!(byte(half_value(half_bits(f64::from(b) / 255.0)) * 255.0), b);
        }
    }

    #[test]
    fn stores_as_a_clamped_array() {
        assert_eq!(byte(0.5), 0);
        assert_eq!(byte(1.5), 2);
        assert_eq!(byte(254.5), 254);
        assert_eq!(byte(-3.0), 0);
        assert_eq!(byte(300.0), 255);
        assert_eq!(byte(f64::NAN), 0);
    }

    #[test]
    fn covers_a_half_pixel_box_edge() {
        let mut got = Vec::new();
        Shape::Box([0.5, 0.0, 2.0, 1.0]).cover(4, 1, (0.0, 0.0), &mut |x, y, c| got.push((x, y, c))).unwrap();
        assert_eq!(got, vec![(0, 0, 0.5), (1, 0, 1.0)]);
    }

    #[test]
    fn fills_a_ring_by_winding() {
        let square = vec![(0.0, 0.0), (2.0, 0.0), (2.0, 2.0), (0.0, 2.0)];
        let mut n = 0;
        Shape::Rings { rings: vec![square.clone(), square], even_odd: true }.cover(4, 4, (0.0, 0.0), &mut |_, _, _| n += 1).unwrap();
        assert_eq!(n, 0);
        let mut got = Vec::new();
        Shape::Rings { rings: vec![vec![(0.0, 0.0), (2.0, 0.0), (2.0, 2.0), (0.0, 2.0)]], even_odd: false }.cover(4, 4, (0.0, 0.0), &mut |x, y, c| got.push((x, y, c))).unwrap();
        assert_eq!(got.len(), 4);
        assert!(got.iter().all(|&(_, _, c)| c == 1.0));
    }

    #[test]
    fn crops_resizes_and_flips_a_bitmap() {
        let px: Vec<u8> = (0..4u8).flat_map(|n| [n, 0, 0, 255]).collect();   // 2 × 2: 0 1 / 2 3
        let (out, w, h) = bitmap_pixels(&px, [2.0, 2.0, 1.0, 1.0, 0.0, -1.0, 2.0, f64::NAN, f64::NAN, 1.0], ResizeQuality::Pixelated).unwrap();
        assert_eq!((w, h), (1.0, 2.0));
        assert_eq!([out[0], out[4]], [2, 0]);
        let (out, w, h) = bitmap_pixels(&px, [2.0, 2.0, 1.0, -1.0, 0.0, 2.0, 1.0, 4.0, f64::NAN, 0.0], ResizeQuality::Pixelated).unwrap();
        assert_eq!((w, h), (4.0, 2.0));
        assert_eq!(out[..16], [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 0, 0, 0, 255]);
        assert!(bitmap_pixels(&px, [2.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 65536.0, 65536.0, 0.0], ResizeQuality::Pixelated).is_none());
    }

    #[test]
    fn composites_source_over_and_xor() {
        let mut buf = [0, 0, 255, 255];
        composite(&mut buf, 0, Rgb { r: 255.0, g: 0.0, b: 0.0 }, 0.5, Op::SourceOver);
        assert_eq!(buf, [128, 0, 128, 255]);
        let mut buf = [0, 0, 255, 255];
        composite(&mut buf, 0, Rgb { r: 255.0, g: 0.0, b: 0.0 }, 1.0, Op::Xor);
        assert_eq!(buf, [0, 0, 0, 0]);
    }
}

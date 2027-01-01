// The 2D canvas's paths (HTML §4.12.5.1.6, building paths; §4.12.5.1.8, drawing paths): curves and arcs flattened to
// the points a path keeps, SVG path data read into the calls that build it (Path2D's constructor), a path's points in
// device space for a fill, the outline a stroke paints (its dash pattern, joins and caps), and whether a point is in a
// path or on its stroke. The page side keeps a path's points; every computation on them is here.

use smallvec::SmallVec;
use std::f64::consts::{PI, TAU};

pub(crate) type Ring = Vec<(f64, f64)>;
type Matrix = [f64; 6];

fn apply(m: &Matrix, x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}
// …on the canvas, however far from it: a scale past what a number holds leaves a point at the far end of a float's range, as
// both engines' have it, and a shape one that still has insides.
const FAR: f64 = f32::MAX as f64;
fn placed(m: &Matrix, x: f64, y: f64) -> (f64, f64) {
    let (x, y) = apply(m, x, y);
    (x.clamp(-FAR, FAR), y.clamp(-FAR, FAR))
}
pub(crate) fn invert(m: &Matrix) -> Option<Matrix> {
    let det = m[0] * m[3] - m[1] * m[2];
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    let id = 1.0 / det;
    Some([m[3] * id, -m[1] * id, -m[2] * id, m[0] * id, (m[2] * m[5] - m[3] * m[4]) * id, (m[1] * m[4] - m[0] * m[5]) * id])
}

// ── flattening ──
// A cubic Bézier from (x0, y0) through the control points to (x, y), as the points after its start: enough of them for
// the curve to stay smooth at `scale` (the CTM's), 8 to 256.
fn cubic(p: [f64; 8], scale: f64) -> Vec<(f64, f64)> {
    let [x0, y0, c1x, c1y, c2x, c2y, x, y] = p;
    let len = (c1x - x0).hypot(c1y - y0) + (c2x - c1x).hypot(c2y - c1y) + (x - c2x).hypot(y - c2y);
    let n = (scale * len / 8.0).ceil().clamp(8.0, 256.0) as usize;
    (1..=n)
        .map(|i| {
            let t = i as f64 / n as f64;
            let u = 1.0 - t;
            let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            (a * x0 + b * c1x + c * c2x + d * x, a * y0 + b * c1y + c * c2y + d * y)
        })
        .collect()
}
// …and a quadratic one.
fn quadratic(p: [f64; 6], scale: f64) -> Vec<(f64, f64)> {
    let [x0, y0, cx, cy, x, y] = p;
    let n = (scale * ((cx - x0).hypot(cy - y0) + (x - cx).hypot(y - cy)) / 8.0).ceil().clamp(8.0, 256.0) as usize;
    (1..=n)
        .map(|i| {
            let t = i as f64 / n as f64;
            let u = 1.0 - t;
            (u * u * x0 + 2.0 * u * t * cx + t * t * x, u * u * y0 + 2.0 * u * t * cy + t * t * y)
        })
        .collect()
}
// An elliptical arc — centre, radii, rotation, from `a0` to `a1`, anticlockwise where `ccw` — as its points, start to
// end. A sweep that is a whole nonzero number of turns draws the whole ellipse (`arc(0, 2π, true)`), not nothing.
fn arc(p: [f64; 8], scale: f64) -> Vec<(f64, f64)> {
    let [cx, cy, rx, ry, rot, a0, a1, ccw] = p;
    let (cos_r, sin_r) = (rot.cos(), rot.sin());
    let at = |t: f64| {
        let (ex, ey) = (rx * t.cos(), ry * t.sin());
        (cx + ex * cos_r - ey * sin_r, cy + ex * sin_r + ey * cos_r)
    };
    let delta = if ccw == 0.0 {
        let d = a1 - a0;
        let delta = if d >= TAU { TAU } else { (d % TAU + TAU) % TAU };
        if delta == 0.0 && d != 0.0 { TAU } else { delta }
    } else {
        let d = a0 - a1;
        let delta = if d >= TAU { -TAU } else { -((d % TAU + TAU) % TAU) };
        if delta == 0.0 && d != 0.0 { -TAU } else { delta }
    };
    let max_r = rx.max(ry) * scale;
    let n = (delta.abs() / TAU * max_r.max(12.0)).ceil().clamp(6.0, 2048.0) as usize;
    // A partial arc's samples cluster toward its ends (cosine spacing): a stroke's cap is square to the last CHORD,
    // and a chord as long as the middle ones tilts it far enough to overshoot the true end. A whole turn has no caps,
    // and a small arc's sample count sits near the floor, where the wider middle steps would show: both stay uniform.
    let uniform = delta.abs() >= TAU - 1e-9 || max_r < 16.0;
    (0..=n)
        .map(|i| {
            let u = i as f64 / n as f64;
            let s = if uniform { u } else { (1.0 - (PI * u).cos()) / 2.0 };
            at(a0 + delta * s)
        })
        .collect()
}
// arcTo's corner (§4.12.5.1.6): the tangent points on the two edges and the arc between them, `[t0x, t0y, cx, cy, a0,
// a1, ccw, t2x, t2y]` — or nothing where it is a straight line to the corner (a zero edge or radius, collinear points).
fn arc_to(p: [f64; 7]) -> Vec<f64> {
    let [x0, y0, x1, y1, x2, y2, r] = p;
    let (d01x, d01y, d21x, d21y) = (x0 - x1, y0 - y1, x2 - x1, y2 - y1);
    let (l01, l21) = (d01x.hypot(d01y), d21x.hypot(d21y));
    if l01 == 0.0 || l21 == 0.0 || r == 0.0 || d01x * d21y - d01y * d21x == 0.0 {
        return Vec::new();
    }
    let angle = ((d01x * d21x + d01y * d21y) / (l01 * l21)).clamp(-1.0, 1.0).acos();
    let tan = r / (angle / 2.0).tan();
    let (t0x, t0y) = (x1 + d01x / l01 * tan, y1 + d01y / l01 * tan);
    let (t2x, t2y) = (x1 + d21x / l21 * tan, y1 + d21y / l21 * tan);
    let (bx, by) = (d01x / l01 + d21x / l21, d01y / l01 + d21y / l21);
    let bl = match bx.hypot(by) {
        0.0 => 1.0,
        l => l,
    };
    let dc = r / (angle / 2.0).sin();
    let (cx, cy) = (x1 + bx / bl * dc, y1 + by / bl * dc);
    // (…the short way round)
    let a0 = (t0y - cy).atan2(t0x - cx);
    let mut delta = (t2y - cy).atan2(t2x - cx) - a0;
    while delta > PI {
        delta -= TAU;
    }
    while delta < -PI {
        delta += TAU;
    }
    vec![t0x, t0y, cx, cy, a0, a0 + delta, f64::from(u8::from(delta < 0.0)), t2x, t2y]
}

// ── SVG path data ──
// The calls a path data string makes (SVG 2 §9.3: M L H V C S Q T A Z, absolute and relative; a smooth curve reflects
// the last control point; an arc in endpoint form converted to its centre), flat: each a building op (`OP_MOVE_TO`,
// `OP_LINE_TO`, `OP_CUBIC`, `OP_QUADRATIC`, `OP_ELLIPSE`, `OP_CLOSE`) and its numbers. Data in error — one that does
// not open with a moveto, a segment short of a number, a number out of range, an arc flag other than one `0` or `1`,
// a character the grammar has no place for — is drawn up to the segment in error and no further (§9.5.4).
fn svg_path(d: &str) -> Vec<f64> {
    let mut data = PathData { b: d.as_bytes(), i: 0, after_number: false };
    let mut out = Vec::new();
    let (mut px, mut py, mut sx, mut sy, mut pcx, mut pcy) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    let mut last: Option<u8> = None;
    'parse: loop {
        let cmd = match data.command() {
            Some(c) => c,
            None if data.at_number() => match last {
                Some(b'M') => b'L',
                Some(b'm') => b'l',
                Some(c) if !c.eq_ignore_ascii_case(&b'Z') => c,
                _ => break,
            },
            None => break,
        };
        if last.is_none() && !cmd.eq_ignore_ascii_case(&b'M') {
            break;
        }
        macro_rules! num {
            () => {
                match data.number() {
                    Some(v) => v,
                    None => break 'parse,
                }
            };
        }
        let (ox, oy) = if cmd.is_ascii_lowercase() { (px, py) } else { (0.0, 0.0) };
        let smooth = |kinds: &[u8]| last.is_some_and(|c| kinds.contains(&c.to_ascii_lowercase()));
        match cmd.to_ascii_uppercase() {
            b'M' => {
                (px, py) = (ox + num!(), oy + num!());
                out.extend([OP_MOVE_TO as f64, px, py]);
                (sx, sy) = (px, py);
            }
            b'L' => {
                (px, py) = (ox + num!(), oy + num!());
                out.extend([OP_LINE_TO as f64, px, py]);
            }
            b'H' => {
                px = ox + num!();
                out.extend([OP_LINE_TO as f64, px, py]);
            }
            b'V' => {
                py = oy + num!();
                out.extend([OP_LINE_TO as f64, px, py]);
            }
            b'C' | b'S' => {
                let (c1x, c1y) = if cmd.eq_ignore_ascii_case(&b'C') {
                    (ox + num!(), oy + num!())
                } else if smooth(b"cs") {
                    (2.0 * px - pcx, 2.0 * py - pcy)
                } else {
                    (px, py)
                };
                let (c2x, c2y, ex, ey) = (ox + num!(), oy + num!(), ox + num!(), oy + num!());
                out.extend([OP_CUBIC as f64, c1x, c1y, c2x, c2y, ex, ey]);
                (pcx, pcy, px, py) = (c2x, c2y, ex, ey);
            }
            b'Q' | b'T' => {
                let (cx, cy) = if cmd.eq_ignore_ascii_case(&b'Q') {
                    (ox + num!(), oy + num!())
                } else if smooth(b"qt") {
                    (2.0 * px - pcx, 2.0 * py - pcy)
                } else {
                    (px, py)
                };
                let (ex, ey) = (ox + num!(), oy + num!());
                out.extend([OP_QUADRATIC as f64, cx, cy, ex, ey]);
                (pcx, pcy, px, py) = (cx, cy, ex, ey);
            }
            b'A' => {
                let (rx, ry, rot) = (num!(), num!(), num!() * PI / 180.0);
                let (Some(large), Some(sweep)) = (data.flag(), data.flag()) else { break };
                let (ex, ey) = (ox + num!(), oy + num!());
                svg_arc(&mut out, [px, py, rx, ry, rot, f64::from(u8::from(large)), f64::from(u8::from(sweep)), ex, ey]);
                (px, py) = (ex, ey);
            }
            b'Z' => {
                out.push(OP_CLOSE as f64);
                (px, py) = (sx, sy);
            }
            _ => break,
        }
        last = Some(cmd);
    }
    out
}

// Path data read a token at a time (SVG 2 §9.3.9's grammar): whitespace anywhere between tokens, and one comma
// between two numbers (or flags) — after a number, never after a command letter.
struct PathData<'a> {
    b: &'a [u8],
    i: usize,
    after_number: bool,
}

impl PathData<'_> {
    fn skip_ws(&mut self) {
        while self.b.get(self.i).is_some_and(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\x0C' | b'\r')) {
            self.i += 1;
        }
    }
    // Past the separator before an argument.
    fn separator(&mut self) {
        self.skip_ws();
        if self.after_number && self.b.get(self.i) == Some(&b',') {
            self.i += 1;
            self.skip_ws();
        }
    }
    // A command letter, where one comes next.
    fn command(&mut self) -> Option<u8> {
        self.skip_ws();
        let c = *self.b.get(self.i).filter(|c| b"MmZzLlHhVvCcSsQqTtAa".contains(c))?;
        self.i += 1;
        self.after_number = false;
        Some(c)
    }
    // Whether an argument comes next (a command's implicit repetition).
    fn at_number(&mut self) -> bool {
        let at = self.i;
        self.separator();
        let yes = self.b.get(self.i).is_some_and(|c| c.is_ascii_digit() || matches!(c, b'+' | b'-' | b'.'));
        self.i = at;
        yes
    }
    // A number (`-1.5e3`, `.5`, `1.`, the two of `1.5.5`): None where none comes next, or it is out of range.
    fn number(&mut self) -> Option<f64> {
        self.separator();
        let (b, start) = (self.b, self.i);
        let mut j = start + usize::from(b.get(start).is_some_and(|c| matches!(c, b'+' | b'-')));
        let digits = |j: &mut usize| {
            let from = *j;
            while b.get(*j).is_some_and(u8::is_ascii_digit) {
                *j += 1;
            }
            *j > from
        };
        let mut any = digits(&mut j);
        if b.get(j) == Some(&b'.') {
            let mut k = j + 1;
            if digits(&mut k) || any {
                any = true;
                j = k;
            }
        }
        if !any {
            return None;
        }
        if b.get(j).is_some_and(|c| matches!(c, b'e' | b'E')) {
            let mut k = j + 1 + usize::from(b.get(j + 1).is_some_and(|c| matches!(c, b'+' | b'-')));
            if digits(&mut k) {
                j = k;
            }
        }
        let v = std::str::from_utf8(&b[start..j]).ok()?.parse::<f64>().ok().filter(|v| v.is_finite())?;
        self.i = j;
        self.after_number = true;
        Some(v)
    }
    // An arc flag: one `0` or `1` character, which may run straight into what follows (`0150` is two flags and 50).
    fn flag(&mut self) -> Option<bool> {
        self.separator();
        let c = *self.b.get(self.i).filter(|c| matches!(c, b'0' | b'1'))?;
        self.i += 1;
        self.after_number = true;
        Some(c == b'1')
    }
}
// An SVG arc in endpoint form (SVG 2 §B.2.4) as the ellipse() call that draws it, or a line where a radius is zero.
fn svg_arc(out: &mut Vec<f64>, p: [f64; 9]) {
    let [x0, y0, rx, ry, rot, large, sweep, x, y] = p;
    if rx == 0.0 || ry == 0.0 {
        out.extend([OP_LINE_TO as f64, x, y]);
        return;
    }
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    let (cos, sin) = (rot.cos(), rot.sin());
    let (dx, dy) = ((x0 - x) / 2.0, (y0 - y) / 2.0);
    let (x1, y1) = (cos * dx + sin * dy, -sin * dx + cos * dy);
    let lambda = x1 * x1 / (rx * rx) + y1 * y1 / (ry * ry);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }
    let sign = if large != sweep { 1.0 } else { -1.0 };
    let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let co = sign * (num.max(0.0) / den).sqrt();
    let (cx1, cy1) = (co * rx * y1 / ry, -co * ry * x1 / rx);
    let (cx, cy) = (cos * cx1 - sin * cy1 + (x0 + x) / 2.0, sin * cx1 + cos * cy1 + (y0 + y) / 2.0);
    let ang = |ux: f64, uy: f64, vx: f64, vy: f64| {
        let d = ((ux * ux + uy * uy) * (vx * vx + vy * vy)).sqrt();
        let a = ((ux * vx + uy * vy) / d).clamp(-1.0, 1.0).acos();
        if ux * vy - uy * vx < 0.0 { -a } else { a }
    };
    let theta = ang(1.0, 0.0, (x1 - cx1) / rx, (y1 - cy1) / ry);
    let mut d_theta = ang((x1 - cx1) / rx, (y1 - cy1) / ry, (-x1 - cx1) / rx, (-y1 - cy1) / ry);
    let sweep = sweep != 0.0;
    if !sweep && d_theta > 0.0 {
        d_theta -= TAU;
    } else if sweep && d_theta < 0.0 {
        d_theta += TAU;
    }
    out.extend([OP_ELLIPSE as f64, cx, cy, rx, ry, rot, theta, theta + d_theta, f64::from(u8::from(!sweep))]);
}

// ── a path being built ──
// The page side holds a path as one Float64Array, which the building ops write in place: `[len, cx, cy, cur,
// …subpaths]` — the length in use, the current point in USER space (what the curve and arc math starts from), and the
// offset of the subpath the next point joins (-1 where there is none, so no current point) — each subpath `[closed,
// count, x, y, …]`, its points in their STORED form: device space for a context's own path (the CTM as each point was
// added, baked in — a later transform does not move a point already in the path), user space for a Path2D (the
// consuming context's CTM maps it at paint time). An op that outgrows the array writes a bigger one.
const HEAD: usize = 4;
// …and each point's numbers in a path array: x, y, and whether it is one INSIDE a curve that was flattened, no corner of the path.
const POINT: usize = 3;

struct Builder<'a> {
    // The array as handed over, its first `len` in use; what the op adds goes to `tail`, after them.
    old: &'a mut [f64],
    len: usize,
    tail: SmallVec<[f64; 16]>,
    cx: f64,
    cy: f64,
    cur: Option<usize>,
    // The CTM each added point is baked through (a context's own path).
    ctm: Option<Matrix>,
}

impl<'a> Builder<'a> {
    // A builder over `old` — a fresh empty path where it holds none. The array is the page's own (a Path2D's `_buf`
    // is an ordinary property), so nothing in it is trusted to index by: a current subpath is taken only where its
    // header and a point lie in the length in use, and is otherwise none.
    fn new(old: &'a mut [f64], ctm: Option<Matrix>) -> Builder<'a> {
        let len = used(old);
        if len < HEAD {
            return Builder { old, len: 0, tail: SmallVec::from_elem(0.0, HEAD), cx: 0.0, cy: 0.0, cur: None, ctm };
        }
        let cur = (old[3] >= HEAD as f64 && old[3] + ((2 + POINT) as f64) <= len as f64).then_some(old[3] as usize);
        let (cx, cy) = (old[1], old[2]);
        Builder { old, len, tail: SmallVec::new(), cx, cy, cur, ctm }
    }
    // The flattening resolution of the CTM's scale: a curve stays smooth in device pixels.
    fn scale(&self) -> f64 {
        self.ctm.map_or(1.0, |m| match m[0].hypot(m[1]).max(m[2].hypot(m[3])) {
            s if s > 0.0 => s,
            _ => 1.0,
        })
    }
    fn slot(&mut self, off: usize) -> &mut f64 {
        if off < self.len { &mut self.old[off] } else { &mut self.tail[off - self.len] }
    }
    fn end(&self) -> usize {
        self.len + self.tail.len()
    }

    // Write what the op built: in place where it fits, else into a new array returned (twice the room, so a path
    // built a point at a time is copied a logarithmic number of times).
    fn finish(self) -> Option<Vec<f64>> {
        let end = self.end();
        let head = [end as f64, self.cx, self.cy, self.cur.map_or(-1.0, |c| c as f64)];
        if end <= self.old.len() {
            self.old[self.len..end].copy_from_slice(&self.tail);
            self.old[..HEAD].copy_from_slice(&head);
            return None;
        }
        let mut out = Vec::with_capacity((self.old.len() * 2).max(end).max(64));
        out.extend_from_slice(&self.old[..self.len]);
        out.extend_from_slice(&self.tail);
        out[..HEAD].copy_from_slice(&head);
        out.resize(out.capacity(), 0.0);
        Some(out)
    }

    // Add a user-space point to the current subpath, in its stored form.
    fn store(&mut self, x: f64, y: f64) {
        self.store_point((x, y), false);
    }
    // …those of a curve: all but its ends are inside it.
    fn store_curve(&mut self, points: &[(f64, f64)], from_first: bool) {
        for (i, &point) in points.iter().enumerate() {
            self.store_point(point, (i > 0 || !from_first) && i + 1 < points.len());
        }
    }
    fn store_point(&mut self, (x, y): (f64, f64), in_curve: bool) {
        let (x, y) = self.ctm.map_or((x, y), |m| placed(&m, x, y));
        self.tail.extend([x, y, f64::from(u8::from(in_curve))]);
        let c = self.cur.expect("a subpath to add to");
        *self.slot(c + 1) += 1.0;
    }
    // Start a new subpath at (x, y), the current point.
    fn move_to(&mut self, x: f64, y: f64) {
        self.cur = Some(self.end());
        self.tail.extend([0.0, 0.0]);
        self.store(x, y);
        (self.cx, self.cy) = (x, y);
    }
    // "Ensure there is a subpath for (x, y)": where there is no current point, one is started there.
    fn ensure(&mut self, x: f64, y: f64) {
        if self.cur.is_none() {
            self.move_to(x, y);
        }
    }
    fn line_to(&mut self, x: f64, y: f64) {
        if self.cur.is_none() {
            return self.move_to(x, y);
        }
        self.store(x, y);
        (self.cx, self.cy) = (x, y);
    }
    // Mark the current subpath closed, and start the next at its first point — the point as STORED, not re-baked
    // through a CTM that may have changed since — taken back to user space for the curve math.
    fn close(&mut self) {
        let Some(c) = self.cur else { return };
        *self.slot(c) = 1.0;
        let (fx, fy) = (*self.slot(c + 2), *self.slot(c + 3));
        self.cur = Some(self.end());
        self.tail.extend([0.0, 1.0, fx, fy, 0.0]);
        (self.cx, self.cy) = self.ctm.and_then(|m| invert(&m)).map_or((fx, fy), |inv| apply(&inv, fx, fy));
    }
    // A closed rectangle, leaving a new subpath at its corner.
    fn rect(&mut self, x: f64, y: f64, w: f64, h: f64) {
        let start = self.end();
        self.cur = Some(start);
        self.tail.extend([1.0, 0.0]);
        for (px, py) in [(x, y), (x + w, y), (x + w, y + h), (x, y + h)] {
            self.store(px, py);
        }
        self.move_to(x, y);
    }
    fn cubic_to(&mut self, p: [f64; 6]) {
        self.ensure(p[0], p[1]);
        self.store_curve(&cubic([self.cx, self.cy, p[0], p[1], p[2], p[3], p[4], p[5]], self.scale()), false);
        (self.cx, self.cy) = (p[4], p[5]);
    }
    fn quadratic_to(&mut self, p: [f64; 4]) {
        self.ensure(p[0], p[1]);
        self.store_curve(&quadratic([self.cx, self.cy, p[0], p[1], p[2], p[3]], self.scale()), false);
        (self.cx, self.cy) = (p[2], p[3]);
    }
    // An elliptical arc (`arc`), joined to the current point by its first point — or starting the subpath there.
    fn arc(&mut self, p: [f64; 8]) {
        let pts = arc(p, self.scale());
        if self.cur.is_none() {
            self.move_to(pts[0].0, pts[0].1);
        }
        self.store_curve(&pts, true);
        (self.cx, self.cy) = *pts.last().expect("an arc has points");
    }
    // arcTo: the edge to the first tangent point and the arc to the second (`arc_to`), or a line to the corner.
    fn arc_to(&mut self, [x1, y1, x2, y2, r]: [f64; 5]) {
        self.ensure(x1, y1);
        let c = arc_to([self.cx, self.cy, x1, y1, x2, y2, r]);
        if c.is_empty() {
            return self.line_to(x1, y1);
        }
        self.line_to(c[0], c[1]);
        self.arc([c[2], c[3], r, r, 0.0, c[4], c[5], c[6]]);
        (self.cx, self.cy) = (c[7], c[8]);
    }
    // roundRect (§4.12.5.1.6): `radii` 1 to 4 (x, y) pairs in CSS corner order with its shorthands, a non-finite one
    // making the call nothing and a negative one a RangeError, in the order they come; scaled down together where
    // corners would overlap. A rectangle of negative width or height swaps its corners to keep them where they show, and
    // one of each winds the other way. It leaves a new subpath at (x, y), as rect() does.
    fn round_rect(&mut self, [mut x, mut y, mut w, mut h]: [f64; 4], radii: &[(f64, f64)]) -> Result<(), Refusal> {
        if !(1..=4).contains(&radii.len()) {
            return Err(Refusal::Range("roundRect takes one to four radii"));
        }
        for &(rx, ry) in radii {
            if !rx.is_finite() || !ry.is_finite() {
                return Ok(());
            }
            if rx < 0.0 || ry < 0.0 {
                return Err(Refusal::Range("a roundRect radius is negative"));
            }
        }
        let r = |i: usize| radii[i];
        let mut c = match radii.len() {
            1 => [r(0); 4],
            2 => [r(0), r(1), r(0), r(1)],
            3 => [r(0), r(1), r(2), r(1)],
            _ => [r(0), r(1), r(2), r(3)],
        };
        let flip = (w < 0.0) != (h < 0.0);
        if w < 0.0 {
            (x, w) = (x + w, -w);
            c = [c[1], c[0], c[3], c[2]];
        }
        if h < 0.0 {
            (y, h) = (y + h, -h);
            c = [c[3], c[2], c[1], c[0]];
        }
        // (…an edge whose corners have no radius constrains nothing; a zero-length one collapses them)
        let ratio = |num: f64, den: f64| if den > 0.0 { num / den } else { f64::INFINITY };
        let k = 1f64
            .min(ratio(w, c[0].0 + c[1].0))
            .min(ratio(w, c[3].0 + c[2].0))
            .min(ratio(h, c[0].1 + c[3].1))
            .min(ratio(h, c[1].1 + c[2].1));
        let [tl, tr, br, bl] = c.map(|(rx, ry)| (rx * k, ry * k));
        let q = PI / 2.0;
        self.move_to(x + tl.0, y);
        self.line_to(x + w - tr.0, y);
        self.arc([x + w - tr.0, y + tr.1, tr.0, tr.1, 0.0, -q, 0.0, 0.0]);
        self.line_to(x + w, y + h - br.1);
        self.arc([x + w - br.0, y + h - br.1, br.0, br.1, 0.0, 0.0, q, 0.0]);
        self.line_to(x + bl.0, y + h);
        self.arc([x + bl.0, y + h - bl.1, bl.0, bl.1, 0.0, q, PI, 0.0]);
        self.line_to(x, y + tl.1);
        self.arc([x + tl.0, y + tl.1, tl.0, tl.1, 0.0, PI, 3.0 * q, 0.0]);
        let sub = self.cur.expect("the rectangle's subpath") - self.len;
        self.close();
        if flip {
            let pts = &mut self.tail[sub + 2..self.cur.expect("the subpath after it") - self.len];
            pts.reverse();
            // (…the numbers of each, turned round with them, put back in their order)
            pts.chunks_exact_mut(POINT).for_each(|p| p.reverse());
        }
        self.move_to(x, y);
        Ok(())
    }

    // Append `src`'s subpaths (a path array), through `m` where given; the last of them is then the one a next point
    // joins, its last point the current point.
    fn add(&mut self, src: &[f64], m: Option<Matrix>) {
        let (len, mut k) = (used(src), HEAD);
        while k + 1 < len {
            let (closed, n) = (src[k], src[k + 1] as usize);
            let Some(pts) = src.get(k + 2..k + 2 + POINT * n) else { break };
            self.cur = Some(self.end());
            self.tail.extend([closed, n as f64]);
            for p in pts.chunks_exact(POINT) {
                let (x, y) = m.map_or((p[0], p[1]), |m| apply(&m, p[0], p[1]));
                self.tail.extend([x, y, p[2]]);
                (self.cx, self.cy) = (x, y);
            }
            k += 2 + POINT * n;
        }
    }

    // The calls SVG path data makes (`svg_path`), made.
    fn svg(&mut self, d: &str) {
        let c = svg_path(d);
        let mut k = 0;
        while k < c.len() {
            let (op, n) = (c[k] as i32, arity(c[k] as i32));
            let _ = self.op(op, &c[k + 1..k + 1 + n]);
            k += 1 + n;
        }
    }

    // A building op (`canvasPath`'s `op`) on its arguments (`arity` of them; an anticlockwise flag 1 or 0): a
    // non-finite one makes it nothing, a negative radius refuses it.
    fn op(&mut self, op: i32, a: &[f64]) -> Result<(), Refusal> {
        let flag = usize::from(matches!(op, OP_ARC | OP_ELLIPSE));
        if !a.iter().take(arity(op) - flag).all(|v| v.is_finite()) {
            return Ok(());
        }
        let arr = |n: usize| -> &[f64] { &a[..n] };
        match op {
            OP_MOVE_TO => self.move_to(a[0], a[1]),
            OP_LINE_TO => self.line_to(a[0], a[1]),
            OP_CLOSE => self.close(),
            OP_RECT => self.rect(a[0], a[1], a[2], a[3]),
            OP_ROUND_RECT => {
                let radii: Vec<(f64, f64)> = a[4..].chunks_exact(2).map(|p| (p[0], p[1])).collect();
                self.round_rect(arr(4).try_into().expect("four"), &radii)?;
            }
            OP_CUBIC => self.cubic_to(arr(6).try_into().expect("six")),
            OP_QUADRATIC => self.quadratic_to(arr(4).try_into().expect("four")),
            OP_ARC => {
                if a[2] < 0.0 {
                    return Err(Refusal::IndexSize("the radius is negative"));
                }
                self.arc([a[0], a[1], a[2], a[2], 0.0, a[3], a[4], f64::from(u8::from(a[5] == 1.0))]);
            }
            OP_ELLIPSE => {
                if a[2] < 0.0 || a[3] < 0.0 {
                    return Err(Refusal::IndexSize("a radius is negative"));
                }
                self.arc([a[0], a[1], a[2], a[3], a[4], a[5], a[6], f64::from(u8::from(a[7] == 1.0))]);
            }
            OP_ARC_TO => {
                if a[4] < 0.0 {
                    return Err(Refusal::IndexSize("the radius is negative"));
                }
                self.arc_to(arr(5).try_into().expect("five"));
            }
            OP_RESET => {
                // (…an empty path, in the array it had)
                (self.len, self.cur, self.cx, self.cy) = (0, None, 0.0, 0.0);
                self.tail = SmallVec::from_elem(0.0, HEAD);
            }
            _ => {}
        }
        Ok(())
    }
}

// How many numbers an op takes — roundRect its rectangle, before the radii.
fn arity(op: i32) -> usize {
    match op {
        OP_MOVE_TO | OP_LINE_TO => 2,
        OP_RECT | OP_ROUND_RECT | OP_QUADRATIC => 4,
        OP_ARC_TO => 5,
        OP_CUBIC | OP_ARC => 6,
        OP_ELLIPSE => 8,
        _ => 0,
    }
}

const OP_MOVE_TO: i32 = 0;
const OP_LINE_TO: i32 = 1;
const OP_CLOSE: i32 = 2;
const OP_RECT: i32 = 3;
const OP_ROUND_RECT: i32 = 4;
const OP_CUBIC: i32 = 5;
const OP_QUADRATIC: i32 = 6;
const OP_ARC: i32 = 7;
const OP_ELLIPSE: i32 = 8;
const OP_ARC_TO: i32 = 9;
const OP_RESET: i32 = 10;

// Why an op refused its arguments: the script exception it throws.
enum Refusal {
    Range(&'static str),
    IndexSize(&'static str),
}

// The length of a path array in use.
fn used(path: &[f64]) -> usize {
    path.first().map_or(0, |&l| l as usize).min(path.len())
}

// ── a path, to rasterize ──
// The CTM, and the path's points — in device space already where `baked` (the context's own path, transformed as each
// point was added), else in user space (a Path2D, or a rectangle), which the CTM maps.
pub(crate) struct Path {
    ctm: Matrix,
    baked: bool,
    subs: Vec<Subpath>,
}
struct Subpath {
    closed: bool,
    points: Ring,
    // Whether each is inside a curve — none, of an outline that doesn't tell.
    in_curve: Vec<bool>,
}
impl Subpath {
    // One of straight lines.
    fn of_lines(closed: bool, points: Ring) -> Subpath {
        Subpath { closed, points, in_curve: Vec::new() }
    }
}

impl Path {
    // A path array's (`Builder`), each subpath `[closed, count, x, y, in a curve, …]` — the array the page's own, so nothing in it is
    // trusted to index by.
    pub(crate) fn of(path: &[f64], ctm: Matrix, baked: bool) -> Option<Path> {
        let flat = path.get(HEAD..used(path)).unwrap_or(&[]);
        let mut subs = Vec::new();
        let mut k = 0;
        while k + 1 < flat.len() {
            let (closed, n) = (flat[k] != 0.0, flat[k + 1] as usize);
            let points = flat.get(k + 2..n.checked_mul(POINT)?.checked_add(k + 2)?)?.chunks_exact(POINT);
            subs.push(Subpath { closed, points: points.clone().map(|p| (p[0], p[1])).collect(), in_curve: points.map(|p| p[2] != 0.0).collect() });
            k += 2 + POINT * n;
        }
        Some(Path { ctm, baked, subs })
    }
    // …a user-space rectangle's: its closed corners.
    pub(crate) fn rect(ctm: Matrix, [x, y, w, h]: [f64; 4]) -> Path {
        Path { ctm, baked: false, subs: vec![Subpath::of_lines(true, vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)])] }
    }

    // The rings its fill or its stroke covers, as `how` says (`FILL_NONZERO` …) under the state `s`'s pen, and whether
    // they fill even-odd.
    pub(crate) fn rings(&self, how: u32, s: &crate::canvas_state::State) -> (Vec<Ring>, bool) {
        match how {
            FILL_EVEN_ODD => (self.fill_rings(), true),
            STROKE => (self.stroke_rings(&Pen::of(s)), false),
            FOCUS_RING => (self.stroke_rings(&Pen::focus_ring()), false),
            _ => (self.fill_rings(), false),
        }
    }

    // The rings a fill covers: every subpath of two points or more (implicitly closed), in device space.
    pub(crate) fn fill_rings(&self) -> Vec<Ring> {
        let subs = self.subs.iter().map(|sub| &sub.points).filter(|pts| pts.len() >= 2);
        if self.baked {
            return subs.cloned().collect();
        }
        subs.map(|pts| pts.iter().map(|&(x, y)| placed(&self.ctm, x, y)).collect()).collect()
    }

    // The rings a stroke with `pen` covers, in device space, wound the same way (`Covered`) so their nonzero fill is
    // their union (a translucent stroke darkens no corner). The pen works in user space — a non-uniform CTM gives an
    // elliptical pen — so a baked path's points go back through the CTM inverted first: the pen is the CURRENT
    // transform's, whatever the path was built under. A singular CTM strokes nothing.
    pub(crate) fn stroke_rings(&self, pen: &Pen) -> Vec<Ring> {
        let mut rings = Covered(Vec::new());
        let back = if self.baked {
            let Some(inv) = invert(&self.ctm) else { return rings.0 };
            Some(inv)
        } else {
            None
        };
        let stroker = Stroker::new(self.ctm, pen);
        for Subpath { closed, points, in_curve } in &self.subs {
            // (…nor one scaled past what a number holds: Chrome and Firefox)
            if points.len() < 2 || self.baked && points.iter().any(|&(x, y)| x.abs().max(y.abs()) >= FAR) {
                continue;
            }
            let in_curve = in_curve.iter().copied().chain(std::iter::repeat(false));
            let mut pts: Vec<Vertex> = points.iter().zip(in_curve).map(|(&(x, y), in_curve)| Vertex { at: back.map_or((x, y), |inv| apply(&inv, x, y)), in_curve, along: 0.0 }).collect();
            let length = if pen.dash.is_empty() { 0.0 } else { lengths(&mut pts, *closed) };
            stroker.smooth(&mut pts, *closed);
            if pen.dash.is_empty() {
                stroker.polyline(&mut rings, &pts, *closed);
            } else {
                for (piece, piece_closed) in dash_polyline(&pts, length, *closed, &pen.dash, pen.dash_offset, stroker.half) {
                    stroker.polyline(&mut rings, &piece, piece_closed);
                }
            }
        }
        rings.0
    }

    pub(crate) fn singular(&self) -> bool {
        self.ctm[0] * self.ctm[3] == self.ctm[1] * self.ctm[2]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Cap {
    Butt,
    Round,
    Square,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Join {
    Miter,
    Round,
    Bevel,
}
// A stroke's pen.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Pen {
    width: f64,
    cap: Cap,
    join: Join,
    miter_limit: f64,
    dash: Vec<f64>,
    dash_offset: f64,
}

impl Pen {
    // The drawing state's: its line width, caps, joins, miter limit and dash pattern (canvas_state.rs `CAPS`, `JOINS`).
    pub(crate) fn of(s: &crate::canvas_state::State) -> Pen {
        Pen {
            width: s.line_width,
            cap: match s.cap {
                1 => Cap::Round,
                2 => Cap::Square,
                _ => Cap::Butt,
            },
            join: match s.join {
                1 => Join::Round,
                2 => Join::Bevel,
                _ => Join::Miter,
            },
            miter_limit: s.miter,
            dash_offset: s.dash_offset,
            dash: s.dash.clone(),
        }
    }
    // A focus ring's: a plain 2px line, whatever the state's.
    fn focus_ring() -> Pen {
        Pen { width: 2.0, cap: Cap::Butt, join: Join::Miter, miter_limit: 10.0, dash: Vec::new(), dash_offset: 0.0 }
    }
    // A glyph's, `width` wide: `-webkit-text-stroke`'s, and a synthesized bold's — mitered as SVG has a stroke by default,
    // and Skia (Compat §5.2 names no join: Chrome's; Firefox rounds them).
    pub(crate) fn lettering(width: f64) -> Pen {
        Pen { width, cap: Cap::Butt, join: Join::Miter, miter_limit: LETTERING_MITER, dash: Vec::new(), dash_offset: 0.0 }
    }
    // It at `scale` times the size, `more` wider.
    pub(crate) fn scaled(&self, scale: f64, more: f64) -> Pen {
        Pen { width: self.width * scale + more, dash: self.dash.iter().map(|d| d * scale).collect(), dash_offset: self.dash_offset * scale, ..self.clone() }
    }
}

// How far from the outline a corner of a glyph's stroke reaches, in half widths.
pub(crate) const LETTERING_MITER: f64 = 4.0;

// How many sides the circle of a round pen is drawn with at the least, and at the most; and how far inside the circle one of
// them may be, in device pixels.
const DISC_SIDES: [f64; 2] = [24.0, 256.0];
const DISC_FLAT: f64 = 0.05;

// A point of a line to stroke, and whether it is inside a curve rather than a corner.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Vertex {
    at: (f64, f64),
    in_curve: bool,
    // How far along the line it is, as the path was flattened (`lengths`), whatever is between two of its points since (`smooth`):
    // what a dash pattern goes by.
    along: f64,
}

// …of each point of `pts`, and of its whole length.
fn lengths(pts: &mut [Vertex], closed: bool) -> f64 {
    let apart = |a: Vertex, b: Vertex| (b.at.0 - a.at.0).hypot(b.at.1 - a.at.1);
    for i in 1..pts.len() {
        pts[i].along = pts[i - 1].along + apart(pts[i - 1], pts[i]);
    }
    let last = pts[pts.len() - 1];
    last.along + if closed { apart(last, pts[0]) } else { 0.0 }
}

struct Seg {
    p1: (f64, f64),
    p2: (f64, f64),
    ux: f64,
    uy: f64,
    nx: f64,
    ny: f64,
    len: f64,
    // …its end inside a curve.
    curves_on: bool,
}

impl Seg {
    // Where its edge on `side` (1 or -1) is beside its point `p`.
    fn beside(&self, p: (f64, f64), side: f64) -> (f64, f64) {
        (p.0 + side * self.nx, p.1 + side * self.ny)
    }
}

// A turn on a CURVE, whose segments are too short for the pen that draws them, which is a point of it rather than a corner: the
// pen's normal there, and the side the turn is on, where the offset of a segment alone would reach past that of the next — an arc's
// past its centre, its stroke wider than it is.
type CurveTurn = ((f64, f64), f64);

// The rings a stroke covers, all wound one way, but for what the offset of a curve past its centre crosses over itself to: that is
// wound the other way, and where a curve turns so far that it comes round over its own outer side a hole is left — Chrome 159 and
// Firefox 162, whose strokes are their outlines, filled.
struct Covered(Vec<Ring>);
impl Covered {
    fn push(&mut self, ring: Ring) {
        self.wound(ring, 1.0);
    }
    fn push_crossed(&mut self, ring: Ring) {
        self.wound(ring, -1.0);
    }
    fn wound(&mut self, mut ring: Ring, way: f64) {
        if signed_area(&ring) * way < 0.0 {
            ring.reverse();
        }
        self.0.push(ring);
    }
}

// Thickening polylines into rings: an offset quad per segment, a join at each inner (and a closed one's closing)
// vertex, a cap at each end of an open one — offsets in user space, mapped to device by `m`.
struct Stroker<'a> {
    m: Matrix,
    half: f64,
    pen: &'a Pen,
    // The most the transform scales a length by.
    scale: f64,
    // How many sides its circle has.
    sides: f64,
}

impl<'a> Stroker<'a> {
    fn new(m: Matrix, pen: &'a Pen) -> Stroker<'a> {
        let half = pen.width / 2.0;
        let scale = m[0].hypot(m[1]).max(m[2].hypot(m[3]));
        let radius = half * scale;
        let sides = if radius > DISC_FLAT { PI / (1.0 - DISC_FLAT / radius).acos() } else { 0.0 };
        Stroker { m, half, pen, scale, sides: sides.ceil().clamp(DISC_SIDES[0], DISC_SIDES[1]) }
    }
    fn tx(&self, x: f64, y: f64) -> (f64, f64) {
        apply(&self.m, x, y)
    }
    // The curves of a line, flattened before its pen was known, with the points between that the pen's edge needs to be round
    // (`DISC_FLAT`): each segment of one an arc between the tangents at its ends, which are those of the circle through the
    // points beside.
    fn smooth(&self, pts: &mut Vec<Vertex>, closed: bool) {
        // (…no more of them between two than make a half turn round, and a few where there are many points already; none at a turn
        // sharper than a curve has)
        const MOST: [f64; 2] = [3.0, 64.0];
        const MORE: f64 = 4096.0;
        const SHARPEST: f64 = 0.8;
        const AT_END: f64 = 1e-3;
        const THIN: f64 = 1.0;
        let n = pts.len();
        // (…its edges as near to it as a thin pen's are to what the curve was flattened to)
        if self.half * self.scale <= THIN || !pts.iter().any(|p| p.in_curve) {
            return;
        }
        let side = |i: usize| {
            let (a, b) = (pts[i % n].at, pts[(i + 1) % n].at);
            (b.0 - a.0, b.1 - a.1)
        };
        // The turn at point `i`, between the segment before it and the one after: None for a corner.
        let turn = |i: usize| {
            let (a, b) = (side((i + n - 1) % n), side(i));
            let (cos, sin) = (a.0 * b.0 + a.1 * b.1, a.0 * b.1 - a.1 * b.0);
            let lengths = [a.0.hypot(a.1), b.0.hypot(b.1)];
            (pts[i % n].in_curve && cos > SHARPEST * lengths[0] * lengths[1]).then(|| (sin.atan2(cos), lengths[0] / (lengths[0] + lengths[1])))
        };
        let most = (MORE / n as f64).clamp(MOST[0], MOST[1]);
        let mut out = Vec::with_capacity(n);
        for i in 0..if closed { n } else { n - 1 } {
            let (start, d) = (pts[i], side(i));
            out.push(start);
            // (…how far the tangent is from the segment: the turn's share of it, and at an end that is the curve's own as the
            // curvature goes on to there)
            let ends = [turn(i).map(|(turn, before)| turn * (1.0 - before)), turn(i + 1).map(|(turn, before)| turn * before)];
            let length = |i: usize| {
                let d = side(i);
                d.0.hypot(d.1)
            };
            let on = |beside: f64, next: usize, further: usize, turns: [usize; 2]| {
                let inside = closed || further < n - 1;
                let [Some((first, _)), Some((second, _))] = turns.map(|at| turn(at).filter(|_| inside)) else { return beside };
                let [a, b, c] = [i, next, further].map(length);
                let curved = [2.0 * first / (a + b), 2.0 * second / (b + c)];
                let by = 1.0 - (curved[1] / curved[0] - 1.0) * (2.0 * a + b) / (a + 2.0 * b + c);
                if first == 0.0 { beside } else { beside * by.clamp(0.5, 1.5) }
            };
            let [from, to] = match ends {
                [Some(from), Some(to)] => [from, to],
                [None, Some(to)] => [on(to, (i + 1) % n, (i + 2) % n, [i + 1, i + 2]), to],
                [Some(from), None] => [from, on(from, (i + n - 1) % n, (i + n - 2) % n, [i, i + n - 1])],
                [None, None] => continue,
            };
            let (len, bend) = (d.0.hypot(d.1), from.abs().max(to.abs()));
            let off = (len * bend / 4.0 + self.half * bend * bend / 2.0) * self.scale;
            let pieces = (off / DISC_FLAT).sqrt().ceil().min(most) as usize;
            let handle = |turned: f64| {
                let (sin, cos) = turned.sin_cos();
                let by = 2.0 / (3.0 * (1.0 + cos));
                ((d.0 * cos - d.1 * sin) * by, (d.0 * sin + d.1 * cos) * by)
            };
            let (h1, h2) = (handle(-from), handle(to));
            // (…and one right at an end of the curve, which the line goes the way of there)
            let first = ends[0].is_none().then_some(AT_END);
            let last = ends[1].is_none().then_some(1.0 - AT_END);
            let between = (1..pieces).map(|k| k as f64 / pieces as f64);
            out.extend(first.into_iter().chain(between).chain(last).filter(|_| pieces > 1).map(|t| {
                let (u, b) = (1.0 - t, 3.0 * t * (1.0 - t));
                let (c1, c2, whole) = (b * u, b * t, b * t + t * t * t);
                let at = (start.at.0 + c1 * h1.0 + whole * d.0 - c2 * h2.0, start.at.1 + c1 * h1.1 + whole * d.1 - c2 * h2.1);
                Vertex { at, in_curve: true, along: start.along + t * len }
            }));
        }
        if !closed {
            out.push(pts[n - 1]);
        }
        *pts = out;
    }

    fn polyline(&self, rings: &mut Covered, pts: &[Vertex], closed: bool) {
        let n = pts.len();
        let count = if closed { n } else { n - 1 };
        let mut segs = Vec::new();
        for i in 0..count {
            let (Vertex { at: p1, .. }, Vertex { at: p2, in_curve: curves_on, .. }) = (pts[i], pts[(i + 1) % n]);
            let (dx, dy) = (p2.0 - p1.0, p2.1 - p1.1);
            let len = dx.hypot(dy);
            // (…a repeated point is no segment)
            if len == 0.0 {
                continue;
            }
            let (ux, uy) = (dx / len, dy / len);
            let (nx, ny) = (-uy * self.half, ux * self.half);
            segs.push(Seg { p1, p2, ux, uy, nx, ny, len, curves_on });
        }
        if segs.is_empty() {
            return;
        }
        let joins = if closed { segs.len() } else { segs.len() - 1 };
        let after = |i: usize| (i < joins).then(|| self.curve_turn(&segs[i], &segs[(i + 1) % segs.len()])).flatten();
        let mut before = if closed { after(joins - 1) } else { None };
        for (i, seg) in segs.iter().enumerate() {
            let turn = after(i);
            self.thicken(rings, seg, [before, turn]);
            if i < joins {
                self.join(rings, seg, &segs[(i + 1) % segs.len()], turn.is_some());
            }
            before = turn;
        }
        if !closed {
            self.cap(rings, &segs[0], true);
            self.cap(rings, &segs[segs.len() - 1], false);
        }
    }

    fn curve_turn(&self, a: &Seg, b: &Seg) -> Option<CurveTurn> {
        if !a.curves_on {
            return None;
        }
        // (…one that turns back on itself has a corner there all the same)
        const SHARPEST: f64 = 0.8;
        let (cos, sin) = (a.ux * b.ux + a.uy * b.uy, a.ux * b.uy - a.uy * b.ux);
        // (…its half-angle's tangent, by which the offset of a segment goes past that of the next)
        let past = self.half * sin.abs() / (1.0 + cos);
        let curves = cos > SHARPEST && 2.0 * past >= a.len.min(b.len);
        curves.then(|| {
            let (x, y) = (a.nx + b.nx, a.ny + b.ny);
            let to_pen = self.half / x.hypot(y);
            ((x * to_pen, y * to_pen), sin.signum())
        })
    }
    // What the pen covers along `seg`, which starts and ends at a turn of a curve or at none.
    fn thicken(&self, rings: &mut Covered, seg: &Seg, curves: [Option<CurveTurn>; 2]) {
        let ends = [seg.p1, seg.p2];
        if curves == [None; 2] {
            let [[a, d], [b, c]] = ends.map(|p| [1.0, -1.0].map(|side| seg.beside(p, side)));
            rings.push([a, b, c, d].map(|(x, y)| self.tx(x, y)).to_vec());
            return;
        }
        // (…each side its own ring, which the offset of a curve past its centre crosses over itself: two then)
        for side in [1.0, -1.0] {
            let [a, b] = [0, 1].map(|k| match curves[k] {
                Some(((nx, ny), inner)) if inner == side => (ends[k].0 + side * nx, ends[k].1 + side * ny),
                _ => seg.beside(ends[k], side),
            });
            let way = |from: (f64, f64), to: (f64, f64)| (to.0 - from.0, to.1 - from.1);
            let along = way(a, b);
            if along.0 * seg.ux + along.1 * seg.uy >= 0.0 {
                rings.push([ends[0], a, b, ends[1]].map(|(x, y)| self.tx(x, y)).to_vec());
            } else if let Some(at) = line_intersect(ends[0], way(ends[0], a), ends[1], way(ends[1], b)) {
                let [near, past] = [[ends[0], at, ends[1]], [a, at, b]].map(|ring| ring.map(|(x, y)| self.tx(x, y)).to_vec());
                rings.push(near);
                rings.push_crossed(past);
            }
        }
    }

    // The wedge at the vertex between `a` and `b`, on the outer side of the turn — one on a curve no join of the pen's.
    fn join(&self, rings: &mut Covered, a: &Seg, b: &Seg, on_curve: bool) {
        let v = a.p2;
        let cross = a.ux * b.uy - a.uy * b.ux;
        // (…half a circle one way or the other, where the line turns back)
        let turn = cross.atan2(a.ux * b.ux + a.uy * b.uy);
        let s = if turn < 0.0 { 1.0 } else { -1.0 };
        if self.pen.join == Join::Round && !on_curve {
            // (…a sector of the pen's circle)
            let steps = (turn.abs() / (2.0 * PI / self.sides)).ceil() as usize;
            if steps > 0 {
                let arc = (0..=steps).map(|k| {
                    let (sin, cos) = (turn * k as f64 / steps as f64).sin_cos();
                    self.tx(v.0 + s * (a.nx * cos - a.ny * sin), v.1 + s * (a.nx * sin + a.ny * cos))
                });
                rings.push(arc.chain([self.tx(v.0, v.1)]).collect());
            }
            return;
        }
        // (…collinear segments leave no gap)
        if cross.abs() < 1e-9 {
            return;
        }
        let o1 = (v.0 + s * a.nx, v.1 + s * a.ny);
        let o2 = (v.0 + s * b.nx, v.1 + s * b.ny);
        rings.push(vec![self.tx(o1.0, o1.1), self.tx(o2.0, o2.1), self.tx(v.0, v.1)]);
        if self.pen.join == Join::Bevel {
            return;
        }
        let Some(apex) = line_intersect(o1, (a.ux, a.uy), o2, (b.ux, b.uy)) else { return };
        // (…a miter longer than miterLimit × the width stays a bevel)
        if (apex.0 - v.0).hypot(apex.1 - v.1) / self.half > self.pen.miter_limit {
            return;
        }
        rings.push(vec![self.tx(o1.0, o1.1), self.tx(apex.0, apex.1), self.tx(o2.0, o2.1)]);
    }

    // The cap at `seg`'s start (`at_start`) or end.
    fn cap(&self, rings: &mut Covered, seg: &Seg, at_start: bool) {
        let p = if at_start { seg.p1 } else { seg.p2 };
        let sign = if at_start { -1.0 } else { 1.0 };
        let (ux, uy) = (sign * seg.ux * self.half, sign * seg.uy * self.half);
        match self.pen.cap {
            Cap::Butt => {}
            // (…half the pen's circle)
            Cap::Round => {
                let steps = (self.sides / 2.0).ceil();
                let round = (0..=steps as usize).map(|k| {
                    let (sin, cos) = (-sign * PI * k as f64 / steps).sin_cos();
                    self.tx(p.0 + seg.nx * cos - seg.ny * sin, p.1 + seg.nx * sin + seg.ny * cos)
                });
                rings.push(round.collect());
            }
            Cap::Square => {
                let (c1, c2) = ((p.0 + seg.nx, p.1 + seg.ny), (p.0 - seg.nx, p.1 - seg.ny));
                rings.push(vec![self.tx(c1.0, c1.1), self.tx(c1.0 + ux, c1.1 + uy), self.tx(c2.0 + ux, c2.1 + uy), self.tx(c2.0, c2.1)]);
            }
        }
    }
}

// Where the line through `p` along `d1` meets the one through `q` along `d2`; None for (nearly) parallel ones.
fn line_intersect(p: (f64, f64), d1: (f64, f64), q: (f64, f64), d2: (f64, f64)) -> Option<(f64, f64)> {
    let den = d1.0 * d2.1 - d1.1 * d2.0;
    if den.abs() < 1e-9 {
        return None;
    }
    let t = ((q.0 - p.0) * d2.1 - (q.1 - p.1) * d2.0) / den;
    Some((p.0 + d1.0 * t, p.1 + d1.1 * t))
}

// The rings of the line through `points` — back to the first, where it is `closed` — `width` wide, in the dashes and gaps of
// `dash`, solid for none: a border's or a text decoration's (paint.rs).
pub(crate) fn line_rings(points: &[(f64, f64)], closed: bool, width: f64, dash: Vec<f64>) -> Vec<Ring> {
    let line = Path { ctm: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], baked: false, subs: vec![Subpath::of_lines(closed, points.to_vec())] };
    line.stroke_rings(&Pen { width, cap: Cap::Butt, join: Join::Miter, miter_limit: 10.0, dash, dash_offset: 0.0 })
}

// A glyph's outline `rings` emboldened by a `width` line (text.rs's synthesized bold): turned, where they wind the other
// way, to wind as a stroke's rings do — by its outer contours, which outweigh its holes — and its stroke's rings added,
// mitered as Skia's default paint miters, so their nonzero fill is the union of the glyph and its stroke.
pub(crate) fn embolden(rings: &mut Vec<Ring>, width: f64) {
    if rings.iter().map(|r| signed_area(r)).sum::<f64>() < 0.0 {
        for ring in rings.iter_mut() {
            ring.reverse();
        }
    }
    let stroke = stroked(rings, &Pen::lettering(width));
    rings.extend(stroke);
}
// …and the rings of its stroke with `pen` alone.
pub(crate) fn stroked(rings: &[Ring], pen: &Pen) -> Vec<Ring> {
    let outline = Path { ctm: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], baked: false, subs: rings.iter().map(|r| Subpath::of_lines(true, r.clone())).collect() };
    outline.stroke_rings(pen)
}

// Twice a ring's signed area: its sign is its winding.
fn signed_area(ring: &[(f64, f64)]) -> f64 {
    let n = ring.len();
    (0..n).map(|i| ring[i].0 * ring[(i + 1) % n].1 - ring[(i + 1) % n].0 * ring[i].1).sum()
}

const MAX_DASHES: f64 = 1_000_000.0;

// A polyline of `length` cut into the "on" pieces of a dash pattern (`dashes`, on / off lengths, shifted by `offset`), for a pen of `half` its
// width, each with whether it is closed. A closed polyline includes its closing edge, and a dash across its start is one piece (a
// join there, not two caps) — the whole loop, closed, where it is one "on" run. An "on" run of no length is a piece just long enough
// to have the direction of the line there, which its caps alone show: Chrome 159 and Firefox 162.
fn dash_polyline(pts: &[Vertex], length: f64, closed: bool, dashes: &[f64], offset: f64, half: f64) -> Vec<(Vec<Vertex>, bool)> {
    let pattern: f64 = dashes.iter().sum();
    let mut verts = pts.to_vec();
    if closed {
        verts.push(Vertex { along: length, ..pts[0] });
    }
    let tiny = half * 1e-9;
    // (…and a pattern so fine the path would break into more than a million dashes is stroked whole, as Skia
    // refuses one too — rather than grow the pieces until the process runs out of memory)
    if pattern <= tiny * dashes.len() as f64 || !(length / pattern * dashes.len() as f64 <= MAX_DASHES) {
        return vec![(verts, closed)];
    }
    let mut phase = offset % pattern;
    if phase < 0.0 {
        phase += pattern;
    }
    let mut di = 0;
    while phase > tiny && phase >= dashes[di] - tiny {
        phase = (phase - dashes[di]).max(0.0);
        di = (di + 1) % dashes.len();
    }
    let (mut on, mut remain) = (di % 2 == 0, dashes[di] - phase);
    // (…a dot at the start is no dash to go on with from the end)
    let start_on = on && remain > tiny;
    let mut pieces: Vec<(Vec<Vertex>, bool)> = Vec::new();
    let mut cur: Option<Vec<Vertex>> = on.then(|| vec![verts[0]]);
    for s in 0..verts.len() - 1 {
        let (Vertex { at: (ax, ay), along: from, .. }, Vertex { at: (bx, by), in_curve, along: to }) = (verts[s], verts[s + 1]);
        let len = to - from;
        if len <= 0.0 {
            continue;
        }
        let (ux, uy) = ((bx - ax) / len, (by - ay) / len);
        let mut t = 0.0;
        loop {
            let ends = len - t <= tiny;
            while remain <= tiny {
                let p = Vertex { at: (ax + ux * t, ay + uy * t), in_curve: in_curve && ends, along: from + t };
                if let Some(mut c) = cur.take() {
                    // (…none at the very end of the line)
                    if c.len() == 1 && !(ends && to >= length) {
                        let dot = (half * 1e-6).max(ax.abs().max(ay.abs()) * 1e-12);
                        c.push(Vertex { at: (p.at.0 + ux * dot, p.at.1 + uy * dot), in_curve: false, along: p.along + dot });
                    }
                    if c.len() >= 2 {
                        pieces.push((c, false));
                    }
                }
                di = (di + 1) % dashes.len();
                on = !on;
                remain = dashes[di];
                cur = on.then(|| vec![p]);
            }
            if ends {
                break;
            }
            let step = remain.min(len - t);
            t += step;
            remain -= step;
            if let Some(c) = cur.as_mut() {
                c.push(Vertex { at: (ax + ux * t, ay + uy * t), in_curve: in_curve && len - t <= tiny, along: from + t });
            }
        }
    }
    // A run "on" at the last vertex ends at the seam; where the pattern is also "on" leaving it, the two are one.
    let seam_end = on && cur.as_ref().is_some_and(|c| c.len() >= 2);
    if seam_end {
        pieces.push((cur.take().unwrap(), false));
    }
    if closed && start_on && seam_end {
        if pieces.len() > 1 {
            let (mut tail, _) = pieces.pop().unwrap();
            tail.pop();
            tail.extend(pieces[0].0.drain(..));
            pieces[0].0 = tail;
        } else {
            pieces[0].1 = true;
        }
    }
    pieces
}

// Whether (x, y) is inside the rings — by a horizontal ray's crossings, even-odd or nonzero — or on the edge of one
// that encloses any area (a point on a path's boundary is inside it; a bare line or a repeated point encloses none).
pub(crate) fn contains(rings: &[Ring], x: f64, y: f64, even_odd: bool) -> bool {
    let (mut wind, mut crossings) = (0, 0);
    for ring in rings {
        let n = ring.len();
        for i in 0..n {
            let (p1, p2) = (ring[i], ring[(i + 1) % n]);
            if ((p1.1 <= y && p2.1 > y) || (p2.1 <= y && p1.1 > y)) && p1.0 + (y - p1.1) / (p2.1 - p1.1) * (p2.0 - p1.0) > x {
                crossings += 1;
                wind += if p2.1 > p1.1 { 1 } else { -1 };
            }
        }
    }
    let inside = if even_odd { crossings % 2 == 1 } else { wind != 0 };
    inside
        || rings.iter().filter(|ring| signed_area(ring) != 0.0).any(|ring| {
            let n = ring.len();
            (0..n).any(|i| dist_to_segment(x, y, ring[i], ring[(i + 1) % n]) <= 1e-6)
        })
}
fn dist_to_segment(px: f64, py: f64, p1: (f64, f64), p2: (f64, f64)) -> f64 {
    let (vx, vy) = (p2.0 - p1.0, p2.1 - p1.1);
    let len2 = vx * vx + vy * vy;
    let t = if len2 != 0.0 { (((px - p1.0) * vx + (py - p1.1) * vy) / len2).clamp(0.0, 1.0) } else { 0.0 };
    (px - (p1.0 + t * vx)).hypot(py - (p1.1 + t * vy))
}

// ── the ops ──
pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "canvasPath", canvas_path);
    crate::dom::register(scope, ns, "canvasPathRoundRect", canvas_path_round_rect);
    crate::dom::register(scope, ns, "canvasPathAdd", canvas_path_add);
    crate::dom::register(scope, ns, "canvasPathSvg", canvas_path_svg);
    crate::dom::register(scope, ns, "canvasPathEmpty", canvas_path_empty);
    crate::dom::register(scope, ns, "canvasHit", canvas_hit);
}

fn numbers<const N: usize>(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, from: i32) -> [f64; N] {
    std::array::from_fn(|k| args.get(from + k as i32).number_value(scope).unwrap_or(f64::NAN))
}
// A matrix argument — an array of its six numbers — or None for anything else.
fn matrix_arg(scope: &mut v8::PinScope<'_, '_>, val: v8::Local<'_, v8::Value>) -> Option<Matrix> {
    let arr = v8::Local::<v8::Array>::try_from(val).ok()?;
    let mut m = [0.0; 6];
    for (k, v) in m.iter_mut().enumerate() {
        *v = arr.get_index(scope, k as u32)?.number_value(scope)?;
    }
    Some(m)
}
// The f64s of a path array, to write in place: ours (`f64_array`'s, aligned, offset 0) or nothing.
fn path_mut<'a>(val: v8::Local<'a, v8::Value>) -> &'a mut [f64] {
    let Ok(arr) = v8::Local::<v8::Float64Array>::try_from(val) else { return &mut [] };
    let (ptr, n) = (arr.data() as *mut f64, arr.length());
    if n == 0 || ptr.is_null() || (ptr as usize) % std::mem::align_of::<f64>() != 0 {
        return &mut [];
    }
    // SAFETY: the view's own `n` aligned f64s, valid for the op (no JS runs and nothing allocates on the V8 heap while it
    // holds them), borrowed by nothing else (an op that reads a second array copies it first).
    unsafe { std::slice::from_raw_parts_mut(ptr, n) }
}
// Hand back what a builder wrote: the bigger array it needed, or nothing where it wrote in place.
fn finish(scope: &mut v8::PinScope<'_, '_>, b: Builder<'_>, rv: &mut v8::ReturnValue<'_, v8::Value>) {
    if let Some(grown) = b.finish() {
        rv.set(crate::dom::f64_array(scope, &grown).into());
    }
}

// __dom.canvasPath(path, op, state, …args) -> a building op on the path array (`Builder::op`; the ops are its `OP_`
// constants, in the order of the CanvasPath mixin's methods, then a reset), each point baked through the CTM of the
// context's `state` (canvas_state.rs) where it is a context's current default path — null for a Path2D's: nothing where
// it wrote in place, the array that replaces it where it outgrew it (or was none), or a refusal `[exception, message]` —
// "RangeError", or the DOMException's name. Every number is one already (the page side converts them as WebIDL does),
// read as such: an op is made a point at a time, and a ToNumber for each costs more than the op.
fn canvas_path(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let num = |k: i32| v8::Local::<v8::Number>::try_from(args.get(k)).map_or(f64::NAN, |n| n.value());
    let op = num(1) as i32;
    let ctm = crate::canvas_state::handle_of(scope, args.get(2)).map(|h| unsafe { h.as_ref() }.state().m);
    // (…the op's own arguments, missing ones NaN)
    let n = arity(op);
    let mut fixed = [f64::NAN; 8];
    fixed[..n].iter_mut().enumerate().for_each(|(k, v)| *v = num(3 + k as i32));
    let mut b = Builder::new(path_mut(args.get(0)), ctm);
    let built = b.op(op, &fixed[..n]);
    answer(scope, b, built, &mut rv);
}
// Hand back what an op did: as `finish`, or its refusal.
fn answer(scope: &mut v8::PinScope<'_, '_>, b: Builder<'_>, built: Result<(), Refusal>, rv: &mut v8::ReturnValue<'_, v8::Value>) {
    match built {
        Ok(()) => finish(scope, b, rv),
        Err(refusal) => {
            let (name, message) = match refusal {
                Refusal::Range(m) => ("RangeError", m),
                Refusal::IndexSize(m) => ("IndexSizeError", m),
            };
            let parts = [name, message].map(|s| v8::String::new(scope, s).expect("a short string").into());
            rv.set(v8::Array::new_with_elements(scope, &parts).into());
        }
    }
}

// __dom.canvasPathRoundRect(path, state, x, y, w, h, count, rx0, ry0, … rx3, ry3) -> `roundRect()`, returning as `canvasPath`:
// how many radii were given, the first four of them, each its x and y (more than four are refused for their number alone).
fn canvas_path_round_rect(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let ctm = crate::canvas_state::handle_of(scope, args.get(1)).map(|h| unsafe { h.as_ref() }.state().m);
    let rect: [f64; 4] = std::array::from_fn(|k| v8::Local::<v8::Number>::try_from(args.get(k as i32 + 2)).map_or(f64::NAN, |n| n.value()));
    let count = args.get(6).uint32_value(scope).unwrap_or(0) as usize;
    let mut a: Vec<f64> = rect.to_vec();
    a.extend((0..count.min(4) * 2).map(|k| v8::Local::<v8::Number>::try_from(args.get(k as i32 + 7)).map_or(f64::NAN, |n| n.value())));
    a.resize(4 + count * 2, 0.0);
    let mut b = Builder::new(path_mut(args.get(0)), ctm);
    let built = b.op(OP_ROUND_RECT, &a);
    answer(scope, b, built, &mut rv);
}

// __dom.canvasPathAdd(path, other, m) -> Path2D's addPath: `other`'s subpaths appended, through the matrix `m` where it
// is one (a non-finite one adds nothing); returns as `canvasPath`.
fn canvas_path_add(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let m = matrix_arg(scope, args.get(2));
    if m.is_some_and(|m| !m.iter().all(|v| v.is_finite())) {
        return;
    }
    // (…copied first: a path added to itself is the same array)
    let src = crate::dom::f64_arg(args.get(1)).to_vec();
    let mut b = Builder::new(path_mut(args.get(0)), None);
    b.add(&src, m);
    finish(scope, b, &mut rv);
}

// __dom.canvasPathSvg(path, d) -> the path SVG path data `d` builds, added to `path` (Path2D's constructor); returns as
// `canvasPath`.
fn canvas_path_svg(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let d = args.get(1).to_rust_string_lossy(scope);
    let mut b = Builder::new(path_mut(args.get(0)), None);
    b.svg(&d);
    finish(scope, b, &mut rv);
}

// What a drawing op makes of a path (`Path::rings`): its fill, by the nonzero or the even-odd rule; its stroke, with the
// context's pen; or a focus ring's.
pub(crate) const FILL_NONZERO: u32 = 0;
pub(crate) const FILL_EVEN_ODD: u32 = 1;
pub(crate) const STROKE: u32 = 2;
pub(crate) const FOCUS_RING: u32 = 3;

// Whether a path array has no subpaths.
pub(crate) fn path_empty(path: &[f64]) -> bool {
    used(path) <= HEAD
}
// __dom.canvasPathEmpty(path) -> whether a path array has no subpaths.
fn canvas_path_empty(_scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(path_empty(&crate::dom::f64_arg(args.get(0))));
}

// __dom.canvasHit(state, how, path, baked, x, y) -> whether the point (canvas coordinates) is in what a path array makes
// under the CTM of the context's `state`, as `how` says: its fill (isPointInPath), its stroke (isPointInStroke) — `baked`
// where its points are device space already (the context's current default path). Nothing is under a singular CTM, which
// collapses every shape to a line.
fn canvas_hit(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = crate::canvas_state::handle(scope, args.get(0)) else { return rv.set_bool(false) };
    let how = args.get(1).uint32_value(scope).unwrap_or(FILL_NONZERO);
    let baked = args.get(3).boolean_value(scope);
    let [x, y] = numbers(scope, &args, 4);
    let s = h.state();
    let hit = x.is_finite() && y.is_finite() && Path::of(&crate::dom::f64_arg(args.get(2)), s.m, baked).is_some_and(|path| {
        let (rings, even_odd) = path.rings(how, &s);
        !path.singular() && contains(&rings, x, y, even_odd)
    });
    rv.set_bool(hit);
}

#[cfg(test)]
mod tests {
    use super::*;

    // A path array after `ops`, each `(op, args)` made on it in turn from an empty one, through `ctm` where given.
    fn built(ctm: Option<Matrix>, ops: &[(i32, &[f64])]) -> Vec<f64> {
        let mut buf: Vec<f64> = Vec::new();
        for &(op, a) in std::iter::once(&(10, &[][..])).chain(ops) {
            let mut a = a.to_vec();
            a.resize(a.len().max(if op == OP_ROUND_RECT { 4 } else { 8 }), f64::NAN);
            let mut b = Builder::new(&mut buf, ctm);
            assert!(b.op(op, &a).is_ok());
            if let Some(grown) = b.finish() {
                buf = grown;
            }
        }
        buf.truncate(used(&buf));
        buf
    }

    #[test]
    fn trusts_nothing_in_the_array_it_is_handed() {
        // (…the page can hand over any array: a current subpath past the length in use, or at its very end, is none)
        for cur in [100.0, 7.0, 6.0, 1e300, f64::NAN, -1.0] {
            let mut buf = vec![9.0, 0.0, 0.0, cur, 0.0, 0.0, 0.0, 0.0, 0.0];
            let mut b = Builder::new(&mut buf, None);
            assert!(b.op(OP_LINE_TO, &[1.0, 1.0]).is_ok() && b.op(OP_CLOSE, &[]).is_ok());
            b.finish();
        }
    }

    #[test]
    fn builds_a_path_in_place_and_grows_it() {
        let lines: Vec<(i32, &[f64])> = std::iter::repeat_n((OP_LINE_TO, &[1.0, 2.0][..]), 100).collect();
        let path = built(None, &lines);
        assert_eq!(&path[..HEAD + 5], &[306.0, 1.0, 2.0, 4.0, 0.0, 100.0, 1.0, 2.0, 0.0]);
    }

    #[test]
    fn closes_a_subpath_at_its_stored_start() {
        // (…a translated CTM baked into the points; the subpath after the close starts at the first point as stored,
        // and the current point is that one in user space)
        let path = built(Some([1.0, 0.0, 0.0, 1.0, 10.0, 0.0]), &[(OP_MOVE_TO, &[1.0, 1.0]), (OP_LINE_TO, &[2.0, 1.0]), (OP_CLOSE, &[])]);
        assert_eq!(path, vec![17.0, 1.0, 1.0, 12.0, 1.0, 2.0, 11.0, 1.0, 0.0, 12.0, 1.0, 0.0, 0.0, 1.0, 11.0, 1.0, 0.0]);
    }

    #[test]
    fn a_flipped_round_rect_winds_the_other_way() {
        let area = |path: &[f64]| signed_area(&path[HEAD + 2..].chunks_exact(POINT).take(path[HEAD + 1] as usize).map(|p| (p[0], p[1])).collect::<Vec<_>>());
        let plain = built(None, &[(OP_ROUND_RECT, &[0.0, 0.0, 10.0, 10.0, 2.0, 2.0])]);
        let flipped = built(None, &[(OP_ROUND_RECT, &[10.0, 0.0, -10.0, 10.0, 2.0, 2.0])]);
        assert!(area(&plain) * area(&flipped) < 0.0);
        let mut b = Builder::new(&mut [], None);
        assert!(matches!(b.round_rect([0.0, 0.0, 1.0, 1.0], &[(f64::NAN, 0.0), (-1.0, 0.0)]), Ok(())));
        assert!(matches!(b.round_rect([0.0, 0.0, 1.0, 1.0], &[(-1.0, 0.0), (f64::NAN, 0.0)]), Err(Refusal::Range(_))));
    }

    #[test]
    fn an_added_path_is_continued_from_its_last_point() {
        let src = built(None, &[(OP_MOVE_TO, &[50.0, 50.0]), (OP_LINE_TO, &[60.0, 50.0])]);
        let mut dst = built(None, &[(OP_MOVE_TO, &[10.0, 10.0])]);
        let mut b = Builder::new(&mut dst, None);
        b.add(&src, Some([1.0, 0.0, 0.0, 1.0, 0.0, 5.0]));
        b.line_to(60.0, 70.0);
        let grown = b.finish().expect("a bigger array");
        assert_eq!(&grown[..used(&grown)], &[20.0, 60.0, 70.0, 9.0, 0.0, 1.0, 10.0, 10.0, 0.0, 0.0, 3.0, 50.0, 55.0, 0.0, 60.0, 55.0, 0.0, 60.0, 70.0, 0.0]);
    }

    #[test]
    fn reads_numbers_and_flags() {
        let mut d = PathData { b: b"1.5.5-2e1,3 0150".as_slice(), i: 0, after_number: false };
        let nums: Vec<f64> = std::iter::from_fn(|| d.number()).take(4).collect();
        assert_eq!(nums, vec![1.5, 0.5, -20.0, 3.0]);
        assert_eq!((d.flag(), d.flag(), d.number()), (Some(false), Some(true), Some(50.0)));
        assert_eq!(PathData { b: b"1e400".as_slice(), i: 0, after_number: false }.number(), None);
    }

    #[test]
    fn reads_path_data() {
        assert_eq!(svg_path("M10 10 h5 v5 z"), vec![0.0, 10.0, 10.0, 1.0, 15.0, 10.0, 1.0, 15.0, 15.0, 2.0]);
        assert_eq!(svg_path("M0 0 L1 1 2 2"), vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 2.0, 2.0]);
        assert_eq!(svg_path("M0 0 Q1 1 2 0 T4 0"), vec![0.0, 0.0, 0.0, 6.0, 1.0, 1.0, 2.0, 0.0, 6.0, 3.0, -1.0, 4.0, 0.0]);
        assert_eq!(svg_path("5 5"), Vec::<f64>::new());
        // (…data in error is drawn up to the segment in error: one short of a number, one out of range, a first
        // command that is not a moveto, a flag that is not one character)
        assert_eq!(svg_path("M0 0 L100 0 L50 L1 1"), vec![0.0, 0.0, 0.0, 1.0, 100.0, 0.0]);
        assert_eq!(svg_path("M0 0 L1e400 0"), vec![0.0, 0.0, 0.0]);
        assert_eq!(svg_path("L1 1"), Vec::<f64>::new());
        assert_eq!(svg_path("M0 0 A1 1 0 2 1 5 5"), vec![0.0, 0.0, 0.0]);
        assert_eq!(svg_path("M0 0 Z 5 5"), vec![0.0, 0.0, 0.0, 2.0]);
    }

    fn corner(at: (f64, f64)) -> Vertex {
        Vertex { at, in_curve: false, along: 0.0 }
    }
    fn dashed(pts: &[Vertex], closed: bool, dashes: &[f64], offset: f64, half: f64) -> Vec<(Vec<Vertex>, bool)> {
        let mut pts = pts.to_vec();
        let length = lengths(&mut pts, closed);
        dash_polyline(&pts, length, closed, dashes, offset, half)
    }

    #[test]
    fn dashes_a_closed_square_across_its_seam() {
        let sq = [(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0)].map(corner);
        let pieces = dashed(&sq, true, &[3.0, 1.0], 1.0, 1.0);
        // The run that reaches the seam (15..16, up the left side) and the one that leaves it (0..2) are one piece.
        assert_eq!(pieces[0].0.first().map(|v| v.at), Some((0.0, 1.0)));
        assert_eq!(pieces[0].0.last().map(|v| v.at), Some((2.0, 0.0)));
    }

    #[test]
    fn an_on_dash_of_no_length_is_a_dot() {
        let line = [(0.0, 0.0), (10.0, 0.0)].map(corner);
        let pieces = dashed(&line, false, &[0.0, 4.0], 0.0, 1.0);
        let starts: Vec<f64> = pieces.iter().map(|(p, _)| p[0].at.0.round()).collect();
        assert_eq!(starts, [0.0, 4.0, 8.0]);
        assert!(pieces.iter().all(|(p, closed)| p.len() == 2 && p[1].at.0 > p[0].at.0 && !closed));
        // (…none at the end of the line, and one at a corner on the side the line came from)
        let turned = [(0.0, 0.0), (4.0, 0.0), (4.0, 4.0)].map(corner);
        let pieces = dashed(&turned, false, &[0.0, 4.0], 0.0, 1.0);
        assert_eq!(pieces.len(), 2);
        assert!(pieces[1].0.iter().all(|v| v.at.1 == 0.0));
    }

    // A curve that turns by more than half a circle under a pen wider than it is round leaves a hole at its centre, and one that
    // turns by less none.
    #[test]
    fn a_tight_curve_leaves_a_hole() {
        let stroked = |to: f64| {
            let path = Path::of(&built(None, &[(OP_ARC, &[0.0, 0.0, 20.0, 0.0, to, 0.0])]), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], false).unwrap();
            path.stroke_rings(&Pen { width: 60.0, cap: Cap::Butt, join: Join::Miter, miter_limit: 10.0, dash: Vec::new(), dash_offset: 0.0 })
        };
        let (whole, half) = (stroked(TAU), stroked(3.0));
        // (…at no angle a piece of the curve ends at, whose edge is in it: `contains`)
        assert!(!contains(&whole, 1.1, 0.7, false));
        assert!(contains(&whole, 15.0, 0.0, false));
        assert!(contains(&half, 1.1, 0.7, false));
    }

    // The points a pen adds to a curve are on it, a wide pen's more than a thin one's; none to a line with corners alone.
    #[test]
    fn a_curve_is_smoothed_for_its_pen() {
        let arc = |k: i32| (20.0 * (f64::from(k) * PI / 12.0).cos(), 20.0 * (f64::from(k) * PI / 12.0).sin());
        let smoothed = |width: f64, in_curve: bool| {
            let pen = Pen { width, cap: Cap::Butt, join: Join::Miter, miter_limit: 10.0, dash: Vec::new(), dash_offset: 0.0 };
            let mut pts: Vec<Vertex> = (0..=6).map(|k| Vertex { at: arc(k), in_curve: in_curve && k % 6 != 0, along: 0.0 }).collect();
            Stroker::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0], &pen).smooth(&mut pts, false);
            pts
        };
        assert_eq!(smoothed(150.0, false).len(), 7);
        let (thin, wide) = (smoothed(10.0, true), smoothed(150.0, true));
        assert_eq!(smoothed(2.0, true).len(), 7);
        assert!(7 < thin.len() && thin.len() < wide.len());
        assert_eq!((wide[0].at, wide[wide.len() - 1].at), (arc(0), arc(6)));
        assert!(wide.iter().all(|p| (p.at.0.hypot(p.at.1) - 20.0).abs() < 0.01));
    }

    #[test]
    fn finds_a_point_on_a_stroke() {
        let flat = [12.0, 0.0, 0.0, -1.0, 0.0, 2.0, 0.0, 5.0, 0.0, 10.0, 5.0, 0.0];
        let path = Path::of(&flat, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], false).unwrap();
        let pen = Pen { width: 2.0, cap: Cap::Butt, join: Join::Miter, miter_limit: 10.0, dash: Vec::new(), dash_offset: 0.0 };
        let rings = path.stroke_rings(&pen);
        assert!(contains(&rings, 5.0, 5.5, false));
        assert!(!contains(&rings, 5.0, 6.5, false));
        assert!(!contains(&rings, -0.5, 5.0, false));
    }

    // A rectangle's ring is its corners through the CTM, as `rect()` on a user-space path makes them, and a path array
    // holding no subpath is one of none.
    #[test]
    fn a_rectangle_is_its_corners_through_the_ctm() {
        let m = [0.0, 1.0, -1.0, 0.0, 10.0, 0.0];
        let rect = Path::rect(m, [1.0, 2.0, 3.0, 4.0]);
        assert_eq!(rect.fill_rings(), vec![vec![(8.0, 1.0), (8.0, 4.0), (4.0, 4.0), (4.0, 1.0)]]);
        let made = built(None, &[(OP_RECT, &[1.0, 2.0, 3.0, 4.0])]);
        assert_eq!(Path::of(&made, m, false).unwrap().fill_rings(), rect.fill_rings());
        assert!(path_empty(&built(None, &[])));
        assert!(!path_empty(&made));
    }
}

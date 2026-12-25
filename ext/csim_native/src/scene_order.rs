// The order the planes of a 3D RENDERING CONTEXT are painted in (css-transforms-2 §5.1): "in back-to-front order, by the
// z-order of the elements" once their transforms have placed them, and in the painting order among those that lie in one
// plane, or nowhere over each other. (Two that cross are not split where they do: the one nearer in the middle of what they
// share of the picture is over the other — or, asked of one point of it, the one nearer there.)

use crate::geometry::{inverse_homography, project, M4};

// A plane as the viewer sees it: the map of its box into the context's space, and the box's corners there, in order round it —
// None where one is behind the viewer.
#[derive(Clone)]
pub(crate) struct Plane {
    map: M4,
    back: Option<M4>,
    corners: Option<[[f64; 2]; 4]>,
    // …and what they reach from and to, across and down.
    reach: [[f64; 2]; 2],
}
impl Plane {
    pub(crate) fn new(map: M4, [x, y, w, h]: [f64; 4]) -> Plane {
        let corner = |cx: f64, cy: f64| if map[3] * cx + map[7] * cy + map[15] > 0.0 { project(&map, cx, cy) } else { None };
        let corners = (|| Some([corner(x, y)?, corner(x + w, y)?, corner(x + w, y + h)?, corner(x, y + h)?]))();
        let reach = [0, 1].map(|k| corners.iter().flatten().fold([f64::INFINITY, f64::NEG_INFINITY], |[lo, hi], p| [lo.min(p[k]), hi.max(p[k])]));
        Plane { map, back: inverse_homography(&map), corners, reach }
    }
    // Whether it is in the plane of the picture.
    fn level(&self) -> bool {
        [2, 6, 14].iter().all(|&k| self.map[k] == 0.0)
    }
    // How near the viewer the whole of it is, where that is as near everywhere.
    fn even_depth(&self) -> Option<f64> {
        ([2, 3, 6, 7].iter().all(|&k| self.map[k] == 0.0) && self.map[15] > 0.0).then(|| self.map[14] / self.map[15])
    }
    // How near the viewer it is at a point of the picture.
    fn depth(&self, [px, py]: [f64; 2]) -> Option<f64> {
        let ([x, y], m) = (project(self.back.as_ref()?, px, py)?, &self.map);
        let w = m[3] * x + m[7] * y + m[15];
        (w > 0.0).then(|| (m[2] * x + m[6] * y + m[14]) / w)
    }
}

// The planes given in the painting order, from the back at the point `p` of the picture: which is painted first, second and so
// on, one that is not there at all before the others.
pub(crate) fn seen_through(planes: &[Plane], p: [f64; 2]) -> Vec<usize> {
    if planes.iter().all(Plane::level) {
        return (0..planes.len()).collect();
    }
    by_depth(planes.iter().map(|plane| plane.depth(p).unwrap_or(f64::NEG_INFINITY)))
}
// …by the depth each has, those at one depth in the painting order.
fn by_depth(depths: impl Iterator<Item = f64>) -> Vec<usize> {
    let mut out: Vec<(f64, usize)> = depths.enumerate().map(|(k, depth)| (depth, k)).collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    for plane in out.chunk_by_mut(|a, b| a.0 == b.0 || b.0 - a.0 <= COPLANAR) {
        plane.sort_by_key(|&(_, k)| k);
    }
    out.into_iter().map(|(_, k)| k).collect()
}
// …and over the whole of the picture.
pub(crate) fn back_to_front(planes: &[Plane]) -> Vec<usize> {
    if planes.iter().all(Plane::level) {
        return (0..planes.len()).collect();
    }
    if let Some(depths) = planes.iter().map(Plane::even_depth).collect::<Option<Vec<f64>>>() {
        return by_depth(depths.into_iter());
    }
    // (…each one's that are over it, and how many are yet to be painted under it)
    let mut over: Vec<Vec<u32>> = vec![Vec::new(); planes.len()];
    let mut under = vec![0; planes.len()];
    for (j, b) in planes.iter().enumerate() {
        for (i, a) in planes[..j].iter().enumerate() {
            let Some((a, b)) = shared(a, b).and_then(|at| a.depth(at).zip(b.depth(at))) else { continue };
            let (below, above) = if a > b + COPLANAR { (j, i) } else { (i, j) };
            over[below].push(above as u32);
            under[above] += 1;
        }
    }
    let mut out = Vec::with_capacity(planes.len());
    let mut left: std::collections::BTreeSet<usize> = (0..planes.len()).collect();
    let mut ready: std::collections::BTreeSet<usize> = left.iter().copied().filter(|&k| under[k] == 0).collect();
    // (…three that each lie over the next painted from the first of them)
    while let Some(k) = ready.pop_first().or_else(|| left.first().copied()) {
        left.remove(&k);
        out.push(k);
        for &above in &over[k] {
            let above = above as usize;
            under[above] -= 1;
            if under[above] == 0 && left.contains(&above) {
                ready.insert(above);
            }
        }
    }
    out
}
// How far apart two planes are taken for one, for what floating-point leaves of a turn and its undoing.
const COPLANAR: f64 = 1e-3;

// The middle of what two planes share of the picture, None where that has no area.
fn shared(a: &Plane, b: &Plane) -> Option<[f64; 2]> {
    if a.reach.iter().zip(&b.reach).any(|([a0, a1], [b0, b1])| a1 <= b0 || b1 <= a0) {
        return None;
    }
    let (a, b) = (a.corners?, b.corners?);
    let side = |[ax, ay]: [f64; 2], [bx, by]: [f64; 2], [px, py]: [f64; 2]| (bx - ax) * (py - ay) - (by - ay) * (px - ax);
    let turn = side(b[0], b[1], b[2]) + side(b[2], b[3], b[0]);
    // (…`a` cut along each side of `b` in turn: Sutherland and Hodgman's)
    let mut out = a.to_vec();
    for k in 0..4 {
        let (from, to) = (b[k], b[(k + 1) % 4]);
        let inside = |p: [f64; 2]| side(from, to, p) * turn.signum();
        let points = std::mem::take(&mut out);
        for (i, &p) in points.iter().enumerate() {
            let q = points[(i + 1) % points.len()];
            let (dp, dq) = (inside(p), inside(q));
            if dp >= 0.0 {
                out.push(p);
            }
            if (dp > 0.0 && dq < 0.0) || (dp < 0.0 && dq > 0.0) {
                let t = dp / (dp - dq);
                out.push([p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]);
            }
        }
    }
    let area: f64 = (0..out.len()).map(|i| { let (p, q) = (out[i], out[(i + 1) % out.len()]); p[0] * q[1] - q[0] * p[1] }).sum();
    if area.abs() < 1e-6 {
        return None;
    }
    let n = out.len() as f64;
    Some([out.iter().map(|p| p[0]).sum::<f64>() / n, out.iter().map(|p| p[1]).sum::<f64>() / n])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f64, z: f64) -> Plane {
        Plane::new([1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, x, 0.0, z, 1.0], [0.0, 0.0, 100.0, 100.0])
    }

    // …z = x - 50, `x` to the right
    fn tilted(x: f64) -> Plane {
        Plane::new([1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, x, 0.0, -50.0, 1.0], [0.0, 0.0, 100.0, 100.0])
    }

    #[test]
    fn the_nearer_plane_is_painted_last() {
        assert_eq!(back_to_front(&[at(0.0, 10.0), at(0.0, -10.0), at(0.0, 0.0)]), [1, 2, 0]);
    }
    #[test]
    fn planes_in_one_plane_or_apart_keep_the_painting_order() {
        assert_eq!(back_to_front(&[at(0.0, 5.0), at(0.0, 5.0), tilted(200.0)]), [0, 1, 2]);
    }
    #[test]
    fn a_plane_goes_over_the_one_it_is_nearer_than_through_a_third() {
        assert_eq!(back_to_front(&[at(0.0, 3.0), at(90.0, 2.0), at(180.0, 1.0)]), [2, 1, 0]);
    }
    #[test]
    fn of_two_planes_that_cross_the_nearer_at_the_point_is_over_the_other() {
        // (…z = 50 - x and z = x - 50)
        let slope = |k: f64| Plane::new([1.0, 0.0, k, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, -50.0 * k, 1.0], [0.0, 0.0, 100.0, 100.0]);
        assert_eq!(seen_through(&[slope(-1.0), slope(1.0)], [10.0, 50.0]), [1, 0]);
        assert_eq!(seen_through(&[slope(-1.0), slope(1.0)], [90.0, 50.0]), [0, 1]);
    }
}

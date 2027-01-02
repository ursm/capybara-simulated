// Image maps (HTML §4.8.14): the `<map>` an `<img>` is of, and the `<area>` of it a pointer over the image is on. What
// the page itself asks of the point — `elementFromPoint` — is the image (Chrome and Firefox).

use crate::dom::{NodeData, NodeId, RealmArena};
use crate::focus::descendants;

// The `<map>` the element at `img` is associated with: HTML's "rules for parsing a hash-name reference" of its `usemap`,
// the first of its tree by that `name` or `id`. Only an `<img>` has one (the spec's and Chrome's: an `<input
// type=image>` in Firefox as well).
pub(crate) fn map_of(arena: &RealmArena, img: NodeId) -> Option<NodeId> {
    let (_, name) = arena.get(img).filter(|n| n.is_html_named("img"))?.plain_attr("usemap")?.split_once('#')?;
    let named = |n: &NodeData| n.is_html_named("map") && ["name", "id"].iter().any(|attr| n.plain_attr(attr) == Some(name));
    if name.is_empty() {
        return None;
    }
    descendants(arena, arena.root_of(img)).into_iter().find(|&id| arena.get(id).is_some_and(named))
}

// What a pointer at the viewport point over the element `hit` is on: the topmost shape there of the image map it shows — the
// first in tree order, whether it is a link or not, one of the `default` state too (the spec's and Firefox's: Chrome has such
// a one under the others) — or `hit` itself.
pub(crate) fn pointed(arena: &RealmArena, hit: NodeId, x: f64, y: f64) -> NodeId {
    area_at(arena, hit, x, y).unwrap_or(hit)
}
fn area_at(arena: &RealmArena, img: NodeId, x: f64, y: f64) -> Option<NodeId> {
    let map = map_of(arena, img)?;
    let [.., w, h] = crate::geometry::frame_viewport(arena, img)?;
    // (…from the corner of the image, not of its box: Firefox, and HTML's "relative to the displayed image")
    let [x, y] = crate::geometry::from_frame_origin(arena, img, x, y)?;
    let zoom = crate::geometry::zoom_of(arena, img);
    if x < 0.0 || y < 0.0 || x * zoom >= w || y * zoom >= h {
        return None;
    }
    descendants(arena, map).into_iter().find(|&id| arena.get(id).is_some_and(|n| n.is_html_named("area") && Shape::of(n).holds(x, y)))
}

// An `<area>`'s shape, in CSS pixels from the corner of its image.
#[derive(Debug, PartialEq)]
enum Shape {
    Empty,
    Everywhere,
    Circle([f64; 3]),
    Polygon(Vec<[f64; 2]>),
    // (…its left, top, right and bottom)
    Rectangle([f64; 4]),
}
impl Shape {
    fn of(area: &NodeData) -> Shape {
        let coords = float_list(area.plain_attr("coords").unwrap_or_default());
        match (area.plain_attr("shape").unwrap_or_default().to_ascii_lowercase().as_str(), &coords[..]) {
            ("default", _) => Shape::Everywhere,
            ("circle" | "circ", &[x, y, r, ..]) if r > 0.0 => Shape::Circle([x, y, r]),
            ("circle" | "circ", _) => Shape::Empty,
            ("poly" | "polygon", points) if points.len() >= 6 => Shape::Polygon(points.chunks_exact(2).map(|p| [p[0], p[1]]).collect()),
            ("poly" | "polygon", _) => Shape::Empty,
            (_, &[left, top, right, bottom, ..]) => Shape::Rectangle([left.min(right), top.min(bottom), left.max(right), top.max(bottom)]),
            _ => Shape::Empty,
        }
    }
    // (…its edge is in it: Chrome and Firefox)
    fn holds(&self, x: f64, y: f64) -> bool {
        match self {
            Shape::Empty => false,
            Shape::Everywhere => true,
            &Shape::Circle([cx, cy, r]) => (x - cx).hypot(y - cy) <= r,
            &Shape::Rectangle([left, top, right, bottom]) => x >= left && x <= right && y >= top && y <= bottom,
            // (…by the even-odd rule)
            Shape::Polygon(points) => {
                let ends = points.iter().skip(1).chain(points.first());
                points.iter().zip(ends).filter(|&(&[ax, ay], &[bx, by])| (ay > y) != (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax).count() % 2 == 1
            }
        }
    }
}

// HTML "rules for parsing a list of floating-point numbers": what is between its separators, each from where a number of it
// could start, 0 for one that is none.
fn float_list(text: &str) -> Vec<f64> {
    text.split(|c: char| matches!(c, '\t' | '\n' | '\x0C' | '\r' | ' ' | ',' | ';'))
        .filter(|item| !item.is_empty())
        .map(|item| item.find(|c: char| c.is_ascii_digit() || c == '.' || c == '-').and_then(|at| crate::reflect::parse_float_value(&item[at..])).unwrap_or(0.0))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_list_of_floats() {
        assert_eq!(float_list(" 0;40 ; 20 60px"), [0.0, 40.0, 20.0, 60.0]);
        assert_eq!(float_list("50%,-1.5,x7,abc,"), [50.0, -1.5, 7.0, 0.0]);
    }
}

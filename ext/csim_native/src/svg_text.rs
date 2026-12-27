// The characters of an SVG text as SVGTextContentElement tells of them (SVG 2 §11.10.3): how many an element renders, how far
// they advance, where each starts and ends, the cell it fills, the angle it is turned by, and the one at a point — a
// `<text>`'s all, an element inside one its own, each numbered by the UTF-16 units it renders, none of them of an element
// not rendered, or in no rendered `<text>`. Those of one grapheme cluster (UAX #29) — a surrogate pair, a base and its
// marks — are drawn as one, each where the cluster is (Chrome and Firefox).

use crate::dom::{register, NodeId, RealmArena};
use crate::svg_geometry::{apply, ctm, invert, is_foreign_object, is_svg, measured, numbers_value, outer_svg, rendered_text, renders_children, style, text_box_in_viewport, text_of, then, union_points, viewport_of, NOT_RENDERED};
use crate::svg_text_layout::{text_layout, Fragment};
use style::computed_values::visibility::T as Visibility;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "svgTextLength", length_op);
    register(scope, ns, "svgTextChar", char_op);
    register(scope, ns, "svgSubstringLength", substring_length_op);
    register(scope, ns, "svgCharAt", char_at_op);
    register(scope, ns, "svgSubstringRange", substring_range_op);
}

// The fragments of `id`'s characters, in logical order.
fn fragments(arena: &RealmArena, id: NodeId) -> impl Iterator<Item = Fragment> {
    let (text, part) = text_of(arena, id).map_or((id, None), |text| (text, Some(id)));
    // (…a `<text>` in a shape, or in another text, none: a resource's has its own)
    let around = std::iter::successors(arena.get(text).and_then(|n| n.parent), |&p| arena.get(p).and_then(|n| n.parent)).map_while(|p| arena.get(p).filter(|n| is_svg(n)));
    let placed = around.into_iter().all(|n| renders_children(n) || is_foreign_object(n) || NOT_RENDERED.contains(&&*n.local_name));
    let laid = viewport_of(arena, id).filter(|_| placed && rendered_text(arena, text)).and_then(|vp| text_layout(arena, text, part, vp));
    laid.into_iter().flatten().filter(|f| f.in_part)
}
// …and the one the character `at` is in, with its place there.
fn fragment_of(arena: &RealmArena, id: NodeId, mut at: usize) -> Option<(Fragment, usize)> {
    fragments(arena, id).find_map(|f| match at.checked_sub(f.chars.len()) {
        Some(rest) => {
            at = rest;
            None
        }
        None => Some((f, at)),
    })
}

// A cluster of a fragment's characters: the units from where it starts to where it ends, and its left and its right edge in
// the fragment's own space.
struct Cluster {
    units: [usize; 2],
    edges: [f64; 2],
}
impl Fragment {
    // The clusters of its characters.
    fn clusters(&self) -> Vec<Cluster> {
        let [letter, word] = self.spacing;
        let len = self.chars.len();
        let (mut at, mut start) = (0, 0.0);
        let clusters = crate::font::with_font(self.face.handle, |m| {
            let next = || {
                let units = (at < len).then(|| [at, crate::layout::cluster_end(&self.chars, at, len, true)])?;
                // (…a fragment of one cluster as wide as that was laid out)
                let whole = units == [0, len];
                let end = if whole { self.advance } else { start + m.measure_run(&self.chars[units[0]..units[1]], self.size, letter, word, 0.0, 0.0, 0.0) };
                let edges = if self.rtl { [self.advance - end, self.advance - start] } else { [start, end] };
                (at, start) = (units[1], end);
                Some(Cluster { units, edges })
            };
            std::iter::from_fn(next).collect()
        });
        clusters.unwrap_or_default()
    }
}

// The number of characters `id` renders, and how far they advance — those off their path not at all.
fn length(arena: &RealmArena, id: NodeId) -> (usize, f64) {
    fragments(arena, id).fold((0, 0.0), |(count, advance), f| (count + f.chars.len(), advance + if f.hidden { 0.0 } else { f.advance }))
}
// A character: where it starts and where it ends on the baseline it is aligned by — read from the right, on the right and on the left — its
// cell's box, `[x, y, w, h]`, and the angle it is turned by.
struct Char {
    start: [f64; 2],
    end: [f64; 2],
    cell: [f64; 4],
    rotate: f64,
}
fn char_of(arena: &RealmArena, id: NodeId, at: usize) -> Option<Char> {
    let (f, at) = fragment_of(arena, id, at)?;
    let [left, right] = f.clusters().into_iter().find(|c| at < c.units[1])?.edges;
    let m = f.map();
    let [near, far] = [left, right].map(|x| apply(&m, x, f.baseline));
    let [x, y, x2, y2] = union_points([[left, -f.asc], [right, -f.asc], [left, f.desc], [right, f.desc]].map(|[x, y]| apply(&m, x, y)).into_iter())?;
    let [start, end] = if f.rtl { [far, near] } else { [near, far] };
    Some(Char { start, end, cell: [x, y, x2 - x, y2 - y], rotate: f.turn() })
}
// The rects in the viewport of what is in a range of a text node's data in an SVG text (CSSOM View §6.1): one for each stretch laid
// out in one go, around its characters there, and for a range of one place the caret's — before the character it is before, or
// after the last (Chrome; Firefox has none for a caret). None for a text node of no SVG text.
pub(crate) fn text_rects(arena: &RealmArena, node: NodeId, from: u32, to: u32) -> Option<Vec<[f64; 4]>> {
    let parent = arena.get(node)?.parent.filter(|&p| arena.get(p).is_some_and(is_svg))?;
    let text = text_of(arena, parent).unwrap_or(parent);
    let rect = |f: &Fragment, [left, right]: [f64; 2]| {
        let m = f.map();
        let corners = [[left, -f.asc], [right, -f.asc], [left, f.desc], [right, f.desc]];
        text_box_in_viewport(arena, text, union_points(corners.map(|[x, y]| apply(&m, x, y)).into_iter())?)
    };
    let mut rects = Vec::new();
    let mut after = None;
    for f in fragments(arena, parent).filter(|f| f.text == node && !f.hidden) {
        let clusters = f.clusters();
        let offset = |c: &Cluster| f.offsets[c.units[0]];
        if from == to {
            // (…the edge a character starts at, and the one it ends at)
            let [start, end] = if f.rtl { [1, 0] } else { [0, 1] };
            if let Some(c) = clusters.iter().find(|c| offset(c) >= from) {
                return Some(rect(&f, [c.edges[start]; 2]).into_iter().collect());
            }
            after = clusters.last().and_then(|c| rect(&f, [c.edges[end]; 2]));
            continue;
        }
        let edges = clusters.iter().filter(|c| (from..to).contains(&offset(c))).map(|c| c.edges);
        rects.extend(edges.reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])]).and_then(|edges| rect(&f, edges)));
    }
    rects.extend(after);
    Some(rects)
}
// The caret position at the viewport point `at` of a hit on `hit` in an SVG: on a text the place in that text, and on an `<svg>`
// itself in the one of its texts nearest the point, or before its content where it has none — by how far the point is off the box
// of each stretch laid out in one go, then across that between two characters, as in any line. None on another
// shape (Chrome, Firefox).
pub(crate) fn place_at(arena: &RealmArena, hit: NodeId, at: [f64; 2]) -> Option<(NodeId, u32)> {
    let n = arena.get(hit).filter(|n| is_svg(n))?;
    // (…what a `<use>` shows is no node of the document: the place before it — Chrome, Firefox)
    if &*n.local_name == "use" {
        return Some((n.parent?, arena.child_index(hit) as u32));
    }
    let svg = &*n.local_name == "svg";
    let texts = if svg { texts_in(arena, outer_svg(arena, hit).unwrap_or(hit)) } else { vec![text_of(arena, hit).or((&*n.local_name == "text").then_some(hit))?] };
    let mut near: Option<(f64, (NodeId, u32))> = None;
    for text in texts {
        let to_viewport = ctm(arena, text, true);
        for f in fragments(arena, text).filter(|f| !f.hidden && style(arena, f.owner).is_some_and(|s| s.get_inherited_box().visibility == Visibility::Visible)) {
            let m = then(&to_viewport, &f.map());
            let Some([x, y]) = invert(&m).map(|m| apply(&m, at[0], at[1])) else { continue };
            let clusters = f.clusters();
            let (Some(first), Some(last)) = (clusters.first(), clusters.last()) else { continue };
            let [left, right] = [first.edges[0].min(last.edges[0]), first.edges[1].max(last.edges[1])];
            let [nx, ny] = apply(&m, x.clamp(left, right), y.clamp(-f.asc, f.desc.max(-f.asc)));
            let off = (nx - at[0]).hypot(ny - at[1]);
            if near.as_ref().is_some_and(|&(d, _)| off >= d) {
                continue;
            }
            // (…before the first character whose middle the point is not past)
            let past = |c: &&Cluster| {
                let middle = (c.edges[0] + c.edges[1]) / 2.0;
                if f.rtl { middle <= x } else { x <= middle }
            };
            let offset = clusters.iter().find(past).map_or_else(|| f.offsets[last.units[1] - 1] + 1, |c| f.offsets[c.units[0]]);
            near = Some((off, (f.text, offset)));
        }
    }
    near.map(|(_, place)| place).or(svg.then_some((hit, 0)))
}
// The `<text>`s drawn in the `<svg>` `root`, in document order.
fn texts_in(arena: &RealmArena, root: NodeId) -> Vec<NodeId> {
    let mut texts = Vec::new();
    let mut within = vec![root];
    while let Some(id) = within.pop() {
        let Some(n) = arena.get(id).filter(|n| is_svg(n)) else { continue };
        if &*n.local_name == "text" {
            texts.push(id);
        } else if renders_children(n) {
            within.extend(n.children.iter().rev());
        }
    }
    texts
}
// How far `count` characters from the one numbered `from` advance, those there are — a cluster's with its first; none where
// there is no such character.
fn substring_length(arena: &RealmArena, id: NodeId, from: usize, count: usize) -> Option<f64> {
    let (mut at, mut sum) = (0, 0.0);
    let to = from.saturating_add(count);
    for f in fragments(arena, id) {
        let within = f.clusters().into_iter().filter(|c| (from..to).contains(&(at + c.units[0])));
        sum += within.map(|c| c.edges[1] - c.edges[0]).sum::<f64>();
        at += f.chars.len();
    }
    (from < at).then_some(sum)
}
// The character whose cell the point is in: the last drawn of those, a cluster's first.
fn char_at(arena: &RealmArena, id: NodeId, x: f64, y: f64) -> Option<usize> {
    let mut at = 0;
    let mut found = None;
    for f in fragments(arena, id) {
        if let Some([x, _]) = invert(&f.map()).filter(|_| !f.hidden).map(|m| apply(&m, x, y)).filter(|&[_, y]| -f.asc <= y && y <= f.desc) {
            let holds = |c: &Cluster| c.edges[0] <= x && x <= c.edges[1];
            found = f.clusters().into_iter().rfind(holds).map(|c| at + c.units[0]).or(found);
        }
        at += f.chars.len();
    }
    found
}
// Where in the document `count` characters from the one numbered `from` start and end — those there are, none of them at
// the first's start: a text node and an offset each.
fn substring_range(arena: &RealmArena, id: NodeId, from: usize, count: usize) -> Option<[(NodeId, u32); 2]> {
    let (first, at) = fragment_of(arena, id, from)?;
    let start = (first.text, first.offsets[at]);
    let last = from.saturating_add(count).min(length(arena, id).0) - 1;
    let end = if count == 0 { start } else { fragment_of(arena, id, last).map(|(f, at)| (f.text, f.offsets[at] + 1))? };
    Some([start, end])
}

fn index_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, at: i32) -> usize {
    args.get(at).uint32_value(scope).unwrap_or(0) as usize
}
// __dom.svgTextLength(element) -> [its number of characters, their advance] (`length`).
fn length_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::node_handle::node_arg(scope, args.get(0)) else { return };
    let (count, advance) = measured(scope, |arena| length(arena, id));
    let value = numbers_value(scope, &[count as f64, advance]);
    rv.set(value);
}
// __dom.svgTextChar(element, index) -> [its start's x, y, its end's x, y, its cell's x, y, width, height, its angle]
// (`char_of`), or null for none of that number.
fn char_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::node_handle::node_arg(scope, args.get(0)) else { return rv.set_null() };
    let at = index_arg(scope, &args, 1);
    let Some(Char { start, end, cell, rotate }) = measured(scope, |arena| char_of(arena, id, at)) else { return rv.set_null() };
    let value = numbers_value(scope, &[start[0], start[1], end[0], end[1], cell[0], cell[1], cell[2], cell[3], rotate]);
    rv.set(value);
}
// __dom.svgSubstringLength(element, from, count) -> `substring_length`, or null.
fn substring_length_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::node_handle::node_arg(scope, args.get(0)) else { return rv.set_null() };
    let [from, count] = [1, 2].map(|k| index_arg(scope, &args, k));
    match measured(scope, |arena| substring_length(arena, id, from, count)) {
        Some(length) => rv.set_double(length),
        None => rv.set_null(),
    }
}
// __dom.svgCharAt(element, x, y) -> `char_at`, -1 for none.
fn char_at_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::node_handle::node_arg(scope, args.get(0)) else { return rv.set_int32(-1) };
    let [x, y] = [1, 2].map(|k| args.get(k).number_value(scope).unwrap_or(f64::NAN));
    rv.set_int32(measured(scope, |arena| char_at(arena, id, x, y)).map_or(-1, |at| at as i32));
}
// __dom.svgSubstringRange(element, from, count) -> [its start's node, its end's] and its offsets in them, as
// `[[node, node], start, end]` (`substring_range`), or null.
fn substring_range_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::node_handle::node_arg(scope, args.get(0)) else { return rv.set_null() };
    let [from, count] = [1, 2].map(|k| index_arg(scope, &args, k));
    let Some([start, end]) = measured(scope, |arena| substring_range(arena, id, from, count)) else { return rv.set_null() };
    let cid = crate::dom::realm_id(scope);
    let nodes = crate::dom::nodes_value(scope, cid, &[start.0, end.0]);
    let [from, to] = [start.1, end.1].map(|offset| v8::Integer::new_from_unsigned(scope, offset).into());
    rv.set(v8::Array::new_with_elements(scope, &[nodes, from, to]).into());
}

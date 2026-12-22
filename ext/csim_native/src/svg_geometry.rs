// SVG GEOMETRY (SVG 2 §8, §9, §11): where the graphics inside an outer `<svg>` are — which the layout knows nothing of,
// the `<svg>` being one replaced box to it. An element's user space maps to its outer `<svg>`'s content box through the
// viewports on the way (each `<svg>`'s `viewBox` and `preserveAspectRatio`) and every transform — the `transform`
// property, about its `transform-origin` in its `transform-box`, or else the attribute's list. A shape's geometry is
// its geometry properties' as the style engine computed them (an `x`, a `cx`, an `r`, a `width`, a `d`: the presentation
// attributes, CSS, any unit), a line's and a polyline's their attributes'. Its bounding box is its geometry's — a path's
// to its curves' extremes — and a container's the union of its children's. What reads it: an element's client rect
// (`getBoundingClientRect`), and the hit test, which finds the graphics element under a point inside an `<svg>` — its
// fill where painted, its stroke where painted (`pointer-events: visiblePainted`, and the other values), a nested
// `<svg>` clipping what is under it to its viewport. A `<use>` is its referenced element's geometry (its bounding box;
// not its hit test). Not modelled yet: markers.
//
// An element's user space is UNZOOMED (CSS Viewport 1 §4.1: "All other APIs related to element geometries must return
// unscaled lengths", `getBBox` and `getTotalLength` with them): the style engine's lengths, which its effective zoom has
// multiplied, are divided by it (`px`), an attribute's are as written, and the zoom is a scale of the map out of it — the
// outer `<svg>`'s of its content box (`root_map`), an element's own of its parent's user space (`into`).

use style::properties::ComputedValues;
use style::servo_arc::Arc;
use style::values::computed::Length;
use web_atoms::ns;

use crate::canvas::Region;
use crate::canvas_path::Ring;
use crate::clip_path::{Clips, Left};
use crate::dom::{NodeData, NodeId, NodeKind, RealmArena};

// An affine map `[a, b, c, d, e, f]`: (x, y) → (a·x + c·y + e, b·x + d·y + f).
type Affine = [f64; 6];
const IDENTITY: Affine = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

fn then(outer: &Affine, inner: &Affine) -> Affine {
    let [a, b, c, d, e, f] = *outer;
    let [g, h, i, j, k, l] = *inner;
    [a * g + c * h, b * g + d * h, a * i + c * j, b * i + d * j, a * k + c * l + e, b * k + d * l + f]
}
fn apply(m: &Affine, x: f64, y: f64) -> [f64; 2] {
    [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]
}
// …as a map of a ring's points.
fn mapped(m: Affine) -> impl Fn((f64, f64)) -> (f64, f64) {
    move |(x, y)| {
        let [x, y] = apply(&m, x, y);
        (x, y)
    }
}
fn invert(m: &Affine) -> Option<Affine> {
    let det = m[0] * m[3] - m[1] * m[2];
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    let [a, b, c, d, e, f] = *m;
    Some([d / det, -b / det, -c / det, a / det, (c * f - d * e) / det, (b * e - a * f) / det])
}
fn translation(x: f64, y: f64) -> Affine {
    [1.0, 0.0, 0.0, 1.0, x, y]
}
fn scaling(k: f64) -> Affine {
    [k, 0.0, 0.0, k, 0.0, 0.0]
}

pub(crate) fn is_svg(n: &NodeData) -> bool {
    n.kind == NodeKind::Element && n.ns == ns!(svg)
}
// An `<svg>`, a viewport of its own: one the layout gives a box is an outer one.
pub(crate) fn is_viewport(n: &NodeData) -> bool {
    is_svg(n) && &*n.local_name == "svg"
}
// The elements whose content is never rendered: their subtrees are templates, resources, metadata.
const NOT_RENDERED: [&str; 12] =
    ["defs", "symbol", "clipPath", "mask", "marker", "pattern", "linearGradient", "radialGradient", "filter", "title", "desc", "metadata"];
// The containers whose children are rendered: a shape's, a text's, an image's are not.
const CONTAINERS: [&str; 4] = ["svg", "g", "a", "switch"];
pub(crate) fn renders_children(n: &NodeData) -> bool {
    is_svg(n) && CONTAINERS.contains(&&*n.local_name)
}

// Whether an element is left out of what is rendered, by its style and its conditional processing (SVG 2 §5.6): of
// `display: none` — or of a `display: contents` that computes to it, any's but a container's, a `<use>`'s and a text
// content child's (CSS Display 3 Appendix B) — or "excluded because of conditional processing", as if it were: one of
// its tests false, or a child of a `<switch>` that is not the first whose tests are true. (…of its rendered children: a
// `<title>` is none of them, as Firefox has it — Chrome renders nothing of a `<switch>` that begins with one)
fn undisplayed(arena: &RealmArena, id: NodeId, n: &NodeData, s: Option<&ComputedValues>) -> bool {
    let display = s.map(|s| s.get_box().clone_display());
    if display.is_some_and(|d| d.is_none() || (d.is_contents() && !(renders_children(n) || matches!(&*n.local_name, "use" | "tspan" | "textPath")))) || !tests_true(n) {
        return true;
    }
    let switch = n.parent.and_then(|p| arena.get(p)).filter(|p| is_svg(p) && &*p.local_name == "switch");
    switch.is_some_and(|switch| {
        let rendered = |c: NodeId| arena.get(c).is_some_and(|n| is_svg(n) && !NOT_RENDERED.contains(&&*n.local_name) && tests_true(n));
        switch.children.iter().copied().find(|&c| rendered(c)) != Some(id)
    })
}
// …and whether `requiredExtensions` and `systemLanguage` both test true, where they are given (§5.6.4, §5.6.5): every
// extension named one of the two vocabularies a `<foreignObject>` may hold (Chrome and Firefox), and a language that is one
// of the user's (`navigator.languages`: en-US, en), or that one of them is a prefix of; an empty value false.
fn tests_true(n: &NodeData) -> bool {
    const EXTENSIONS: [&str; 2] = ["http://www.w3.org/1999/xhtml", "http://www.w3.org/1998/Math/MathML"];
    let extensions = |v: &str| !v.trim_ascii().is_empty() && v.split_ascii_whitespace().all(|name| EXTENSIONS.contains(&name));
    let language = |v: &str| v.split(',').any(|tag| tag.trim_ascii().split('-').next().is_some_and(|primary| primary.eq_ignore_ascii_case("en")));
    n.plain_attr("requiredExtensions").is_none_or(extensions) && n.plain_attr("systemLanguage").is_none_or(language)
}
// …the same of `id` and every element around it up to `outer`, the `<svg>` that draws it.
fn undisplayed_in(arena: &RealmArena, id: NodeId, outer: NodeId) -> bool {
    let up = |&at: &NodeId| arena.get(at).and_then(|n| n.parent).filter(|&p| p != outer);
    std::iter::successors(Some(id).filter(|&id| id != outer), up).any(|at| {
        let styles = crate::style::element_styles(arena, at);
        arena.get(at).is_some_and(|n| undisplayed(arena, at, n, borrowed(&styles)))
    })
}

// A `<foreignObject>`: a box of the page's inside an `<svg>`, its content laid out as any block's.
pub(crate) fn is_foreign_object(n: &NodeData) -> bool {
    is_svg(n) && &*n.local_name == "foreignObject"
}

// The outermost `<svg>` an SVG element is drawn in — the one the layout gives a box — where `id` is inside one, not it:
// outermost up to a `<foreignObject>` it is in, whose `<svg>`s are boxes of its flow.
pub(crate) fn outer_svg(arena: &RealmArena, id: NodeId) -> Option<NodeId> {
    let mut found = None;
    let mut at = arena.get(id).filter(|n| is_svg(n))?.parent;
    while let Some(p) = at {
        let n = arena.get(p).filter(|n| is_svg(n))?;
        if &*n.local_name == "svg" {
            found = Some(p);
        }
        if is_foreign_object(n) {
            break;
        }
        match n.parent.and_then(|q| arena.get(q)) {
            Some(q) if is_svg(q) => at = n.parent,
            _ => break,
        }
    }
    found
}

// An element's style, held; and as `element_styles` lends it, for a walk that asks many: its reference count left alone.
fn borrowed<'a>(styles: &'a Option<style::data::ElementDataRef<'_>>) -> Option<&'a ComputedValues> {
    styles.as_ref()?.styles.get_primary().map(|s| &**s)
}
fn style(arena: &RealmArena, id: NodeId) -> Option<Arc<ComputedValues>> {
    crate::style::primary_style(arena, id).or_else(|| if in_use_instance() { instance_style(arena, id) } else { None })
}
// …and, inside a `<use>`'s instance, the style an element of its referenced subtree has as its clone — the style it would
// have, resolved on its own (`StyleEngine::undisplayed_style`, `getComputedStyle`'s of an element under a
// `display: none`): a `<symbol>`'s, a `<defs>`'s content, which the traversal styles none of. Asked where a geometry read
// lent the engine (`with_instance_styles`), each element's resolved once for the read; elsewhere — a client rect, a hit
// test, no engine at hand — none, and an unstyled element of an instance rendered.
// A bounded gap: the style is the element's in place, its inherited properties its own ancestors' — where SVG 2 §5.6
// has an instance inherit from the `<use>` (a `<text>` of a `<defs>` used with `font-size: 40px` is measured at its
// own 16px, Chrome's at 40). Resolving it so would take a cascade with the `<use>`'s style for a parent, from the
// referenced element down: the clones' own styling, which the engine does not make.
thread_local! {
    static INSTANCE_STYLES: std::cell::Cell<*const crate::style::StyleEngine> = const { std::cell::Cell::new(std::ptr::null()) };
    static RESOLVED: std::cell::RefCell<rustc_hash::FxHashMap<NodeId, Option<Arc<ComputedValues>>>> = Default::default();
}
fn instance_style(arena: &RealmArena, id: NodeId) -> Option<Arc<ComputedValues>> {
    let engine = INSTANCE_STYLES.get();
    // SAFETY: set only for the extent of `with_instance_styles`, which borrows the engine for it.
    let engine = unsafe { engine.as_ref() }?;
    if let Some(found) = RESOLVED.with_borrow(|resolved| resolved.get(&id).cloned()) {
        return found;
    }
    let style = engine.undisplayed_style(arena, id);
    RESOLVED.with_borrow_mut(|resolved| resolved.insert(id, style.clone()));
    style
}
pub(crate) fn with_instance_styles<R>(engine: &crate::style::StyleEngine, ask: impl FnOnce() -> R) -> R {
    struct Restore(*const crate::style::StyleEngine);
    impl Drop for Restore {
        fn drop(&mut self) {
            INSTANCE_STYLES.set(self.0);
            if self.0.is_null() {
                RESOLVED.with_borrow_mut(|resolved| resolved.clear());
            }
        }
    }
    let _restore = Restore(INSTANCE_STYLES.replace(engine));
    ask()
}
// The effective zoom of an element's lengths (none — 1 — where it has no style).
fn zoom_of(s: Option<&ComputedValues>) -> f64 {
    s.map_or(1.0, |s| f64::from(s.effective_zoom.value()))
}
// A computed length of an element of effective zoom `zoom` in its user space, a percentage of `basis` there. (In the
// style engine's own precision: a 50px length zoomed by 0.1 is 5, and 50 again.)
fn px(lp: &style::values::computed::LengthPercentage, basis: f64, zoom: f64) -> f64 {
    f64::from(lp.resolve(Length::new((basis * zoom) as f32)).px() / zoom as f32)
}
fn font_size(s: &ComputedValues) -> f64 {
    f64::from(s.get_font().font_size.computed_size().px() / s.effective_zoom.value())
}
// The normalized diagonal a length that is neither horizontal nor vertical (an `r`) is a percentage of.
fn diagonal(vp: [f64; 2]) -> f64 {
    vp[0].hypot(vp[1]) / std::f64::consts::SQRT_2
}

// A length attribute that is no CSS property (a line's `x1`, an inner `<svg>`'s `x` where it is not styled) in user
// units: a number, a CSS length — an `em` and an `ex` by the element's font size, the absolute units by their ratios — or a
// percentage of `basis`; none where absent or no length.
fn attr_length(n: &NodeData, s: Option<&ComputedValues>, name: &str, basis: f64) -> Option<f64> {
    attr_length_of(n.plain_attr(name)?, s, basis)
}
fn attr_length_of(v: &str, s: Option<&ComputedValues>, basis: f64) -> Option<f64> {
    let v = v.trim();
    let split = v.find(|c: char| c.is_ascii_alphabetic() || c == '%').unwrap_or(v.len());
    let (num, unit) = v.split_at(split);
    let num: f64 = num.trim().parse().ok().filter(|v: &f64| v.is_finite())?;
    let font = s.map_or(16.0, font_size);
    let per = match unit.to_ascii_lowercase().as_str() {
        "" | "px" => 1.0,
        "%" => basis / 100.0,
        "em" => font,
        "ex" => font / 2.0,
        "rem" => 16.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "q" => 96.0 / 101.6,
        "pt" => 96.0 / 72.0,
        "pc" => 16.0,
        _ => return None,
    };
    Some(num * per)
}
// …and the numbers of a list attribute (`viewBox`, `points`), commas or white space between.
fn numbers(s: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let mut scan = Scanner { s: s.as_bytes(), i: 0 };
    while let Some(v) = scan.number() {
        out.push(v);
    }
    out
}

// The map a viewport — its size `w` x `h` — makes of the user space its `viewBox` gives (`preserveAspectRatio`'s align
// and meet or slice), the identity where it has none; and the size of that user space.
fn viewbox_map(n: &NodeData, w: f64, h: f64) -> (Affine, [f64; 2]) {
    let vb = n.plain_attr("viewBox").map(numbers).filter(|v| v.len() == 4 && v[2] > 0.0 && v[3] > 0.0);
    let Some(vb) = vb else { return (IDENTITY, [w, h]) };
    let (sx, sy) = (w / vb[2], h / vb[3]);
    let par = n.plain_attr("preserveAspectRatio").unwrap_or("xMidYMid meet");
    let mut words = par.split_ascii_whitespace();
    let align = words.next().unwrap_or("xMidYMid");
    if align == "none" {
        return ([sx, 0.0, 0.0, sy, -vb[0] * sx, -vb[1] * sy], [vb[2], vb[3]]);
    }
    let s = if words.next() == Some("slice") { sx.max(sy) } else { sx.min(sy) };
    let offset = |pos: &str, avail: f64, used: f64| match pos {
        "Min" => 0.0,
        "Max" => avail - used,
        _ => (avail - used) / 2.0,
    };
    let (xa, ya) = (align.get(1..4).unwrap_or("Mid"), align.get(5..8).unwrap_or("Mid"));
    let (tx, ty) = (offset(xa, w, vb[2] * s), offset(ya, h, vb[3] * s));
    ([s, 0.0, 0.0, s, tx - vb[0] * s, ty - vb[1] * s], [vb[2], vb[3]])
}

// A `transform` attribute's list, composed left to right.
fn transform_attr(n: &NodeData) -> Affine {
    let Some(s) = n.plain_attr("transform") else { return IDENTITY };
    let mut m = IDENTITY;
    let mut rest = s;
    while let Some(open) = rest.find('(') {
        let name = rest[..open].trim_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        let Some(close) = rest[open..].find(')') else { break };
        let args = numbers(&rest[open + 1..open + close]);
        rest = &rest[open + close + 1..];
        let arg = |i: usize, or: f64| args.get(i).copied().unwrap_or(or);
        let step: Affine = match name {
            "matrix" if args.len() == 6 => [args[0], args[1], args[2], args[3], args[4], args[5]],
            "translate" => translation(arg(0, 0.0), arg(1, 0.0)),
            "scale" => [arg(0, 1.0), 0.0, 0.0, arg(1, arg(0, 1.0)), 0.0, 0.0],
            "rotate" => {
                let (s, c) = arg(0, 0.0).to_radians().sin_cos();
                let rot = [c, s, -s, c, 0.0, 0.0];
                let (cx, cy) = (arg(1, 0.0), arg(2, 0.0));
                then(&then(&translation(cx, cy), &rot), &translation(-cx, -cy))
            }
            "skewX" => [1.0, 0.0, arg(0, 0.0).to_radians().tan(), 1.0, 0.0, 0.0],
            "skewY" => [1.0, arg(0, 0.0).to_radians().tan(), 0.0, 1.0, 0.0, 0.0],
            _ => return IDENTITY,
        };
        m = then(&m, &step);
    }
    m
}

// An element's own transform in its parent's user space: the `transform` property's functions (with `translate`,
// `rotate` and `scale`) about its `transform-origin` in its `transform-box` — its geometry's box (`fill-box`) or its
// viewport's (`view-box`, the initial: the origin the UA sheet's `0 0`) — else the `transform` attribute's list. (A
// `matrix()`'s translation is numbers, which no zoom multiplies.)
fn element_transform(arena: &RealmArena, id: NodeId, n: &NodeData, s: Option<&ComputedValues>, vp: [f64; 2]) -> Affine {
    let Some(s) = s else { return transform_attr(n) };
    let b = s.get_box();
    let ops = crate::geometry::individual_transforms(b);
    if ops.is_empty() && b.transform.0.is_empty() {
        return transform_attr(n);
    }
    use style::values::computed::TransformBox;
    use style::values::generics::transform::TransformOperation as Op;
    let zoom = zoom_of(Some(s));
    let reference = match b.transform_box {
        TransformBox::FillBox => local_bbox(arena, id, vp).map_or([0.0; 4], |r| [r[0], r[1], r[2] - r[0], r[3] - r[1]]),
        _ => [0.0, 0.0, vp[0], vp[1]],
    };
    let rect = euclid::default::Rect::new(
        euclid::default::Point2D::origin(),
        euclid::default::Size2D::new(Length::new((reference[2] * zoom) as f32), Length::new((reference[3] * zoom) as f32)),
    );
    let mut m = IDENTITY;
    for op in ops.iter().chain(b.transform.0.iter()) {
        use style::values::generics::transform::ToMatrix;
        let Ok(m4) = op.to_3d_matrix(Some(&rect)) else { return IDENTITY };
        let a = m4.to_array();
        let zoom = if matches!(op, Op::Matrix(_) | Op::Matrix3D(_)) { 1.0 } else { zoom };
        m = then(&m, &[a[0], a[1], a[4], a[5], a[12] / zoom, a[13] / zoom]);
    }
    let origin = &b.transform_origin;
    let (ox, oy) = (reference[0] + px(&origin.horizontal, reference[2], zoom), reference[1] + px(&origin.vertical, reference[3], zoom));
    then(&then(&translation(ox, oy), &m), &translation(-ox, -oy))
}
// The map from an element's user space to its parent's — its own `zoom`, then its own transform — and the viewport `vp`,
// which its lengths' percentages are of, in that user space.
fn into(arena: &RealmArena, id: NodeId, n: &NodeData, s: Option<&ComputedValues>, vp: [f64; 2]) -> Space {
    Zoom::Drawn.into(arena, id, n, s, vp)
}
// A user space: the map from it, and the viewport the percentages of the lengths in it are of.
type Space = (Affine, [f64; 2]);
// Whether a map is what is drawn, or the SVG DOM's: a CTM and a bounding box are of the unzoomed user spaces, no `zoom`
// of an element inside the `<svg>` in them (Chrome and Firefox: a `<rect style="zoom:3">`'s CTM is the identity, and a
// `<g>`'s bounding box around it the rect's own) — nor in what its percentages are of, where the two differ and this is
// Chrome's: a `width="50%"` in a `<g style="zoom:2">` of a 200px `<svg>` is 100 long, as its path is.
#[derive(Clone, Copy)]
enum Zoom {
    Drawn,
    Dom,
}
impl Zoom {
    fn into(self, arena: &RealmArena, id: NodeId, n: &NodeData, s: Option<&ComputedValues>, vp: [f64; 2]) -> Space {
        let zoom = match self {
            Zoom::Drawn => s.map_or(1.0, |s| f64::from(s.get_box().zoom.value())),
            Zoom::Dom => 1.0,
        };
        if zoom == 1.0 {
            return (element_transform(arena, id, n, s, vp), vp);
        }
        let vp = vp.map(|v| v / zoom);
        (then(&scaling(zoom), &element_transform(arena, id, n, s, vp)), vp)
    }
}

// The map from the user space an outer `<svg>` establishes for its content to its content box, `w` by `h`: its `viewBox`'s
// under its effective zoom; and the size of the viewport in that user space.
fn root_map(arena: &RealmArena, svg: NodeId, w: f64, h: f64) -> Option<Space> {
    let zoom = zoom_of(style(arena, svg).as_deref());
    let (m, vp) = viewbox_map(arena.get(svg)?, w / zoom, h / zoom);
    Some((then(&scaling(zoom), &m), vp))
}
// The outer `<svg>`'s content box in viewport coordinates — its layout box less its borders and padding.
fn content_box(arena: &RealmArena, svg: NodeId) -> Option<[f64; 4]> {
    let [x, y, w, h] = crate::geometry::laid_out_box(arena, svg)?;
    // (…its edges padding, border and margin, each top / right / bottom / left)
    let e = crate::geometry::edges(arena, svg).unwrap_or([0.0; 12]);
    Some([x + e[7] + e[3], y + e[4] + e[0], (w - e[5] - e[7] - e[1] - e[3]).max(0.0), (h - e[4] - e[6] - e[0] - e[2]).max(0.0)])
}
// An inner `<svg>`'s viewport, in its parent's user space: its `x`, `y`, `width` and `height` (the whole parent
// viewport's size where it has none).
fn inner_viewport(n: &NodeData, s: Option<&ComputedValues>, vp: [f64; 2]) -> [f64; 4] {
    let geometry = |prop: Option<f64>, attr: &str, basis: f64, or: f64| prop.or_else(|| attr_length(n, s, attr, basis)).unwrap_or(or);
    let zoom = zoom_of(s);
    let svg = s.map(|s| s.get_svg());
    let pos = s.map(|s| s.get_position());
    let size = |v: Option<&style::values::computed::Size>, basis: f64| match v {
        Some(style::values::generics::length::GenericSize::LengthPercentage(lp)) => Some(px(&lp.0, basis, zoom)),
        _ => None,
    };
    [
        geometry(svg.map(|g| px(&g.x, vp[0], zoom)).filter(|&v| v != 0.0), "x", vp[0], 0.0),
        geometry(svg.map(|g| px(&g.y, vp[1], zoom)).filter(|&v| v != 0.0), "y", vp[1], 0.0),
        geometry(size(pos.map(|p| &p.width), vp[0]), "width", vp[0], vp[0]),
        geometry(size(pos.map(|p| &p.height), vp[1]), "height", vp[1], vp[1]),
    ]
}

// The map from `id`'s user space — its own transform applied — to its outer `<svg>`'s content box, and the size of the
// viewport its lengths' percentages are of; none where an ancestor on the way renders no children (a `<path>` in a
// `<rect>` is none).
fn user_map(arena: &RealmArena, id: NodeId, outer: NodeId) -> Option<Space> {
    map_through(arena, id, outer, Zoom::Drawn, renders_children)
}
// …through each ancestor `through` takes: a rendered one's (`user_map`), or any SVG element's — the SVG DOM's, whose
// maps are of the geometry whether its element is rendered or not (an element of a `<defs>` has its CTM in Chrome and
// Firefox; its bounding box is none, as Firefox has it — Chrome's its geometry's).
fn map_through(arena: &RealmArena, id: NodeId, outer: NodeId, zoom: Zoom, through: impl Fn(&NodeData) -> bool) -> Option<Space> {
    let start = content_map(arena, outer)?;
    if id == outer {
        return Some(start);
    }
    map_from(arena, id, outer, start, zoom, through)
}
// …from `top`'s user space, which `start` maps from (and the viewport its children's percentages are of): `id`'s, an
// element under it, each ancestor between them `through`'s.
fn map_from(arena: &RealmArena, id: NodeId, top: NodeId, start: Space, zoom: Zoom, through: impl Fn(&NodeData) -> bool) -> Option<Space> {
    let mut chain = vec![id];
    let mut at = arena.get(id)?.parent;
    while let Some(p) = at.filter(|&p| p != top) {
        let n = arena.get(p)?;
        if !through(n) {
            return None;
        }
        chain.push(p);
        at = n.parent;
    }
    let mut space = start;
    for &el in chain.iter().rev() {
        let n = arena.get(el)?;
        let s = style(arena, el);
        let (own, vp) = zoom.into(arena, el, n, s.as_deref(), space.1);
        space = content_space(n, s.as_deref(), (then(&space.0, &own), vp));
    }
    Some(space)
}
// …that of what is in an element, given its own: an inner `<svg>`'s its viewport's under its `viewBox`.
fn content_space(n: &NodeData, s: Option<&ComputedValues>, (m, vp): Space) -> Space {
    if &*n.local_name != "svg" {
        return (m, vp);
    }
    let [x, y, w, h] = inner_viewport(n, s, vp);
    let (inner, size) = viewbox_map(n, w, h);
    (then(&then(&m, &translation(x, y)), &inner), size)
}

// The `<foreignObject>`s the outer `<svg>` `svg` renders, in tree order, each a block container the layout lays out in it.
pub(crate) fn foreign_objects(arena: &RealmArena, svg: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack: Vec<NodeId> = arena.get(svg).map_or_else(Vec::new, |n| n.children.iter().rev().copied().collect());
    while let Some(id) = stack.pop() {
        let Some(n) = arena.get(id).filter(|n| is_svg(n)) else { continue };
        let object = is_foreign_object(n);
        if !(object || renders_children(n)) || style(arena, id).is_none_or(|s| undisplayed(arena, id, n, Some(&s))) {
            continue;
        }
        if object {
            out.push(id);
        } else {
            stack.extend(n.children.iter().rev());
        }
    }
    out
}
// Where the layout puts the box of the `<foreignObject>` `id` of the outer `<svg>` `outer`, whose content box is `size`:
// at its geometry in its user space, zoomed as its content is, from the corner of that content box — which
// `foreign_step` maps to where it is drawn.
pub(crate) fn foreign_rect(arena: &RealmArena, id: NodeId, outer: NodeId, [w, h]: [f64; 2]) -> Option<[f64; 4]> {
    let (_, vp) = map_from(arena, id, outer, root_map(arena, outer, w, h)?, Zoom::Drawn, renders_children)?;
    let s = style(arena, id);
    let Shape::Rect(rect) = shape(arena.get(id)?, s.as_deref(), vp)? else { return None };
    Some(rect.map(|v| v * zoom_of(s.as_deref())))
}
// …and the figures it is of, its `x`, `y`, `width` and `height`, where they are of that content box itself — a child of a
// `<svg>` with no `viewBox`, or of its containers, in one zoom — or None.
pub(crate) fn foreign_lengths(arena: &RealmArena, id: NodeId, outer: NodeId, s: &ComputedValues) -> Option<[style::values::computed::LengthPercentage; 4]> {
    use style::values::generics::length::GenericSize::LengthPercentage as Declared;
    let up = |&at: &NodeId| arena.get(at).and_then(|n| n.parent);
    let mut containers = std::iter::successors(up(&id), up).take_while(|&p| p != outer);
    let own = containers.all(|p| arena.get(p).is_some_and(|n| &*n.local_name != "svg"));
    let plain = arena.get(outer).is_some_and(|n| n.get_attr("viewBox").is_none()) && zoom_of(style(arena, outer).as_deref()) == zoom_of(Some(s));
    let (svg, pos) = (s.get_svg(), s.get_position());
    match (&pos.width, &pos.height) {
        (Declared(w), Declared(h)) if own && plain => Some([svg.x.clone(), svg.y.clone(), w.0.clone(), h.0.clone()]),
        _ => None,
    }
}
// …and that map, in viewport coordinates: out of its zoom, and through its transform and its ancestors' to the content
// box. None where that is no map at all.
pub(crate) fn foreign_step(arena: &RealmArena, id: NodeId) -> Option<Affine> {
    let outer = outer_svg(arena, id)?;
    let (m, _) = user_map(arena, id, outer)?;
    let m = then(&m, &scaling(1.0 / zoom_of(style(arena, id).as_deref())));
    let [x, y, _, _] = content_box(arena, outer)?;
    (m != IDENTITY).then(|| then(&then(&translation(x, y), &m), &translation(-x, -y)))
}

// A shape's geometry in its user space, as its geometry properties compute.
pub(crate) enum Shape {
    // A rect, an image, a foreignObject: [x, y, w, h].
    Rect([f64; 4]),
    // A circle, an ellipse: centre and radii.
    Ellipse([f64; 4]),
    // A line, a polyline, a polygon, a path: its subpaths, each its points (curves flattened) and whether it is closed;
    // and its exact bounding box.
    Path(std::rc::Rc<Subpaths>, Option<[f64; 4]>),
}
type Subpaths = Vec<(Vec<[f64; 2]>, bool)>;
impl Shape {
    // A box with its corners rounded (`rounded_segments`).
    pub(crate) fn rounded(rect: [f64; 4], corners: [[f64; 2]; 4]) -> Shape {
        Shape::of(&rounded_segments(rect, corners))
    }
    pub(crate) fn polygon(points: Vec<[f64; 2]>) -> Shape {
        let b = union_points(points.iter().copied());
        Shape::Path(std::rc::Rc::new(vec![(points, true)]), b)
    }
    // A path's, by its data: as text (SVG 2 §9.3), or as a computed value holds it.
    pub(crate) fn path(data: &str) -> Shape {
        Shape::of(&segments(data))
    }
    pub(crate) fn path_of(data: &style::values::specified::svg_path::SVGPathData) -> Shape {
        let (subpaths, bbox) = data_geometry(data);
        Shape::Path(subpaths, bbox)
    }
    fn of(segs: &[Seg]) -> Shape {
        Shape::Path(std::rc::Rc::new(flatten(segs)), bbox_of(segs))
    }
    // Whether the point is in the shape's AREA, by the winding rule: a shape of no area holds none, as a clip leaves
    // nothing of what it clips to one.
    pub(crate) fn holds(&self, [x, y]: [f64; 2], nonzero: bool) -> bool {
        match self {
            Shape::Rect([rx, ry, w, h]) => x >= *rx && x < rx + w && y >= *ry && y < ry + h,
            Shape::Ellipse([cx, cy, rx, ry]) => *rx > 0.0 && *ry > 0.0 && ((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2) <= 1.0,
            // (…each subpath closed for its fill, the winding number or its parity)
            Shape::Path(subpaths, _) => {
                let mut winding = 0i32;
                for (pts, _) in subpaths.iter() {
                    for i in 0..pts.len() {
                        let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                        if a[1] <= y && b[1] > y && cross(a, b, [x, y]) > 0.0 {
                            winding += 1;
                        } else if a[1] > y && b[1] <= y && cross(a, b, [x, y]) < 0.0 {
                            winding -= 1;
                        }
                    }
                }
                if nonzero { winding != 0 } else { winding % 2 != 0 }
            }
        }
    }
    // Its area as rings to fill (by the same rule `holds` takes): a rect's corners, an ellipse a polygon whose sides
    // stray from its curve by no more than a tenth of a pixel, a path's subpaths.
    pub(crate) fn rings(&self) -> Vec<Ring> {
        match *self {
            Shape::Rect([x, y, w, h]) => vec![vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)]],
            Shape::Ellipse([cx, cy, rx, ry]) => {
                if !(rx > 0.0 && ry > 0.0) {
                    return Vec::new();
                }
                // (…a side of a circle of radius r strays r (1 - cos(π / n)) ≈ r π² / 2n² from its curve)
                let n = (std::f64::consts::PI * (rx.max(ry) / 0.2).sqrt()).ceil().clamp(16.0, 1024.0) as usize;
                let at = |i: usize| (i as f64 / n as f64 * std::f64::consts::TAU).sin_cos();
                vec![(0..n).map(at).map(|(sin, cos)| (cx + rx * cos, cy + ry * sin)).collect()]
            }
            Shape::Path(ref subpaths, _) => subpaths.iter().map(|(pts, _)| pts.iter().map(|&[x, y]| (x, y)).collect()).collect(),
        }
    }
}

// A path's geometry by its data, flattened once: a page's paths are asked of at every hit and every client rect, and a
// chart's thousands re-flattened at each (5,000 paths: a click 1.9 → 6.5 ms). Keyed on the computed `d`'s command list
// — the one the style engine shares between restyles of the same declaration, held here so its address stays its own
// — or on the attribute's text where the style has none. Emptied whole past `PATH_MEMO_LIMIT` entries.
const PATH_MEMO_LIMIT: usize = 20_000;
type PathCommands = style::ArcSlice<style::values::specified::svg_path::PathCommand>;
type PathGeometry = (std::rc::Rc<Subpaths>, Option<[f64; 4]>);
#[derive(Default)]
struct PathMemo {
    by_commands: rustc_hash::FxHashMap<usize, (PathCommands, PathGeometry)>,
    by_text: std::collections::HashMap<String, PathGeometry>,
}
thread_local! {
    static PATH_MEMO: std::cell::RefCell<PathMemo> = Default::default();
}
// (…`found` in it, else made of `data`'s text and `keep`-t)
fn remembered(found: impl Fn(&PathMemo) -> Option<PathGeometry>, data: impl FnOnce() -> String, keep: impl FnOnce(&mut PathMemo, PathGeometry)) -> PathGeometry {
    if let Some(geometry) = PATH_MEMO.with_borrow(found) {
        return geometry;
    }
    let segs = segments(&data());
    let geometry: PathGeometry = (std::rc::Rc::new(flatten(&segs)), bbox_of(&segs));
    PATH_MEMO.with_borrow_mut(|memo| {
        if memo.by_commands.len() + memo.by_text.len() >= PATH_MEMO_LIMIT {
            *memo = PathMemo::default();
        }
        keep(memo, geometry.clone());
    });
    geometry
}
// …by the computed value's data.
fn data_geometry(data: &style::values::specified::svg_path::SVGPathData) -> PathGeometry {
    let at = data.0.as_ptr() as usize;
    remembered(
        |memo| memo.by_commands.get(&at).map(|(_, g)| g.clone()),
        || data_text(data),
        |memo, geometry| {
            memo.by_commands.insert(at, (data.0.clone(), geometry));
        },
    )
}
// …and a `<path>`'s: its `d` property's (a presentation attribute or CSS), else its attribute's.
fn path_geometry(n: &NodeData, s: Option<&ComputedValues>) -> PathGeometry {
    if let Some(style::values::specified::svg::DProperty::Path(data)) = s.map(|s| &s.get_svg().d) {
        return data_geometry(data);
    }
    let text = n.plain_attr("d").unwrap_or("");
    remembered(
        |memo| memo.by_text.get(text).cloned(),
        || text.to_string(),
        |memo, geometry| {
            memo.by_text.insert(text.to_string(), geometry);
        },
    )
}
fn shape(n: &NodeData, s: Option<&ComputedValues>, vp: [f64; 2]) -> Option<Shape> {
    let svg = s.map(|s| s.get_svg());
    let zoom = zoom_of(s);
    let len = |get: &dyn Fn(&style::properties::style_structs::SVG) -> f64, attr: &str, basis: f64| {
        svg.map_or_else(|| attr_length(n, s, attr, basis).unwrap_or(0.0), get)
    };
    let size = |v: Option<&style::values::computed::Size>, attr: &str, basis: f64| match v {
        Some(style::values::generics::length::GenericSize::LengthPercentage(lp)) => px(&lp.0, basis, zoom).max(0.0),
        Some(_) => 0.0,
        None => attr_length(n, s, attr, basis).unwrap_or(0.0).max(0.0),
    };
    let pos = s.map(|s| s.get_position());
    let attr = |name: &str, basis: f64| attr_length(n, s, name, basis).unwrap_or(0.0);
    Some(match &*n.local_name {
        "rect" => {
            let r = [
                len(&|g| px(&g.x, vp[0], zoom), "x", vp[0]),
                len(&|g| px(&g.y, vp[1], zoom), "y", vp[1]),
                size(pos.map(|p| &p.width), "width", vp[0]),
                size(pos.map(|p| &p.height), "height", vp[1]),
            ];
            match corner_radii(n, s, r, vp) {
                Some(radii) => Shape::rounded(r, [radii; 4]),
                None => Shape::Rect(r),
            }
        }
        "image" | "foreignObject" => Shape::Rect([
            len(&|g| px(&g.x, vp[0], zoom), "x", vp[0]),
            len(&|g| px(&g.y, vp[1], zoom), "y", vp[1]),
            size(pos.map(|p| &p.width), "width", vp[0]),
            size(pos.map(|p| &p.height), "height", vp[1]),
        ]),
        "circle" => {
            let r = len(&|g| px(&g.r.0, diagonal(vp), zoom), "r", diagonal(vp)).max(0.0);
            Shape::Ellipse([len(&|g| px(&g.cx, vp[0], zoom), "cx", vp[0]), len(&|g| px(&g.cy, vp[1], zoom), "cy", vp[1]), r, r])
        }
        "ellipse" => {
            use style::values::generics::length::GenericLengthPercentageOrAuto as Auto;
            let radius = |v: Option<&style::values::computed::NonNegativeLengthPercentageOrAuto>, basis: f64| match v {
                Some(Auto::LengthPercentage(lp)) => Some(px(&lp.0, basis, zoom).max(0.0)),
                _ => None,
            };
            let (rx, ry) = (radius(svg.map(|g| &g.rx), vp[0]), radius(svg.map(|g| &g.ry), vp[1]));
            let (rx, ry) = (rx.or(ry).unwrap_or(0.0), ry.or(rx).unwrap_or(0.0));
            Shape::Ellipse([len(&|g| px(&g.cx, vp[0], zoom), "cx", vp[0]), len(&|g| px(&g.cy, vp[1], zoom), "cy", vp[1]), rx, ry])
        }
        "line" => {
            let pts = vec![[attr("x1", vp[0]), attr("y1", vp[1])], [attr("x2", vp[0]), attr("y2", vp[1])]];
            let b = union_points(pts.iter().copied());
            Shape::Path(std::rc::Rc::new(vec![(pts, false)]), b)
        }
        "polyline" | "polygon" => {
            let pts: Vec<[f64; 2]> = numbers(n.plain_attr("points").unwrap_or("")).chunks_exact(2).map(|p| [p[0], p[1]]).collect();
            let b = union_points(pts.iter().copied());
            Shape::Path(std::rc::Rc::new(vec![(pts, &*n.local_name == "polygon")]), b)
        }
        "path" => {
            let (subpaths, bbox) = path_geometry(n, s);
            Shape::Path(subpaths, bbox)
        }
        _ => return None,
    })
}
// A rect's corner radii (SVG 2 §10.2): `rx` and `ry`, the one `auto` the other's, each at most half its side; none where
// either is 0.
fn corner_radii(n: &NodeData, s: Option<&ComputedValues>, [_, _, w, h]: [f64; 4], vp: [f64; 2]) -> Option<[f64; 2]> {
    use style::values::generics::length::GenericLengthPercentageOrAuto as Auto;
    let radius = |name: &str, basis: f64| match s.map(|s| s.get_svg()) {
        Some(svg) => match if name == "rx" { &svg.rx } else { &svg.ry } {
            Auto::LengthPercentage(lp) => Some(px(&lp.0, basis, zoom_of(s)).max(0.0)),
            Auto::Auto => None,
        },
        None => attr_length(n, s, name, basis).map(|r| r.max(0.0)),
    };
    let (rx, ry) = (radius("rx", vp[0]), radius("ry", vp[1]));
    let (rx, ry) = (rx.or(ry).unwrap_or(0.0).min(w / 2.0), ry.or(rx).unwrap_or(0.0).min(h / 2.0));
    (rx > 0.0 && ry > 0.0).then_some([rx, ry])
}
// A box with its corners rounded as its equivalent path: from its top edge clockwise, each corner a quarter of an
// ellipse by its two radii — from the top left clockwise — and none where either is 0.
fn rounded_segments([x, y, w, h]: [f64; 4], corners: [[f64; 2]; 4]) -> Vec<Seg> {
    let arc = |from: [f64; 2], to: [f64; 2], [rx, ry]: [f64; 2]| arc_center(from, rx, ry, 0.0, false, true, to).unwrap_or(Seg::Line(to));
    let [tl, tr, br, bl] = corners.map(|c| if c[0] > 0.0 && c[1] > 0.0 { c } else { [0.0; 2] });
    let (x1, y1) = (x + w, y + h);
    vec![
        Seg::Move([x + tl[0], y]),
        Seg::Line([x1 - tr[0], y]),
        arc([x1 - tr[0], y], [x1, y + tr[1]], tr),
        Seg::Line([x1, y1 - br[1]]),
        arc([x1, y1 - br[1]], [x1 - br[0], y1], br),
        Seg::Line([x + bl[0], y1]),
        arc([x + bl[0], y1], [x, y1 - bl[1]], bl),
        Seg::Line([x, y + tl[1]]),
        arc([x, y + tl[1]], [x + tl[0], y], tl),
        Seg::Close,
    ]
}
// A path's data: its `d` property's (a presentation attribute or CSS), else its attribute's.
fn path_data(n: &NodeData, s: Option<&ComputedValues>) -> String {
    match s.map(|s| &s.get_svg().d) {
        Some(style::values::specified::svg::DProperty::Path(data)) => data_text(data),
        _ => n.plain_attr("d").unwrap_or("").to_string(),
    }
}
fn data_text(data: &style::values::specified::svg_path::SVGPathData) -> String {
    let mut out = String::new();
    let _ = data.to_css(&mut style_traits::CssWriter::new(&mut out), false);
    out
}
fn shape_bbox(shape: &Shape) -> Option<[f64; 4]> {
    match shape {
        Shape::Rect([x, y, w, h]) => Some([*x, *y, x + w, y + h]),
        Shape::Ellipse([cx, cy, rx, ry]) => Some([cx - rx, cy - ry, cx + rx, cy + ry]),
        Shape::Path(_, b) => *b,
    }
}

// The bounding box of `id`'s geometry in its user space, `[x0, y0, x1, y1]` (its own transform not applied): a shape's,
// or a container's — the union of its rendered children's, each under its own transform (an inner `<svg>`'s through
// its viewport). None where it has none.
fn local_bbox(arena: &RealmArena, id: NodeId, vp: [f64; 2]) -> Option<[f64; 4]> {
    bbox_in(arena, id, vp, Extent::DRAWN)
}
// What a bounding box is of: each shape's stroke too, where it is stroked (SVGBoundingBoxOptions' `stroke`), and which
// user spaces.
#[derive(Clone, Copy)]
struct Extent {
    stroke: bool,
    zoom: Zoom,
}
impl Extent {
    const DRAWN: Extent = Extent { stroke: false, zoom: Zoom::Drawn };
    const STROKED: Extent = Extent { stroke: true, zoom: Zoom::Drawn };
}
fn bbox_in(arena: &RealmArena, id: NodeId, vp: [f64; 2], of: Extent) -> Option<[f64; 4]> {
    let n = arena.get(id).filter(|n| is_svg(n))?;
    let s = style(arena, id);
    if &*n.local_name == "text" {
        return text_bbox(arena, id, None, vp);
    }
    if let Some(text) = text_of(arena, id) {
        return text_bbox(arena, text, Some(id), vp);
    }
    if &*n.local_name == "use" {
        return use_bbox(arena, id, n, s.as_deref(), vp, of);
    }
    if !renders_children(n) {
        let sh = shape(n, s.as_deref(), vp)?;
        let fill = shape_bbox(&sh);
        return match (of.stroke, s.as_deref()) {
            (true, Some(s)) => union_boxes(fill, stroke_bbox(&sh, s, vp)),
            _ => fill,
        };
    }
    let (map, vp) = content_space(n, s.as_deref(), (IDENTITY, vp));
    children_bbox(arena, n, vp, &map, of)
}
// …a container's: the union of its rendered children's, each under its own transform and `map`, in a viewport of `vp`.
fn children_bbox(arena: &RealmArena, n: &NodeData, vp: [f64; 2], map: &Affine, of: Extent) -> Option<[f64; 4]> {
    let mut out: Option<[f64; 4]> = None;
    for &c in &n.children {
        let Some(cn) = arena.get(c).filter(|cn| is_svg(cn) && !NOT_RENDERED.contains(&&*cn.local_name)) else { continue };
        // (…a child not rendered none of it: `display: none`, or a shape its geometry disables — a rect of no width or
        // height, a circle or an ellipse of no radius (Chrome and Firefox); one of no style rendered only as a `<use>`'s
        // instance)
        let cs = style(arena, c);
        if (cs.is_none() && !in_use_instance()) || undisplayed(arena, c, cn, cs.as_deref()) {
            continue;
        }
        let (own, vp) = of.zoom.into(arena, c, cn, cs.as_deref(), vp);
        if disabled(cn, cs.as_deref(), vp) {
            continue;
        }
        let Some(b) = bbox_in(arena, c, vp, of) else { continue };
        let m = then(map, &own);
        let corners = [[b[0], b[1]], [b[2], b[1]], [b[0], b[3]], [b[2], b[3]]].map(|[x, y]| apply(&m, x, y));
        out = union_boxes(out, union_points(corners.into_iter()));
    }
    out
}

// Whether a shape's geometry disables its rendering (SVG 2 §10, §12): a rect's (an image's, a foreignObject's) width
// or height 0, a circle's or an ellipse's radius.
fn disabled(n: &NodeData, s: Option<&ComputedValues>, vp: [f64; 2]) -> bool {
    match shape(n, s, vp) {
        Some(Shape::Rect([_, _, w, h])) => w <= 0.0 || h <= 0.0,
        Some(Shape::Ellipse([_, _, rx, ry])) => rx <= 0.0 || ry <= 0.0,
        _ => false,
    }
}

// A `<use>`'s: the element its `href` (an XLink one where it has none) names in its tree — its bounding box under its
// own transform — placed at the `<use>`'s `x` / `y` (SVG 2 §5.6: the referenced content translated by them, as Chrome and
// Firefox have it); a `<symbol>`'s or an `<svg>`'s content in a viewport of the `<use>`'s `width` / `height` — a
// symbol's 100% each where the `<use>` has none, an `<svg>`'s its own — fitted by its `viewBox` (§5.6.3, both). The
// referenced subtree is rendered as the `<use>`'s clone of it is, wherever it is (`in_use_instance`: a `<symbol>`'s, a
// `<defs>`'s content), styled as its clone is (`instance_style`): a referenced element of `display: none`, or one in
// it, renders none of it. None for a reference to nothing, or one that comes back to an element being expanded (a
// circular reference, an error: never rendered — Chrome's box of nothing).
thread_local! {
    static EXPANDING: std::cell::RefCell<Vec<NodeId>> = const { std::cell::RefCell::new(Vec::new()) };
    // (…and every instance a top-level `<use>`'s expansion has made: past `USE_INSTANCES`, none of the rest — `<use>`s
    // each referencing the next twice are 2ⁿ instances, a box no page waits that long for; a box of more instances than
    // that is the browsers' and not this one, smaller)
    static INSTANCES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}
const USE_INSTANCES: u32 = 10_000;
fn in_use_instance() -> bool {
    EXPANDING.with_borrow(|stack| !stack.is_empty())
}
fn use_target(arena: &RealmArena, id: NodeId, n: &NodeData) -> Option<NodeId> {
    referenced(arena, id, n.hyperlink_href()?)
}
// The SVG element a same-document reference `#id` names, in `from`'s tree.
pub(crate) fn referenced(arena: &RealmArena, from: NodeId, reference: &str) -> Option<NodeId> {
    let units: Vec<u16> = reference.strip_prefix('#')?.encode_utf16().collect();
    arena.element_by_id(arena.root_of(from), &units).filter(|&id| arena.get(id).is_some_and(is_svg))
}
fn use_bbox(arena: &RealmArena, id: NodeId, n: &NodeData, s: Option<&ComputedValues>, vp: [f64; 2], of: Extent) -> Option<[f64; 4]> {
    let target = use_target(arena, id, n)?;
    let tn = arena.get(target)?;
    if arena.shadow_including_inclusive_ancestor(target, id) || EXPANDING.with_borrow(|stack| stack.contains(&target)) {
        return None;
    }
    if !in_use_instance() {
        INSTANCES.set(0);
    }
    INSTANCES.set(INSTANCES.get() + 1);
    if INSTANCES.get() > USE_INSTANCES {
        return None;
    }
    EXPANDING.with_borrow_mut(|stack| stack.push(target));
    let placed = instance_bbox(arena, target, tn, n, s, vp, of);
    EXPANDING.with_borrow_mut(|stack| stack.pop());
    let (b, m) = placed?;
    union_points([[b[0], b[1]], [b[2], b[1]], [b[0], b[3]], [b[2], b[3]]].map(|[x, y]| apply(&m, x, y)).into_iter())
}
// …the instance's: the referenced element's box, and the map from it to the `<use>`'s user space.
fn instance_bbox(arena: &RealmArena, target: NodeId, tn: &NodeData, n: &NodeData, s: Option<&ComputedValues>, vp: [f64; 2], of: Extent) -> Option<([f64; 4], Affine)> {
    // (…a `display: none` referenced element none — but a `<symbol>`, whose UA style is that, as its instance is an `<svg>`)
    let ts = style(arena, target);
    if &*tn.local_name != "symbol" && ts.as_ref().is_some_and(|ts| ts.get_box().clone_display().is_none()) {
        return None;
    }
    let at = translation(attr_length(n, s, "x", vp[0]).unwrap_or(0.0), attr_length(n, s, "y", vp[1]).unwrap_or(0.0));
    let size = |name: &str, basis: f64, own: f64| attr_length(n, s, name, basis).unwrap_or(own);
    match &*tn.local_name {
        "symbol" => {
            let (map, inner) = viewbox_map(tn, size("width", vp[0], vp[0]), size("height", vp[1], vp[1]));
            Some((children_bbox(arena, tn, inner, &map, of)?, at))
        }
        "svg" => {
            let (own, own_vp) = of.zoom.into(arena, target, tn, ts.as_deref(), vp);
            let [x, y, w, h] = inner_viewport(tn, ts.as_deref(), own_vp);
            let (map, inner) = viewbox_map(tn, size("width", vp[0], w), size("height", vp[1], h));
            let m = then(&then(&at, &own), &translation(x, y));
            Some((children_bbox(arena, tn, inner, &map, of)?, m))
        }
        _ => {
            let (own, vp) = of.zoom.into(arena, target, tn, ts.as_deref(), vp);
            Some((bbox_in(arena, target, vp, of)?, then(&at, &own)))
        }
    }
}

// A `<text>`'s: its characters as one line from its first `x` / `y` — the text of every rendered descendant, white
// space collapsed and trimmed (SVG 1.1 §10.15, `xml:space` default) — each stretch measured in the face of the font of
// the element it is in (a `<tspan font-size=30>`'s at 30), as an HTML run is (font.rs `measure_run`, its
// `letter-spacing` and `word-spacing`), the line anchored by `text-anchor` on the side its `direction` starts, and each
// stretch from its ascent above the baseline to its descent below, rounded at its size (Chrome 158: `svg` at 16px
// Liberation Sans from (120, 50) is (120, 36) 24.906 by 17; ` hi  there ` anchored `middle` at 150 with a 2px spacing at
// 20px is 82.719 wide from 108.641; `Hi <tspan font-size=30>there</tspan>` anchored `middle` at 200, 115 at 20px is
// 161.72, 88 76.56 by 33, its `<tspan>` 51.67 by 33). With `part`, an element inside it — a `<tspan>`, an `<a>`, a
// `<textPath>` — the stretches its own characters take. A `<tspan>` placed on its own (its own `x` / `y` / `dx` / `dy`)
// is not modelled: the line is the whole text's. None for no character, or a face not resolved yet.
fn text_bbox(arena: &RealmArena, text: NodeId, part: Option<NodeId>, vp: [f64; 2]) -> Option<[f64; 4]> {
    let line = text_line(arena, text, part, vp)?;
    let mut out: Option<[f64; 4]> = None;
    let mut at = line.left;
    for st in &line.stretches {
        if st.in_part {
            out = union_boxes(out, Some([at, line.y - st.asc, at + st.advance, line.y + st.desc]));
        }
        at += st.advance;
    }
    out
}
// A `<text>`'s line (`text_bbox`): where it starts, its baseline, and each stretch measured — its characters (UTF-16
// code units), its advance, its ascent and descent, and whether it is `part`'s (all of them where none is given).
struct TextLine {
    left: f64,
    y: f64,
    stretches: Vec<MeasuredStretch>,
}
struct MeasuredStretch {
    chars: usize,
    advance: f64,
    asc: f64,
    desc: f64,
    in_part: bool,
}
fn text_line(arena: &RealmArena, text: NodeId, part: Option<NodeId>, vp: [f64; 2]) -> Option<TextLine> {
    use style::properties::longhands::text_anchor::computed_value::T as Anchor;
    const SPACE: u16 = b' ' as u16;
    // A stretch of the line: its characters, the element whose font draws them, and whether it is `part`'s.
    struct Stretch {
        chars: Vec<u16>,
        owner: NodeId,
        in_part: bool,
    }
    // (…each white space character a space, none at the start or after another, across stretches)
    fn gather(arena: &RealmArena, id: NodeId, part: Option<NodeId>, in_part: bool, out: &mut Vec<Stretch>) {
        let Some(n) = arena.get(id) else { return };
        for &c in &n.children {
            let Some(cn) = arena.get(c) else { continue };
            match cn.kind {
                NodeKind::Text => {
                    let mut last = out.iter().rev().find_map(|s| s.chars.last().copied());
                    let mut chars = Vec::new();
                    for &u in &cn.data {
                        let u = if [b'\t', b'\n', b'\r'].iter().any(|&w| u == u16::from(w)) { SPACE } else { u };
                        if u != SPACE || last.is_some_and(|l| l != SPACE) {
                            chars.push(u);
                            last = Some(u);
                        }
                    }
                    if !chars.is_empty() {
                        out.push(Stretch { chars, owner: id, in_part });
                    }
                }
                // (…a `display: none` element's characters, which are not rendered, none of it — nor of what the style
                // system, which does not style inside one, has no style for)
                NodeKind::Element if is_svg(cn) && !NOT_RENDERED.contains(&&*cn.local_name) && rendered_text(arena, c) => {
                    gather(arena, c, part, in_part || Some(c) == part, out);
                }
                _ => {}
            }
        }
    }
    let n = arena.get(text)?;
    let s = style(arena, text)?;
    let mut stretches = Vec::new();
    gather(arena, text, part, part.is_none(), &mut stretches);
    if let Some(last) = stretches.last_mut() {
        if last.chars.last() == Some(&SPACE) {
            last.chars.pop();
        }
    }
    // (…each measured: its advance, and its ascent and descent at its size — whole pixels at the scale it is drawn at,
    // its CTM's (Chrome's "screen font size scaling factor": a 20px text under a viewBox's 2× has an ascent of 18 where
    // the font's is 17.82, a descent of 4.5 where it is 4.32))
    let scale = placed(arena, text, Zoom::Dom).map_or(1.0, |(m, _, _)| ((m[0] * m[0] + m[1] * m[1] + m[2] * m[2] + m[3] * m[3]) / 2.0).sqrt());
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let mut measured = Vec::with_capacity(stretches.len());
    for st in stretches.iter().filter(|st| !st.chars.is_empty()) {
        let os = style(arena, st.owner)?;
        let font = os.get_font();
        let (size, zoom) = (font_size(&os), zoom_of(Some(&os)));
        let face = arena.faces.with(|faces| faces.for_metrics(crate::walk::face_key(font)))?.setting(font);
        let inherited = os.get_inherited_text();
        let (ls, ws) = (crate::walk::spacing(&inherited.letter_spacing.0, &os) / zoom, crate::walk::spacing(&inherited.word_spacing, &os) / zoom);
        let advance = crate::font::with_font(face.handle, |m| m.measure_run(&st.chars, size, ls, ws, 0.0, 0.0, 0.0))?;
        let (asc, desc) = (crate::walk::js_round(face.asc * size * scale) / scale, crate::walk::js_round(face.desc * size * scale) / scale);
        measured.push(MeasuredStretch { chars: st.chars.len(), advance, asc, desc, in_part: st.in_part });
    }
    let width: f64 = measured.iter().map(|m| m.advance).sum();
    let first = |name: &str, basis: f64| {
        let v = n.plain_attr(name).unwrap_or("");
        let first = v.split(|c: char| c == ',' || c.is_ascii_whitespace()).find(|t| !t.is_empty()).unwrap_or("0");
        attr_length_of(first, Some(&s), basis).unwrap_or(0.0)
    };
    let (x, y) = (first("x", vp[0]), first("y", vp[1]));
    let rtl = s.get_inherited_box().direction == style::computed_values::direction::T::Rtl;
    let left = match (s.get_inherited_svg().clone_text_anchor(), rtl) {
        (Anchor::Start, false) | (Anchor::End, true) => x,
        (Anchor::Middle, _) => x - width / 2.0,
        (Anchor::End, false) | (Anchor::Start, true) => x - width,
    };
    Some(TextLine { left, y, stretches: measured })
}
// Whether an element inside a `<text>` renders its characters: styled, and not `display: none`.
pub(crate) fn rendered_text(arena: &RealmArena, id: NodeId) -> bool {
    style(arena, id).is_some_and(|s| arena.get(id).is_some_and(|n| !undisplayed(arena, id, n, Some(&s))))
}
// The `<text>` an SVG element is part of, where it is inside one.
fn text_of(arena: &RealmArena, id: NodeId) -> Option<NodeId> {
    let mut at = arena.get(id)?.parent;
    while let Some(p) = at {
        let n = arena.get(p).filter(|n| is_svg(n))?;
        if &*n.local_name == "text" {
            return Some(p);
        }
        at = n.parent;
    }
    None
}

fn union_points(points: impl Iterator<Item = [f64; 2]>) -> Option<[f64; 4]> {
    let mut out: Option<[f64; 4]> = None;
    for [x, y] in points {
        out = Some(match out {
            Some(o) => [o[0].min(x), o[1].min(y), o[2].max(x), o[3].max(y)],
            None => [x, y, x, y],
        });
    }
    out
}

// An SVG element's client rect: its bounding box under the map to the viewport — the outer `<svg>`'s content box and
// transforms — as `[x, y, w, h]`; None for one outside an outer `<svg>` with a box, or with no geometry.
// (An inner `<svg>`'s is its content's, as a `<g>`'s — Chrome — its viewport mapping its children in `local_bbox`.)
pub(crate) fn client_rect(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    rect_in_viewport(arena, id, false)
}
// …and with `stroke`, its stroke bounding box, where it is stroked, in it.
pub(crate) fn rect_in_viewport(arena: &RealmArena, id: NodeId, stroke: bool) -> Option<[f64; 4]> {
    let outer = outer_svg(arena, id).filter(|&outer| !undisplayed_in(arena, id, outer))?;
    let n = arena.get(id)?;
    let of = if stroke { Extent::STROKED } else { Extent::DRAWN };
    let (m, b) = if &*n.local_name == "svg" {
        let (m, vp) = user_map(arena, n.parent?, outer)?;
        let (own, vp) = into(arena, id, n, style(arena, id).as_deref(), vp);
        (then(&m, &own), bbox_in(arena, id, vp, of)?)
    } else {
        // (…a `<tspan>`'s, an `<a>`'s inside a `<text>`, in the user space of the text it is a stretch of)
        let (m, vp) = user_map(arena, text_of(arena, id).unwrap_or(id), outer)?;
        (m, bbox_in(arena, id, vp, of)?)
    };
    in_viewport(arena, outer, &m, b)
}
// The rectangle `b` of the user space `m` maps to the outer `<svg>` `outer`'s content box, `[left, top, right, bottom]`,
// as the viewport's rectangle around it, `[x, y, w, h]`.
fn in_viewport(arena: &RealmArena, outer: NodeId, m: &Affine, b: [f64; 4]) -> Option<[f64; 4]> {
    let [ox, oy, _, _] = content_box(arena, outer)?;
    let chain = crate::geometry::transform_chain(arena, outer);
    let to_viewport = |[x, y]: [f64; 2]| -> Option<[f64; 2]> {
        let [x, y] = apply(m, x, y);
        match &chain {
            Some(t) => crate::geometry::project(t, x + ox, y + oy),
            None => Some([x + ox, y + oy]),
        }
    };
    let corners = [[b[0], b[1]], [b[2], b[1]], [b[0], b[3]], [b[2], b[3]]];
    let pts: Vec<[f64; 2]> = corners.iter().filter_map(|&p| to_viewport(p)).collect();
    let u = union_points(pts.into_iter())?;
    Some([u[0], u[1], u[2] - u[0], u[3] - u[1]])
}

// The user space of what is in a container of an outer `<svg>`'s content (none in one that renders no children), and the
// viewport's rectangle around what it and the containers it is in leave of that content.
#[derive(Clone, Copy)]
pub(crate) struct Within {
    space: Option<Space>,
    left: Left,
}
// What clips the element `id` inside its outer `<svg>`: each container's `clip-path`, an inner `<svg>`'s viewport — as
// the viewport's rectangle around what all of them leave, each container asked once a measuring pass (`kept`).
pub(crate) fn clip_rect(arena: &RealmArena, id: NodeId, kept: &Clips) -> Left {
    let Some(outer) = outer_svg(arena, id) else { return Left::All };
    let mut containers = Vec::new();
    let mut at = arena.get(id).and_then(|n| n.parent);
    let mut within = loop {
        match at.filter(|&p| p != outer) {
            None if containers.is_empty() => return Left::All,
            None => break Within { space: content_map(arena, outer), left: Left::All },
            Some(p) => match kept.container(p) {
                Some(found) => break found,
                None => containers.push(p),
            },
        }
        at = at.and_then(|p| arena.get(p)).and_then(|n| n.parent);
    };
    for &p in containers.iter().rev() {
        let (space, clips) = container(arena, p, within.space);
        let left = clips.into_iter().fold(within.left, |left, (m, region)| {
            left.meet(region.bounds().and_then(|b| in_viewport(arena, outer, &m, b)).map_or(Left::Nothing, Left::Rect))
        });
        within = Within { space, left };
        kept.keep_container(p, within);
    }
    within.left
}
// …and as regions of the viewport before the transforms of that `<svg>`, with it, nearest first (clip_path.rs
// `group_regions`).
pub(crate) fn clip_regions(arena: &RealmArena, id: NodeId) -> Vec<(NodeId, Region)> {
    let Some((outer, [ox, oy, _, _])) = outer_svg(arena, id).and_then(|outer| Some((outer, content_box(arena, outer)?))) else { return Vec::new() };
    let up = |&at: &NodeId| arena.get(at).and_then(|n| n.parent);
    let containers: Vec<NodeId> = std::iter::successors(up(&id), up).take_while(|&p| p != outer).collect();
    let mut space = content_map(arena, outer);
    let mut out = Vec::new();
    for &p in containers.iter().rev() {
        let (inside, clips) = container(arena, p, space);
        out.extend(clips.into_iter().map(|(m, region)| (outer, region.map(&mapped(then(&translation(ox, oy), &m))))));
        space = inside;
    }
    out.reverse();
    out
}
// The user space of the content of an outer `<svg>`, from its content box.
fn content_map(arena: &RealmArena, outer: NodeId) -> Option<Space> {
    let [_, _, w, h] = content_box(arena, outer)?;
    root_map(arena, outer, w, h)
}
// …of the content of the container `p` of it, `p`'s parent's `space` given, and what `p` clips that content to: each
// region in its own user space, with the map from that. (The one of an element inside a `<text>` — a `<tspan>`, an `<a>` —
// is no container's: it clips nothing nested in it for an observer, as in Firefox.)
fn container(arena: &RealmArena, p: NodeId, space: Option<Space>) -> (Option<Space>, Vec<(Affine, Region)>) {
    let mut clips = Vec::new();
    let (Some((m, vp)), Some(n)) = (space, arena.get(p)) else { return (None, clips) };
    let styles = crate::style::element_styles(arena, p);
    let s = borrowed(&styles);
    let (own, vp) = into(arena, p, n, s, vp);
    let m = then(&m, &own);
    clips.extend(clip_region(arena, p, s, vp).map(|region| (m, region)));
    if &*n.local_name == "svg" && s.is_none_or(|s| s.get_box().overflow_x != style::computed_values::overflow_x::T::Visible) {
        clips.push((m, Region::Fill(Shape::Rect(inner_viewport(n, s, vp)).rings(), false)));
    }
    (Some(content_space(n, s, (m, vp))).filter(|_| renders_children(n)), clips)
}

// The graphics elements under the viewport point (x, y) inside the outer `<svg>` `svg`, topmost — the last in tree order —
// first (no container: Chrome and Firefox), and with them each `<foreignObject>` that may be, whose place among them its
// boxes, hit as the page's are, take: rendered (not in a resource, shown, not inert), in its parent `<svg>`s'
// viewports (an inner one clips to its own, `overflow` not visible), and taking the point by its `pointer-events`
// (`visiblePainted` initially: its fill where it has one, its stroke where it has one, visible). None of them for the
// `<svg>`'s own background. The map down is carried along the walk, each element's transform taken once.
pub(crate) fn hit(arena: &RealmArena, svg: NodeId, x: f64, y: f64) -> Vec<NodeId> {
    hit_in(arena, svg, x, y).unwrap_or_default()
}
fn hit_in(arena: &RealmArena, svg: NodeId, x: f64, y: f64) -> Option<Vec<NodeId>> {
    let [ox, oy, w, h] = content_box(arena, svg)?;
    let (px, py) = match crate::geometry::transform_chain(arena, svg) {
        Some(t) => {
            let inv = crate::geometry::inverse_homography(&t)?;
            let [ux, uy] = crate::geometry::project(&inv, x, y)?;
            (ux - ox, uy - oy)
        }
        None => (x - ox, y - oy),
    };
    // (…none past the edges the `<svg>` clips its content to)
    let clip = arena.get(svg).and_then(|n| crate::geometry::laid(arena, n)).map_or(0, |b| b.clip);
    let past = |axis: u8, p: f64, size: f64| clip & axis != 0 && !(0.0..size).contains(&p);
    if past(crate::layout::CLIP_X, px, w) || past(crate::layout::CLIP_Y, py, h) {
        return None;
    }
    let (root_map, root_vp) = root_map(arena, svg, w, h)?;
    let mut found = Vec::new();
    let mut stack: Vec<(NodeId, Affine, [f64; 2])> = arena.get(svg)?.children.iter().rev().map(|&c| (c, root_map, root_vp)).collect();
    while let Some((id, parent_map, vp)) = stack.pop() {
        let Some(n) = arena.get(id).filter(|n| is_svg(n)) else { continue };
        if NOT_RENDERED.contains(&&*n.local_name) {
            continue;
        }
        let styles = crate::style::element_styles(arena, id);
        let s = borrowed(&styles);
        if s.is_some_and(|s| s.get_box().clone_display().is_none()) {
            continue;
        }
        let (own, vp) = into(arena, id, n, s, vp);
        let m = then(&parent_map, &own);
        // (…nor anything of one its `clip-path` leaves nothing of there)
        if s.is_some_and(|s| crate::clip_path::clips(s)) && !invert(&m).is_some_and(|inv| clip_leaves(arena, id, s, apply(&inv, px, py), vp)) {
            continue;
        }
        if renders_children(n) {
            if &*n.local_name == "svg" {
                let [vx, vy, vw, vh] = inner_viewport(n, s, vp);
                let clips = s.is_none_or(|s| s.get_box().overflow_x != style::computed_values::overflow_x::T::Visible);
                let inside = invert(&m).map(|inv| apply(&inv, px, py)).is_some_and(|[ux, uy]| ux >= vx && ux <= vx + vw && uy >= vy && uy <= vy + vh);
                if clips && !inside {
                    continue;
                }
            }
            let (map, child_vp) = content_space(n, s, (m, vp));
            for &c in n.children.iter().rev() {
                stack.push((c, map, child_vp));
            }
            continue;
        }
        if is_foreign_object(n) {
            found.push(id);
            continue;
        }
        let Some(sh) = shape(n, s, vp) else { continue };
        let Some([ux, uy]) = invert(&m).map(|inv| apply(&inv, px, py)) else { continue };
        if takes_point(s, &sh, ux, uy, vp) && !arena.is_inert(id) {
            found.push(id);
        }
    }
    // (…what else leaves one unrendered asked of these few)
    found.retain(|&id| !undisplayed_in(arena, id, svg));
    found.reverse();
    Some(found)
}

// Whether the `clip-path` of the SVG element `id` leaves the point `p` of its user space: its reference boxes its
// geometry's and its viewport's (CSS Masking 1 §5.1) — each, and the point, multiplied by its zoom as the shape's lengths
// are.
fn clip_leaves(arena: &RealmArena, id: NodeId, s: Option<&ComputedValues>, p: [f64; 2], vp: [f64; 2]) -> bool {
    use style::values::generics::basic_shape::{ShapeBox, ShapeGeometryBox as Reference};
    let Some(s) = s else { return true };
    let zoom = zoom_of(Some(s));
    let boxed = |b: Option<[f64; 4]>| b.map_or([0.0; 4], |[x0, y0, x1, y1]| [x0, y0, x1 - x0, y1 - y0]);
    let reference = |of: Reference| {
        let rect = match of {
            Reference::StrokeBox | Reference::ShapeBox(ShapeBox::BorderBox | ShapeBox::MarginBox) => boxed(bbox_in(arena, id, vp, Extent::STROKED)),
            Reference::ViewBox => [0.0, 0.0, vp[0], vp[1]],
            _ => boxed(local_bbox(arena, id, vp)),
        };
        (rect.map(|v| v * zoom), [[0.0; 2]; 4])
    };
    crate::clip_path::path_leaves(arena, id, &s.get_svg().clip_path, reference, p.map(|v| v * zoom), |clip| {
        clip_path_holds(arena, clip, p, || boxed(local_bbox(arena, id, vp)))
    })
}
// Whether the `<clipPath>` `clip` leaves the point `p` of what refers to it, whose user space `p` is in and whose
// bounding box is `bbox`, asked only where it is read (CSS Masking 1 §6.2; its percentages of the viewport it is
// itself in): inside one of its children — a shape's fill by its `clip-rule`, a text's box, or the one a `<use>` of it
// names — each clipped by its own `clip-path`, as the `<clipPath>` is by its. One that comes back to itself clips
// nothing. Its content is never rendered, and styled as a `<use>`'s instance is (`instance_style`).
pub(crate) fn clip_path_holds(arena: &RealmArena, clip: NodeId, p: [f64; 2], bbox: impl Fn() -> [f64; 4]) -> bool {
    if EXPANDING.with_borrow(|stack| stack.contains(&clip)) {
        return true;
    }
    EXPANDING.with_borrow_mut(|stack| stack.push(clip));
    let holds = clip_content_holds(arena, clip, p, bbox);
    EXPANDING.with_borrow_mut(|stack| stack.pop());
    holds
}
fn clip_content_holds(arena: &RealmArena, clip: NodeId, p: [f64; 2], bbox: impl Fn() -> [f64; 4]) -> bool {
    let Some(n) = arena.get(clip) else { return true };
    let vp = clip_viewport(arena, clip, &bbox);
    let s = style(arena, clip);
    if !clip_leaves(arena, clip, s.as_deref(), p, vp) {
        return false;
    }
    let Some(inverse) = invert(&element_transform(arena, clip, n, s.as_deref(), vp)) else { return false };
    let p = apply(&inverse, p[0], p[1]);
    let p = if n.plain_attr("clipPathUnits") == Some("objectBoundingBox") {
        let [x, y, w, h] = bbox();
        if w <= 0.0 || h <= 0.0 {
            return false;
        }
        [(p[0] - x) / w, (p[1] - y) / h]
    } else {
        p
    };
    n.children.iter().any(|&c| clip_child_holds(arena, c, p, vp))
}
// The viewport the percentages of a `<clipPath>`'s content are of: its own — for one in none, its `<svg>` of
// `display: none`, the size of what refers to it.
fn clip_viewport(arena: &RealmArena, clip: NodeId, bbox: impl Fn() -> [f64; 4]) -> [f64; 2] {
    placed(arena, clip, Zoom::Drawn).map_or_else(
        || {
            let [_, _, w, h] = bbox();
            [w, h]
        },
        |(_, _, vp)| vp,
    )
}
fn invisible(s: &ComputedValues) -> bool {
    s.get_inherited_box().visibility != style::computed_values::visibility::T::Visible
}
fn clip_child_holds(arena: &RealmArena, id: NodeId, p: [f64; 2], vp: [f64; 2]) -> bool {
    let Some(n) = arena.get(id).filter(|n| is_svg(n)) else { return false };
    let s = style(arena, id);
    let s = s.as_deref();
    if undisplayed(arena, id, n, s) || s.is_some_and(invisible) {
        return false;
    }
    let (own, vp) = into(arena, id, n, s, vp);
    let Some(inverse) = invert(&own) else { return false };
    let p = apply(&inverse, p[0], p[1]);
    let inside = match &*n.local_name {
        "use" => {
            let at = |name: &str, basis: f64| attr_length(n, s, name, basis).unwrap_or(0.0);
            // (…a shape or a text: a `<use>` of anything else is none of a clip's)
            use_target(arena, id, n)
                .filter(|&t| arena.get(t).is_some_and(|t| &*t.local_name != "use"))
                .is_some_and(|t| clip_child_holds(arena, t, [p[0] - at("x", vp[0]), p[1] - at("y", vp[1])], vp))
        }
        "text" => local_bbox(arena, id, vp).is_some_and(|[x0, y0, x1, y1]| p[0] >= x0 && p[0] < x1 && p[1] >= y0 && p[1] < y1),
        // (…neither of which is a shape or a text: Chrome and Firefox clip everything away)
        "image" | "foreignObject" => false,
        _ => shape(n, s, vp).is_some_and(|sh| {
            let evenodd = s.is_some_and(|s| s.get_inherited_svg().clip_rule == style::values::generics::basic_shape::FillRule::Evenodd);
            sh.holds(p, !evenodd)
        }),
    };
    inside && clip_leaves(arena, id, s, p, vp)
}

// The region the `clip-path` of the SVG element `id` leaves in its user space — what `clip_leaves` asks of a point, as
// rings — or None where it clips nothing.
fn clip_region(arena: &RealmArena, id: NodeId, s: Option<&ComputedValues>, vp: [f64; 2]) -> Option<Region> {
    use style::values::generics::basic_shape::{ShapeBox, ShapeGeometryBox as Reference};
    let s = s.filter(|s| crate::clip_path::clips(s))?;
    let zoom = zoom_of(Some(s));
    let boxed = |b: Option<[f64; 4]>| b.map_or([0.0; 4], |[x0, y0, x1, y1]| [x0, y0, x1 - x0, y1 - y0]);
    let reference = |of: Reference| {
        let rect = match of {
            Reference::StrokeBox | Reference::ShapeBox(ShapeBox::BorderBox | ShapeBox::MarginBox) => boxed(bbox_in(arena, id, vp, Extent::STROKED)),
            Reference::ViewBox => [0.0, 0.0, vp[0], vp[1]],
            _ => boxed(local_bbox(arena, id, vp)),
        };
        (rect.map(|v| v * zoom), [[0.0; 2]; 4])
    };
    let region_of = |clip| clip_path_region(arena, clip, || boxed(local_bbox(arena, id, vp))).map(&|(x, y)| (x * zoom, y * zoom));
    crate::clip_path::path_region(arena, id, &s.get_svg().clip_path, reference, region_of).map(|r| r.map(&|(x, y)| (x / zoom, y / zoom)))
}
// The region the `<clipPath>` `clip` leaves of what refers to it, in that user space — what `clip_path_holds` asks of a
// point, as rings: its children's regions, each under its transform and its own `clip-path`, all of it under the
// `<clipPath>`'s transform, units and `clip-path`. One that comes back to itself clips nothing.
pub(crate) fn clip_path_region(arena: &RealmArena, clip: NodeId, bbox: impl Fn() -> [f64; 4]) -> Region {
    if EXPANDING.with_borrow(|stack| stack.contains(&clip)) {
        return Region::All(Vec::new());
    }
    EXPANDING.with_borrow_mut(|stack| stack.push(clip));
    let region = clip_content_region(arena, clip, bbox);
    EXPANDING.with_borrow_mut(|stack| stack.pop());
    region
}
fn clip_content_region(arena: &RealmArena, clip: NodeId, bbox: impl Fn() -> [f64; 4]) -> Region {
    let nothing = || Region::Any(Vec::new());
    let Some(n) = arena.get(clip) else { return Region::All(Vec::new()) };
    let vp = clip_viewport(arena, clip, &bbox);
    let s = style(arena, clip);
    let units = if n.plain_attr("clipPathUnits") == Some("objectBoundingBox") {
        let [x, y, w, h] = bbox();
        if w <= 0.0 || h <= 0.0 {
            return nothing();
        }
        [w, 0.0, 0.0, h, x, y]
    } else {
        IDENTITY
    };
    let m = element_transform(arena, clip, n, s.as_deref(), vp);
    if invert(&m).is_none() {
        return nothing();
    }
    let m = then(&m, &units);
    let children = Region::Any(n.children.iter().filter_map(|&c| clip_child_region(arena, c, vp)).map(|r| r.map(&mapped(m))).collect());
    match clip_region(arena, clip, s.as_deref(), vp) {
        Some(own) => Region::All(vec![own, children]),
        None => children,
    }
}
// …one child's, in the `<clipPath>`'s user space: None for one that adds nothing.
fn clip_child_region(arena: &RealmArena, id: NodeId, vp: [f64; 2]) -> Option<Region> {
    let n = arena.get(id).filter(|n| is_svg(n))?;
    let s = style(arena, id);
    let s = s.as_deref();
    if undisplayed(arena, id, n, s) || s.is_some_and(invisible) {
        return None;
    }
    let (m, vp) = into(arena, id, n, s, vp);
    invert(&m)?;
    let inside = match &*n.local_name {
        "use" => {
            let at = |name: &str, basis: f64| attr_length(n, s, name, basis).unwrap_or(0.0);
            let (x, y) = (at("x", vp[0]), at("y", vp[1]));
            let target = use_target(arena, id, n).filter(|&t| arena.get(t).is_some_and(|t| &*t.local_name != "use"))?;
            clip_child_region(arena, target, vp)?.map(&|(px, py)| (px + x, py + y))
        }
        "text" => {
            let [x0, y0, x1, y1] = local_bbox(arena, id, vp)?;
            Region::Fill(Shape::Rect([x0, y0, x1 - x0, y1 - y0]).rings(), false)
        }
        "image" | "foreignObject" => return None,
        _ => {
            let evenodd = s.is_some_and(|s| s.get_inherited_svg().clip_rule == style::values::generics::basic_shape::FillRule::Evenodd);
            Region::Fill(shape(n, s, vp)?.rings(), evenodd)
        }
    };
    let region = match clip_region(arena, id, s, vp) {
        Some(own) => Region::All(vec![inside, own]),
        None => inside,
    };
    Some(region.map(&mapped(m)))
}

// Whether a shape takes the point (ux, uy) of its user space, by its `pointer-events`: its fill area and its stroke
// area, each where it is painted (`visiblePainted`, `painted`), or whatever its paint (`visibleFill`, `fill`, …);
// visible or not as the value asks; none for `none`.
fn takes_point(s: Option<&ComputedValues>, sh: &Shape, ux: f64, uy: f64, vp: [f64; 2]) -> bool {
    use style::computed_values::pointer_events::T as PE;
    use style::values::generics::svg::GenericSVGPaintKind as Paint;
    let Some(s) = s else { return in_fill(sh, ux, uy, true) };
    let visible = s.get_inherited_box().visibility == style::computed_values::visibility::T::Visible;
    let svg = s.get_inherited_svg();
    let fill_painted = !matches!(svg.fill.kind, Paint::None);
    let stroke_painted = !matches!(svg.stroke.kind, Paint::None);
    let (needs_visible, fill, stroke) = match s.get_inherited_ui().pointer_events {
        PE::None => return false,
        PE::Auto | PE::Visiblepainted => (true, fill_painted, stroke_painted),
        PE::Visiblefill => (true, true, false),
        PE::Visiblestroke => (true, false, true),
        PE::Visible => (true, true, true),
        PE::Painted => (false, fill_painted, stroke_painted),
        PE::Fill => (false, true, false),
        PE::Stroke => (false, false, true),
        PE::All => (false, true, true),
    };
    if needs_visible && !visible {
        return false;
    }
    let half = half_stroke(s, vp);
    let nonzero = !matches!(svg.fill_rule, style::values::generics::basic_shape::FillRule::Evenodd);
    // (…none outside its bounding box, grown by the stroke it takes: a path's edges are not walked for those)
    let margin = if stroke { half.max(0.0) } else { 0.0 } + 1e-6;
    if shape_bbox(sh).is_some_and(|[x0, y0, x1, y1]| ux < x0 - margin || ux > x1 + margin || uy < y0 - margin || uy > y1 + margin) {
        return false;
    }
    (fill && in_fill(sh, ux, uy, nonzero)) || (stroke && half > 0.0 && in_stroke(sh, ux, uy, half))
}
// Half a shape's `stroke-width` (its initial 1's where it is a context value), its percentage of the viewport's diagonal.
pub(crate) fn half_stroke(s: &ComputedValues, vp: [f64; 2]) -> f64 {
    match &s.get_inherited_svg().stroke_width {
        style::values::generics::svg::GenericSVGLength::LengthPercentage(lp) => px(&lp.0, diagonal(vp), zoom_of(Some(s))) / 2.0,
        _ => 0.5,
    }
}
// Whether the point is in the shape's fill, its edges in it as Chrome has it.
fn in_fill(sh: &Shape, x: f64, y: f64, nonzero: bool) -> bool {
    match sh {
        Shape::Rect([rx, ry, w, h]) => x >= *rx && x <= rx + w && y >= *ry && y <= ry + h,
        Shape::Ellipse(_) => sh.holds([x, y], nonzero),
        Shape::Path(..) => in_stroke(sh, x, y, 1e-6) || sh.holds([x, y], nonzero),
    }
}
fn cross(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (p[1] - a[1]) - (p[0] - a[0]) * (b[1] - a[1])
}
fn in_stroke(sh: &Shape, x: f64, y: f64, half: f64) -> bool {
    match sh {
        Shape::Rect([rx, ry, w, h]) => {
            let outside = x < rx - half || x > rx + w + half || y < ry - half || y > ry + h + half;
            let inside = x > rx + half && x < rx + w - half && y > ry + half && y < ry + h - half;
            !outside && !inside
        }
        Shape::Ellipse([cx, cy, rx, ry]) => {
            if *rx <= 0.0 || *ry <= 0.0 {
                return false;
            }
            let r = ((x - cx) / rx).hypot((y - cy) / ry);
            (r - 1.0).abs() * rx.min(*ry) <= half
        }
        Shape::Path(subpaths, _) => subpaths.iter().any(|(pts, closed)| {
            let n = pts.len();
            let edges = if *closed { n } else { n.saturating_sub(1) };
            (0..edges).any(|i| distance_to_segment([x, y], pts[i], pts[(i + 1) % n]) <= half)
        }),
    }
}
fn distance_to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 { 0.0 } else { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0) };
    (p[0] - (a[0] + t * dx)).hypot(p[1] - (a[1] + t * dy))
}

// ── path data (SVG 2 §9.3) ──────────────────────────────────────────────────────────────────────────────────────────
struct Scanner<'a> {
    s: &'a [u8],
    i: usize,
}
impl Scanner<'_> {
    fn skip(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\t' | b'\n' | b'\r' | 0x0C | b',') {
            self.i += 1;
        }
    }
    fn number(&mut self) -> Option<f64> {
        self.skip();
        let start = self.i;
        let s = self.s;
        let mut i = self.i;
        if i < s.len() && matches!(s[i], b'+' | b'-') {
            i += 1;
        }
        let digits = |i: &mut usize| {
            let from = *i;
            while *i < s.len() && s[*i].is_ascii_digit() {
                *i += 1;
            }
            *i > from
        };
        let mut any = digits(&mut i);
        if i < s.len() && s[i] == b'.' {
            i += 1;
            any |= digits(&mut i);
        }
        if !any {
            return None;
        }
        if i < s.len() && matches!(s[i], b'e' | b'E') {
            let mut j = i + 1;
            if j < s.len() && matches!(s[j], b'+' | b'-') {
                j += 1;
            }
            if digits(&mut j) {
                i = j;
            }
        }
        self.i = i;
        std::str::from_utf8(&s[start..i]).ok()?.parse().ok()
    }
    // …an arc's flag: a single `0` or `1`.
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let f = match self.s.get(self.i)? {
            b'0' => false,
            b'1' => true,
            _ => return None,
        };
        self.i += 1;
        Some(f)
    }
    fn command(&mut self) -> Option<u8> {
        self.skip();
        let c = *self.s.get(self.i)?;
        c.is_ascii_alphabetic().then(|| {
            self.i += 1;
            c
        })
    }
}

// A path's segments in absolute coordinates, each from the end of the one before.
#[derive(Clone, Copy)]
enum Seg {
    Move([f64; 2]),
    Line([f64; 2]),
    Cubic([f64; 2], [f64; 2], [f64; 2]),
    Quad([f64; 2], [f64; 2]),
    // An arc's centre parameterization: its centre, radii, x-axis rotation's sine and cosine, start angle and sweep.
    Arc([f64; 2], [f64; 2], [f64; 2], f64, f64, [f64; 2]),
    Close,
}
// The segments of path data, as far as it parses (an error ends the path where it stands).
fn segments(d: &str) -> Vec<Seg> {
    let mut scan = Scanner { s: d.as_bytes(), i: 0 };
    let mut out = Vec::new();
    let (mut cur, mut start) = ([0.0, 0.0], [0.0, 0.0]);
    let mut last_ctrl: Option<(u8, [f64; 2])> = None;
    let Some(mut cmd) = scan.command() else { return out };
    loop {
        let rel = cmd.is_ascii_lowercase();
        let off = |p: [f64; 2], cur: [f64; 2]| if rel { [p[0] + cur[0], p[1] + cur[1]] } else { p };
        let upper = cmd.to_ascii_uppercase();
        let pair = |scan: &mut Scanner<'_>| -> Option<[f64; 2]> { Some([scan.number()?, scan.number()?]) };
        let seg = match upper {
            b'Z' => {
                cur = start;
                Some(Seg::Close)
            }
            b'M' => pair(&mut scan).map(|p| {
                let p = off(p, cur);
                start = p;
                cmd = if rel { b'l' } else { b'L' };
                Seg::Move(p)
            }),
            b'L' => pair(&mut scan).map(|p| Seg::Line(off(p, cur))),
            b'H' => scan.number().map(|v| Seg::Line([if rel { cur[0] + v } else { v }, cur[1]])),
            b'V' => scan.number().map(|v| Seg::Line([cur[0], if rel { cur[1] + v } else { v }])),
            b'C' => match (pair(&mut scan), pair(&mut scan), pair(&mut scan)) {
                (Some(c1), Some(c2), Some(p)) => Some(Seg::Cubic(off(c1, cur), off(c2, cur), off(p, cur))),
                _ => None,
            },
            b'S' => match (pair(&mut scan), pair(&mut scan)) {
                (Some(c2), Some(p)) => {
                    let c1 = match last_ctrl {
                        Some((b'C', c)) => [2.0 * cur[0] - c[0], 2.0 * cur[1] - c[1]],
                        _ => cur,
                    };
                    Some(Seg::Cubic(c1, off(c2, cur), off(p, cur)))
                }
                _ => None,
            },
            b'Q' => match (pair(&mut scan), pair(&mut scan)) {
                (Some(c), Some(p)) => Some(Seg::Quad(off(c, cur), off(p, cur))),
                _ => None,
            },
            b'T' => pair(&mut scan).map(|p| {
                let c = match last_ctrl {
                    Some((b'Q', c)) => [2.0 * cur[0] - c[0], 2.0 * cur[1] - c[1]],
                    _ => cur,
                };
                Seg::Quad(c, off(p, cur))
            }),
            b'A' => {
                let args = (scan.number(), scan.number(), scan.number(), scan.flag(), scan.flag(), pair(&mut scan));
                match args {
                    (Some(rx), Some(ry), Some(rot), Some(large), Some(sweep), Some(p)) => {
                        let p = off(p, cur);
                        Some(arc_center(cur, rx.abs(), ry.abs(), rot, large, sweep, p).unwrap_or(Seg::Line(p)))
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let Some(seg) = seg else { break };
        last_ctrl = match seg {
            Seg::Cubic(_, c2, _) => Some((b'C', c2)),
            Seg::Quad(c, _) => Some((b'Q', c)),
            _ => None,
        };
        cur = end_of(&seg).unwrap_or(cur);
        out.push(seg);
        // (…the same command again where numbers follow, or the next)
        let save = scan.i;
        if upper != b'Z' && scan.number().is_some() {
            scan.i = save;
            continue;
        }
        scan.i = save;
        match scan.command() {
            Some(c) => cmd = c,
            None => break,
        }
    }
    out
}
fn end_of(seg: &Seg) -> Option<[f64; 2]> {
    match *seg {
        Seg::Move(p) | Seg::Line(p) | Seg::Cubic(_, _, p) | Seg::Quad(_, p) | Seg::Arc(_, _, _, _, _, p) => Some(p),
        Seg::Close => None,
    }
}
// (SVG 2 Appendix B.2.4: the endpoint parameterization converted to the centre one, the radii scaled up where too
// small; none for a degenerate arc, a line then)
fn arc_center(p0: [f64; 2], mut rx: f64, mut ry: f64, rot: f64, large: bool, sweep: bool, p1: [f64; 2]) -> Option<Seg> {
    if rx == 0.0 || ry == 0.0 || p0 == p1 {
        return None;
    }
    let (s, c) = rot.to_radians().sin_cos();
    let (dx, dy) = ((p0[0] - p1[0]) / 2.0, (p0[1] - p1[1]) / 2.0);
    let (x1, y1) = (c * dx + s * dy, -s * dx + c * dy);
    let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lambda > 1.0 {
        rx *= lambda.sqrt();
        ry *= lambda.sqrt();
    }
    let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut k = if den == 0.0 { 0.0 } else { (num / den).max(0.0).sqrt() };
    if large == sweep {
        k = -k;
    }
    let (cx1, cy1) = (k * rx * y1 / ry, -k * ry * x1 / rx);
    let centre = [c * cx1 - s * cy1 + (p0[0] + p1[0]) / 2.0, s * cx1 + c * cy1 + (p0[1] + p1[1]) / 2.0];
    let theta1 = ((y1 - cy1) / ry).atan2((x1 - cx1) / rx);
    let theta2 = ((-y1 - cy1) / ry).atan2((-x1 - cx1) / rx);
    let tau = std::f64::consts::TAU;
    let mut delta = (theta2 - theta1).rem_euclid(tau);
    if !sweep && delta > 0.0 {
        delta -= tau;
    }
    Some(Seg::Arc(centre, [rx, ry], [s, c], theta1, delta, p1))
}
fn arc_point(centre: [f64; 2], r: [f64; 2], [s, c]: [f64; 2], t: f64) -> [f64; 2] {
    let (st, ct) = t.sin_cos();
    [centre[0] + r[0] * ct * c - r[1] * st * s, centre[1] + r[0] * ct * s + r[1] * st * c]
}

// A path's bounding box: its points and its curves' extremes — a cubic's and a quadratic's at their derivative's roots,
// an arc's at its ellipse's axis points within the sweep.
fn bbox_of(segs: &[Seg]) -> Option<[f64; 4]> {
    let mut pts: Vec<[f64; 2]> = Vec::new();
    let mut cur = [0.0, 0.0];
    let mut start = cur;
    for seg in segs {
        match *seg {
            Seg::Move(p) => {
                start = p;
                pts.push(p);
            }
            Seg::Line(p) => pts.push(p),
            Seg::Cubic(c1, c2, p) => {
                cubic_extremes(&mut pts, cur, c1, c2, p);
                pts.push(p);
            }
            Seg::Quad(c, p) => {
                quad_extremes(&mut pts, cur, c, p);
                pts.push(p);
            }
            Seg::Arc(centre, r, sc, theta1, delta, p) => {
                let [s, c] = sc;
                for base in [(-r[1] * s).atan2(r[0] * c), (r[1] * c).atan2(r[0] * s)] {
                    for k in -2..=2 {
                        let t = base + f64::from(k) * std::f64::consts::PI;
                        let tau = std::f64::consts::TAU;
                        let rel = if delta >= 0.0 { (t - theta1).rem_euclid(tau) } else { (theta1 - t).rem_euclid(tau) };
                        if rel > 0.0 && rel < delta.abs() {
                            pts.push(arc_point(centre, r, sc, t));
                        }
                    }
                }
                pts.push(p);
            }
            Seg::Close => {}
        }
        cur = end_of(seg).unwrap_or(start);
    }
    union_points(pts.into_iter())
}
// …and its subpaths as polylines, each curve in 16 steps, an arc in steps of its sweep.
fn flatten(segs: &[Seg]) -> Vec<(Vec<[f64; 2]>, bool)> {
    flatten_in(segs, 16)
}
// …in `steps` steps each.
fn flatten_in(segs: &[Seg], steps: usize) -> Vec<(Vec<[f64; 2]>, bool)> {
    let mut out: Vec<(Vec<[f64; 2]>, bool)> = Vec::new();
    let mut cur = [0.0, 0.0];
    for seg in segs {
        if !matches!(seg, Seg::Move(_) | Seg::Close) && out.last().is_none_or(|(_, closed)| *closed) {
            out.push((vec![cur], false));
        }
        match *seg {
            Seg::Move(p) => out.push((vec![p], false)),
            Seg::Line(p) => out.last_mut().unwrap().0.push(p),
            Seg::Cubic(c1, c2, p) => {
                let p0 = cur;
                let poly = &mut out.last_mut().unwrap().0;
                for i in 1..=steps {
                    let t = i as f64 / steps as f64;
                    let u = 1.0 - t;
                    let at = |k: usize| u * u * u * p0[k] + 3.0 * u * u * t * c1[k] + 3.0 * u * t * t * c2[k] + t * t * t * p[k];
                    poly.push([at(0), at(1)]);
                }
            }
            Seg::Quad(c, p) => {
                let p0 = cur;
                let poly = &mut out.last_mut().unwrap().0;
                for i in 1..=steps {
                    let t = i as f64 / steps as f64;
                    let u = 1.0 - t;
                    let at = |k: usize| u * u * p0[k] + 2.0 * u * t * c[k] + t * t * p[k];
                    poly.push([at(0), at(1)]);
                }
            }
            Seg::Arc(centre, r, sc, theta1, delta, p) => {
                let poly = &mut out.last_mut().unwrap().0;
                for i in 1..steps {
                    poly.push(arc_point(centre, r, sc, theta1 + delta * i as f64 / steps as f64));
                }
                poly.push(p);
            }
            Seg::Close => {
                if let Some(last) = out.last_mut() {
                    last.1 = true;
                    cur = last.0[0];
                }
                continue;
            }
        }
        cur = end_of(seg).unwrap_or(cur);
    }
    out
}
fn cubic_extremes(pts: &mut Vec<[f64; 2]>, p0: [f64; 2], p1: [f64; 2], p2: [f64; 2], p3: [f64; 2]) {
    let at = |t: f64, k: usize| {
        let u = 1.0 - t;
        u * u * u * p0[k] + 3.0 * u * u * t * p1[k] + 3.0 * u * t * t * p2[k] + t * t * t * p3[k]
    };
    for k in 0..2 {
        // B'(t)/3 = a t² + b t + c
        let a = -p0[k] + 3.0 * p1[k] - 3.0 * p2[k] + p3[k];
        let b = 2.0 * (p0[k] - 2.0 * p1[k] + p2[k]);
        let c = p1[k] - p0[k];
        let mut roots = Vec::new();
        if a.abs() < 1e-12 {
            if b.abs() > 1e-12 {
                roots.push(-c / b);
            }
        } else {
            let disc = b * b - 4.0 * a * c;
            if disc >= 0.0 {
                let s = disc.sqrt();
                roots.push((-b + s) / (2.0 * a));
                roots.push((-b - s) / (2.0 * a));
            }
        }
        for t in roots.into_iter().filter(|t| *t > 0.0 && *t < 1.0) {
            pts.push([at(t, 0), at(t, 1)]);
        }
    }
}
fn quad_extremes(pts: &mut Vec<[f64; 2]>, p0: [f64; 2], p1: [f64; 2], p2: [f64; 2]) {
    for k in 0..2 {
        let den = p0[k] - 2.0 * p1[k] + p2[k];
        if den.abs() > 1e-12 {
            let t = (p0[k] - p1[k]) / den;
            if t > 0.0 && t < 1.0 {
                let u = 1.0 - t;
                let at = |j: usize| u * u * p0[j] + 2.0 * u * t * p1[j] + t * t * p2[j];
                pts.push([at(0), at(1)]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path_bbox(d: &str) -> Option<[f64; 4]> {
        bbox_of(&segments(d))
    }

    #[test]
    fn path_boxes() {
        assert_eq!(path_bbox("M0 40 L10 40 L10 48 Z"), Some([0.0, 40.0, 10.0, 48.0]));
        assert_eq!(path_bbox("m1 1h4v2h-4z"), Some([1.0, 1.0, 5.0, 3.0]));
        // (a cubic bulging past its endpoints: extreme y at t = 0.5 is 0.75 · 4)
        let b = path_bbox("M0 0 C0 4 10 4 10 0").unwrap();
        assert!((b[3] - 3.0).abs() < 1e-9, "{b:?}");
        // (a half circle, radius 5, from (0,5) to (10,5) through (5,0) — sweep 1 is clockwise in SVG's y-down space)
        let a = path_bbox("M0 5 A5 5 0 0 1 10 5").unwrap();
        assert!((a[1] - 0.0).abs() < 1e-9 && (a[3] - 5.0).abs() < 1e-9, "{a:?}");
        assert_eq!(numbers("0,0 10 -5e1"), vec![0.0, 0.0, 10.0, -50.0]);
    }

    #[test]
    fn path_hits() {
        let square = Shape::Path(std::rc::Rc::new(flatten(&segments("M0 0 H10 V10 H0 Z"))), None);
        assert!(in_fill(&square, 5.0, 5.0, true));
        assert!(!in_fill(&square, 15.0, 5.0, true));
        assert!(in_stroke(&square, 10.2, 5.0, 0.5));
        assert!(!in_stroke(&square, 5.0, 5.0, 0.5));
        // (a stroke-only zig-zag: on its line, not in its hull)
        let zig = Shape::Path(std::rc::Rc::new(flatten(&segments("M4 6h16M4 12h16"))), None);
        assert!(in_stroke(&zig, 10.0, 6.4, 1.0));
        assert!(!in_stroke(&zig, 10.0, 9.0, 1.0));
    }

    #[test]
    fn rounded_rects() {
        let rounded = |n: &NodeData, r: [f64; 4]| corner_radii(n, None, r, [0.0, 0.0]).map(|c| rounded_segments(r, [c; 4]));
        let mut n = NodeData::of_kind(NodeKind::Element, Vec::new());
        n.attributes = vec![("rx".into(), "10".into())];
        // (`ry` auto is `rx`: two straights of 80, two of 30, and a whole ellipse of radius 10 at the corners)
        let segs = rounded(&n, [0.0, 0.0, 100.0, 50.0]).unwrap();
        let outline = flatten_in(&segs, LENGTH_STEPS);
        let length: f64 = legs(&outline).map(|(a, b)| (b[0] - a[0]).hypot(b[1] - a[1])).sum();
        assert!((length - (220.0 + std::f64::consts::TAU * 10.0)).abs() < 1e-3, "{length}");
        let rect = Shape::Path(std::rc::Rc::new(flatten(&segs)), None);
        assert!(!in_fill(&rect, 1.0, 1.0, true));
        assert!(in_fill(&rect, 5.0, 25.0, true));
        // (radii at most half a side: an `rx` of 80 on a 100-wide rect is 50; none on a rect of no width)
        n.attributes = vec![("rx".into(), "80".into()), ("ry".into(), "5".into())];
        assert!(matches!(rounded(&n, [0.0, 0.0, 100.0, 50.0]).unwrap()[1], Seg::Line([50.0, 0.0])));
        assert!(rounded(&n, [0.0, 0.0, 0.0, 50.0]).is_none());
    }

    #[test]
    fn transforms_and_viewboxes() {
        let mut n = NodeData::of_kind(NodeKind::Element, Vec::new());
        n.attributes = vec![("transform".into(), "translate(10, 5) scale(2)".into())];
        assert_eq!(apply(&transform_attr(&n), 1.0, 1.0), [12.0, 7.0]);
        n.attributes = vec![("viewBox".into(), "0 0 50 50".into())];
        assert_eq!(apply(&viewbox_map(&n, 100.0, 100.0).0, 5.0, 5.0), [10.0, 10.0]);
        // (meet, centred: a 100x50 viewport over a square viewBox scales by 1 and centres x)
        assert_eq!(apply(&viewbox_map(&n, 100.0, 50.0).0, 0.0, 0.0), [25.0, 0.0]);
        n.attributes = vec![("x".into(), "2em".into())];
        assert_eq!(attr_length(&n, None, "x", 100.0), Some(32.0));
    }
}

fn union_boxes(a: Option<[f64; 4]>, b: Option<[f64; 4]>) -> Option<[f64; 4]> {
    match (a, b) {
        (Some(a), Some(b)) => Some([a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]),
        (a, b) => a.or(b),
    }
}

// A shape's stroke bounding box (SVG 2 §8.10 "stroke shape"): none where it is not stroked; else its geometry's outline
// grown by half the stroke width — a rect's and an ellipse's all round; a path's each segment's sides, its open ends'
// caps (`butt` none, `square` half a width on, `round` a disc) and its corners' joins (`miter` to its tip within the
// miter limit, `round` a disc, `bevel` nothing past the sides).
fn stroke_bbox(sh: &Shape, s: &ComputedValues, vp: [f64; 2]) -> Option<[f64; 4]> {
    use style::computed_values::stroke_linecap::T as Cap;
    use style::computed_values::stroke_linejoin::T as Join;
    let svg = s.get_inherited_svg();
    if matches!(svg.stroke.kind, style::values::generics::svg::GenericSVGPaintKind::None) {
        return None;
    }
    let half = half_stroke(s, vp);
    if half <= 0.0 {
        return None;
    }
    let subpaths = match sh {
        Shape::Rect([x, y, w, h]) => return Some([x - half, y - half, x + w + half, y + h + half]),
        Shape::Ellipse([cx, cy, rx, ry]) => return Some([cx - rx - half, cy - ry - half, cx + rx + half, cy + ry + half]),
        Shape::Path(subpaths, _) => subpaths,
    };
    let (cap, join, limit) = (svg.clone_stroke_linecap(), svg.clone_stroke_linejoin(), f64::from(svg.stroke_miterlimit.0));
    let unit = |a: [f64; 2], b: [f64; 2]| -> Option<[f64; 2]> {
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        (len > 0.0).then(|| [(b[0] - a[0]) / len, (b[1] - a[1]) / len])
    };
    let mut pts: Vec<[f64; 2]> = Vec::new();
    let disc = |pts: &mut Vec<[f64; 2]>, p: [f64; 2]| pts.extend([[p[0] - half, p[1] - half], [p[0] + half, p[1] + half]]);
    for (path, closed) in subpaths.iter() {
        let path: Vec<[f64; 2]> = path.iter().copied().fold(Vec::new(), |mut v, p| {
            if v.last() != Some(&p) {
                v.push(p);
            }
            v
        });
        // (…a closed one's last point its first again: the closing edge is of no length, the corner its join)
        let path = match (*closed, path.first(), path.last()) {
            (true, Some(first), Some(last)) if path.len() > 1 && first == last => path[..path.len() - 1].to_vec(),
            _ => path,
        };
        let n = path.len();
        if n == 0 {
            continue;
        }
        if n == 1 {
            // (…a zero-length subpath: a round cap's disc, a square cap's square, nothing butt)
            if !matches!(cap, Cap::Butt) {
                disc(&mut pts, path[0]);
            }
            continue;
        }
        let edges = if *closed { n } else { n - 1 };
        for i in 0..edges {
            let (a, b) = (path[i], path[(i + 1) % n]);
            let Some([dx, dy]) = unit(a, b) else { continue };
            let normal = [-dy * half, dx * half];
            for p in [a, b] {
                pts.push([p[0] + normal[0], p[1] + normal[1]]);
                pts.push([p[0] - normal[0], p[1] - normal[1]]);
            }
        }
        // (…its ends, an open one's caps)
        if !*closed {
            for (end, toward) in [(path[0], path[1]), (path[n - 1], path[n - 2])] {
                let Some([dx, dy]) = unit(toward, end) else { continue };
                match cap {
                    Cap::Butt => {}
                    Cap::Round => disc(&mut pts, end),
                    Cap::Square => {
                        let (ex, ey) = (end[0] + dx * half, end[1] + dy * half);
                        pts.push([ex - dy * half, ey + dx * half]);
                        pts.push([ex + dy * half, ey - dx * half]);
                    }
                }
            }
        }
        // (…its corners' joins)
        let corners = if *closed { 0..n } else { 1..n - 1 };
        for i in corners {
            let (prev, at, next) = (path[(i + n - 1) % n], path[i], path[(i + 1) % n]);
            let (Some(d0), Some(d1)) = (unit(prev, at), unit(at, next)) else { continue };
            match join {
                Join::Bevel => {}
                Join::Round => disc(&mut pts, at),
                Join::Miter => {
                    // (…the tip on the bisector of the outer sides, 1 / sin(θ/2) half widths out — none past the limit)
                    let cos = -(d0[0] * d1[0] + d0[1] * d1[1]);
                    let sin_half = ((1.0 - cos) / 2.0).max(0.0).sqrt();
                    if sin_half <= 0.0 || 1.0 / sin_half > limit {
                        continue;
                    }
                    let Some(b) = unit([0.0, 0.0], [d1[0] - d0[0], d1[1] - d0[1]]) else { continue };
                    let out = half / sin_half;
                    pts.push([at[0] - b[0] * out, at[1] - b[1] * out]);
                }
            }
        }
    }
    union_points(pts.into_iter())
}

// ── The SVG DOM's geometry: SVGGraphicsElement's, SVGGeometryElement's, SVGTextContentElement's ─────────────────────

// Where an SVG element is placed: the map from its user space — its own transform applied — to its outer `<svg>`'s
// content box (an outer `<svg>`'s own its `viewBox`'s), that `<svg>`, and the viewport its lengths' percentages are of —
// through every SVG ancestor, rendered or not (`map_through`). None outside an outer `<svg>` with a box.
fn placed(arena: &RealmArena, id: NodeId, zoom: Zoom) -> Option<(Affine, NodeId, [f64; 2])> {
    let n = arena.get(id).filter(|n| is_svg(n))?;
    let outer = match outer_svg(arena, id) {
        Some(outer) => outer,
        None if &*n.local_name == "svg" => id,
        None => return None,
    };
    let (m, vp) = map_through(arena, text_of(arena, id).unwrap_or(id), outer, zoom, |_| true)?;
    Some((m, outer, vp))
}

// SVGGraphicsElement `getBBox(options)`: `id`'s bounding box in its user space, `[x, y, w, h]` — its geometry's with
// `fill`, its stroke's with `stroke` (each shape's where it is stroked), both unioned; a `<svg>`'s its content's in the
// user space its `viewBox` establishes. None — an empty box — for an element not rendered (`display: none`, or inside
// one: the style engine styles nothing there), outside a rendered `<svg>`, of neither, or of no geometry.
pub(crate) fn bbox(arena: &RealmArena, id: NodeId, fill: bool, stroke: bool) -> Option<[f64; 4]> {
    if !fill && !stroke {
        return None;
    }
    let s = style(arena, id)?;
    if s.get_box().clone_display().is_none() {
        return None;
    }
    let (_, _, vp) = placed(arena, id, Zoom::Dom).filter(|&(_, outer, _)| !undisplayed_in(arena, id, outer))?;
    let n = arena.get(id)?;
    let bounds = |stroke| {
        let of = Extent { stroke, zoom: Zoom::Dom };
        if &*n.local_name == "svg" { children_bbox(arena, n, vp, &IDENTITY, of) } else { bbox_in(arena, id, vp, of) }
    };
    let b = if stroke { union_boxes(bounds(false).filter(|_| fill), bounds(true)) } else { bounds(false) }?;
    Some([b[0], b[1], b[2] - b[0], b[3] - b[1]])
}

// SVGGraphicsElement `getCTM()` / `getScreenCTM()`: the map from `id`'s user space to the viewport of its nearest
// viewport element — the `<svg>` nearest above it, that `<svg>`'s `x` / `y` and `viewBox` the last of it (SVG 2 §8.3.1;
// Chrome and Firefox: a circle in an inner `<svg x=10 y=10 width=20 viewBox="0 0 10 10">` of an outer one of a 2×
// `viewBox` is [2, 0, 0, 2, 10, 10]) — with `screen`, to the viewport's, through its outer `<svg>`, its box and every CSS
// transform of it and its ancestors on the way (the affine part a perspective leaves, taken at its origin and its two
// unit points) — as `[a, b, c, d, e, f]`; the identity outside a rendered `<svg>` (a detached element's, Chrome and
// Firefox). An outer `<svg>`'s own maps its `viewBox` (Chrome; Firefox's getCTM the identity). `getCTM()`'s lengths are
// unzoomed, `getScreenCTM()`'s the viewport's (CSS Viewport 1 §4.1; Chrome, where Firefox's is no map to it).
pub(crate) fn ctm(arena: &RealmArena, id: NodeId, screen: bool) -> Affine {
    let Some((m, outer, _)) = placed(arena, id, Zoom::Dom) else { return IDENTITY };
    if !screen {
        let unzoomed = || then(&scaling(1.0 / zoom_of(style(arena, outer).as_deref())), &m);
        return nearest_viewport_map(arena, id, outer).unwrap_or_else(unzoomed);
    }
    let Some([ox, oy, _, _]) = content_box(arena, outer) else { return m };
    let m = then(&translation(ox, oy), &m);
    let Some(chain) = crate::geometry::transform_chain(arena, outer) else { return m };
    let [o, x, y] = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]].map(|[px, py]| {
        let [vx, vy] = apply(&m, px, py);
        crate::geometry::project(&chain, vx, vy)
    });
    match (o, x, y) {
        (Some([ex, ey]), Some([ax, ay]), Some([cx, cy])) => [ax - ex, ay - ey, cx - ex, cy - ey, ex, ey],
        _ => m,
    }
}

// …`getCTM()`'s where the nearest viewport element is an inner `<svg>`: its `x` / `y` and `viewBox` the map's start, then
// down from it; none where it is the outer one (`placed`'s map is it).
fn nearest_viewport_map(arena: &RealmArena, id: NodeId, outer: NodeId) -> Option<Affine> {
    let id = text_of(arena, id).unwrap_or(id);
    let mut at = arena.get(id)?.parent;
    let viewport = loop {
        let p = at?;
        if p == outer {
            return None;
        }
        let n = arena.get(p)?;
        if &*n.local_name == "svg" && is_svg(n) {
            break p;
        }
        at = n.parent;
    };
    let vn = arena.get(viewport)?;
    let (_, _, vp) = placed(arena, vn.parent?, Zoom::Dom)?;
    let start = content_space(vn, style(arena, viewport).as_deref(), (IDENTITY, vp));
    map_from(arena, id, viewport, start, Zoom::Dom, |_| true).map(|(m, _)| m)
}

// SVGTextContentElement `getNumberOfChars()` and `getComputedTextLength()`: the characters `id` renders — a `<text>`'s
// all, an element inside one its own — in UTF-16 code units, and their advance along the line; none and 0 for one that
// renders none, or is in no rendered `<text>`.
pub(crate) fn text_length(arena: &RealmArena, id: NodeId) -> (usize, f64) {
    let vp = viewport_of(arena, id);
    let line = vp.and_then(|vp| match text_of(arena, id) {
        Some(text) => text_line(arena, text, Some(id), vp),
        None => text_line(arena, id, None, vp),
    });
    line.map_or((0, 0.0), |line| {
        line.stretches.iter().filter(|st| st.in_part).fold((0, 0.0), |(c, w), st| (c + st.chars, w + st.advance))
    })
}

// SVGGeometryElement `isPointInFill(point)` / `isPointInStroke(point)`: whether (x, y) of `id`'s user space is in its
// fill area (by its `fill-rule`) or its stroke area (by its `stroke-width`, painted or not), whatever its
// `pointer-events` and visibility; false for an element of no geometry, or not rendered.
pub(crate) fn point_in(arena: &RealmArena, id: NodeId, x: f64, y: f64, stroke: bool) -> bool {
    let vp = viewport_of(arena, id).unwrap_or_default();
    let Some(n) = arena.get(id).filter(|n| is_svg(n)) else { return false };
    let s = style(arena, id);
    let Some(sh) = shape(n, s.as_deref(), vp) else { return false };
    if stroke {
        let half = s.as_deref().map_or(0.5, |s| half_stroke(s, vp));
        half > 0.0 && in_stroke(&sh, x, y, half)
    } else {
        in_fill(&sh, x, y, !s.is_some_and(|s| matches!(s.get_inherited_svg().fill_rule, style::values::generics::basic_shape::FillRule::Evenodd)))
    }
}
// The viewport the percentages of `id`'s lengths are of in the SVG DOM's user space, `bbox`'s, where it is placed
// (`placed`); none — percentages of 0 — elsewhere.
fn viewport_of(arena: &RealmArena, id: NodeId) -> Option<[f64; 2]> {
    placed(arena, id, Zoom::Dom).map(|(_, _, vp)| vp)
}

// SVGGeometryElement's path: `id`'s geometry as its equivalent path — a rect's from its top left corner, an ellipse's from
// its rightmost point, each clockwise; a line's, a polyline's, a polygon's, a path's as written — its curves in fine
// steps; none for an element of no geometry.
const LENGTH_STEPS: usize = 1024;
fn outline(arena: &RealmArena, id: NodeId) -> Option<Subpaths> {
    let vp = viewport_of(arena, id).unwrap_or_default();
    let n = arena.get(id).filter(|n| is_svg(n))?;
    let s = style(arena, id);
    Some(match shape(n, s.as_deref(), vp)? {
        Shape::Rect([x, y, w, h]) => vec![(vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]], true)],
        Shape::Ellipse([cx, cy, rx, ry]) => {
            let at = |i: usize| {
                let a = std::f64::consts::TAU * i as f64 / LENGTH_STEPS as f64;
                [cx + rx * a.cos(), cy + ry * a.sin()]
            };
            vec![((0..LENGTH_STEPS).map(at).collect(), true)]
        }
        Shape::Path(..) if &*n.local_name == "path" => flatten_in(&segments(&path_data(n, s.as_deref())), LENGTH_STEPS),
        Shape::Path(_, Some([x0, y0, x1, y1])) if &*n.local_name == "rect" => {
            let r = [x0, y0, x1 - x0, y1 - y0];
            flatten_in(&rounded_segments(r, [corner_radii(n, s.as_deref(), r, vp)?; 4]), LENGTH_STEPS)
        }
        Shape::Path(subpaths, _) => (*subpaths).clone(),
    })
}
// …its legs: each subpath's segments, a closed one's back to its start too.
fn legs(subpaths: &Subpaths) -> impl Iterator<Item = ([f64; 2], [f64; 2])> + '_ {
    subpaths.iter().flat_map(|(pts, closed)| {
        let n = pts.len();
        let edges = if *closed && n > 1 { n } else { n.saturating_sub(1) };
        (0..edges).map(move |i| (pts[i], pts[(i + 1) % n]))
    })
}

// SVGGeometryElement `getTotalLength()`: the length of `id`'s path; None for an element of no geometry.
pub(crate) fn total_length(arena: &RealmArena, id: NodeId) -> Option<f64> {
    let outline = outline(arena, id)?;
    Some(legs(&outline).map(|(a, b)| (b[0] - a[0]).hypot(b[1] - a[1])).sum())
}
// SVGGeometryElement `getPointAtLength(distance)`: the point `distance` along `id`'s path — clamped to it, its start for
// one of no length; None for an element of no geometry, or a path of no points.
pub(crate) fn point_at_length(arena: &RealmArena, id: NodeId, distance: f64) -> Option<[f64; 2]> {
    let outline = outline(arena, id)?;
    let start = outline.iter().find_map(|(pts, _)| pts.first().copied())?;
    let mut left = distance.max(0.0);
    let mut last = start;
    for (a, b) in legs(&outline) {
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        if left <= len && len > 0.0 {
            let t = left / len;
            return Some([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
        }
        left -= len;
        last = b;
    }
    Some(last)
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "svgIsOutermost", is_outermost_op);
    crate::dom::register(scope, ns, "svgBBox", bbox_op);
    crate::dom::register(scope, ns, "svgCTM", ctm_op);
    crate::dom::register(scope, ns, "svgTextLength", text_length_op);
    crate::dom::register(scope, ns, "svgPointIn", point_in_op);
    crate::dom::register(scope, ns, "svgTotalLength", total_length_op);
    crate::dom::register(scope, ns, "svgPointAtLength", point_at_length_op);
}

fn numbers_value<'s>(scope: &mut v8::PinScope<'s, '_>, values: &[f64]) -> v8::Local<'s, v8::Value> {
    let elements: Vec<v8::Local<v8::Value>> = values.iter().map(|&v| v8::Number::new(scope, v).into()).collect();
    v8::Array::new_with_elements(scope, &elements).into()
}

// __dom.svgIsOutermost(svgNid) -> whether the `<svg>` is an outermost one, whose zoom and pan are the page's: its
// parent no SVG element, or a `<foreignObject>` (Chrome).
fn is_outermost_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(svg) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let arena = &crate::dom::dom(scope).arena;
    let parent = arena.parent_of(svg).and_then(|p| arena.get(p));
    rv.set_bool(parent.is_none_or(|p| p.ns != web_atoms::ns!(svg) || &*p.local_name == "foreignObject"));
}

// __dom.svgBBox(element, fill, stroke) -> `bbox`'s [x, y, w, h], or null for an empty box.
fn bbox_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::node_handle::node_arg(scope, args.get(0)) else { return rv.set_null() };
    let (fill, stroke) = (args.get(1).is_true(), args.get(2).is_true());
    let answer = crate::rendered::with_engine(scope, |engine, arena, _| with_instance_styles(engine, || bbox(arena, id, fill, stroke)));
    match answer.flatten() {
        Some(b) => {
            let value = numbers_value(scope, &b);
            rv.set(value);
        }
        None => rv.set_null(),
    }
}
// __dom.svgCTM(element, screen) -> `ctm`'s [a, b, c, d, e, f].
fn ctm_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::node_handle::node_arg(scope, args.get(0)) else { return };
    let screen = args.get(1).is_true();
    let cid = crate::dom::realm_id(scope);
    let m = ctm(crate::dom::realm(scope, cid), id, screen);
    let value = numbers_value(scope, &m);
    rv.set(value);
}
// __dom.svgTextLength(element) -> [its number of characters, their advance] (`text_length`).
fn text_length_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::node_handle::node_arg(scope, args.get(0)) else { return };
    let cid = crate::dom::realm_id(scope);
    let (chars, advance) = text_length(crate::dom::realm(scope, cid), id);
    let value = numbers_value(scope, &[chars as f64, advance]);
    rv.set(value);
}
// __dom.svgPointIn(element, x, y, stroke) -> `point_in`.
fn point_in_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::node_handle::node_arg(scope, args.get(0)) else { return rv.set_bool(false) };
    let x = args.get(1).number_value(scope).unwrap_or(0.0);
    let y = args.get(2).number_value(scope).unwrap_or(0.0);
    let stroke = args.get(3).is_true();
    let cid = crate::dom::realm_id(scope);
    rv.set_bool(point_in(crate::dom::realm(scope, cid), id, x, y, stroke));
}
// __dom.svgTotalLength(element) -> `total_length`, or null.
fn total_length_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::node_handle::node_arg(scope, args.get(0)) else { return rv.set_null() };
    let cid = crate::dom::realm_id(scope);
    match total_length(crate::dom::realm(scope, cid), id) {
        Some(len) => rv.set_double(len),
        None => rv.set_null(),
    }
}
// __dom.svgPointAtLength(element, distance) -> `point_at_length`'s [x, y], or null.
fn point_at_length_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::node_handle::node_arg(scope, args.get(0)) else { return rv.set_null() };
    let distance = args.get(1).number_value(scope).unwrap_or(0.0);
    let cid = crate::dom::realm_id(scope);
    match point_at_length(crate::dom::realm(scope, cid), id, distance) {
        Some(p) => {
            let value = numbers_value(scope, &p);
            rv.set(value);
        }
        None => rv.set_null(),
    }
}

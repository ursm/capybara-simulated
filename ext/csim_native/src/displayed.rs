// Whether a person looking at the page would say an element is DISPLAYED, as a WebDriver answers it ("element
// displayedness"): Selenium's `isDisplayed` atom, which WebDriver's appendix asks an implementation to behave as, and
// which ChromeDriver's endpoint, geckodriver's sessions and Capybara's own copy of it all run. It is what Capybara's
// `visible?` filters every find by. It asks more than `rendered` does — of an element's opacity and the boxes that
// clip it — and at places less: an `<option>` is displayed as its `<select>` is, and what a `content-visibility:
// hidden` skips is. A `clip` or a `clip-path` is none of its business: an element of either is displayed, and refuses its
// click (`hit_test::ClippedOff`).

use crate::dom::{NodeData, NodeId, NodeKind, RealmArena};
use crate::focus::descendants;
use crate::geometry::{rendered_box, scroll_size};
use crate::svg_geometry::half_stroke;
use crate::style::{primary_style, StyleEngine};
use style::computed_values::position::T as Position;
use style::properties::ComputedValues;
use style::servo_arc::Arc;
use style::values::computed::Overflow;
use style::values::specified::box_::DisplayOutside;

// How the boxes around an element hide it: not at all, altogether, or until one of them is scrolled.
#[derive(PartialEq)]
enum Overflowed {
    Not,
    Hidden,
    Scroll,
}

// Whether `id` is displayed, in the document as it was last laid out in `viewport` — or, not `laid_out`, whether its
// styles alone leave it to be.
pub(crate) fn displayed(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, viewport: [f64; 2], laid_out: bool, now: f64) -> bool {
    Displayedness { engine, arena, viewport, laid_out, now }.shown(id, false)
}

struct Displayedness<'a> {
    engine: &'a mut StyleEngine,
    arena: &'a RealmArena,
    viewport: [f64; 2],
    laid_out: bool,
    now: f64,
}

// (…the atom compares tag names alone, whatever their namespace)
fn named(n: &NodeData, name: &str) -> bool {
    str::eq_ignore_ascii_case(&n.local_name, name)
}
fn parent_element(arena: &RealmArena, id: NodeId) -> Option<NodeId> {
    arena.get(id)?.parent.filter(|&p| arena.is_element(p))
}

impl Displayedness<'_> {
    fn shown(&mut self, id: NodeId, ignore_opacity: bool) -> bool {
        let Some(n) = self.arena.get(id).filter(|n| n.kind == NodeKind::Element) else { return false };
        if named(n, "body") {
            return true;
        }
        // (…its `<select>`'s opacity is none of an option's)
        if named(n, "option") || named(n, "optgroup") {
            let select = self.ancestors(id).find(|&p| self.arena.get(p).is_some_and(|p| named(p, "select")));
            return select.is_some_and(|select| self.shown(select, true));
        }
        if let Some(map) = self.image_map(id, n) {
            return map.is_some_and(|(image, [_, _, w, h])| (!self.laid_out || (w > 0.0 && h > 0.0)) && self.shown(image, ignore_opacity));
        }
        if named(n, "noscript") || (named(n, "input") && n.plain_attr("type").is_some_and(|t| t.eq_ignore_ascii_case("hidden"))) {
            return false;
        }
        self.engine.shown(self.arena, id, self.now) == 1
            && self.composed(id)
            && (ignore_opacity || !self.transparent(id))
            && (!self.laid_out || !self.hidden_by_overflow(id, n))
    }
    // The elements around `id` in its own tree: a shadow tree's end at its root.
    fn ancestors(&self, id: NodeId) -> impl Iterator<Item = NodeId> + use<'_> {
        std::iter::successors(parent_element(self.arena, id), |&p| parent_element(self.arena, p))
    }
    fn style(&mut self, id: NodeId) -> Option<Arc<ComputedValues>> {
        self.engine.computed_style(self.arena, id, None, self.now)
    }

    // Whether nothing up the composed tree leaves `id` out of it: a closed `<details>`, of which its summaries alone are
    // shown, a host with no slot for a child of its, a slot that something is assigned to for its fallback content.
    // (…a `display: none` ancestor the style engine has answered for: it styles nothing in one.)
    fn composed(&self, id: NodeId) -> bool {
        let mut at = id;
        while let Some(p) = crate::geometry::flat_parent(self.arena, at) {
            let (Some(n), Some(pn)) = (self.arena.get(at), self.arena.get(p)) else { return false };
            if pn.kind == NodeKind::Document {
                return true;
            }
            let closed = named(pn, "details") && pn.plain_attr("open").is_none() && !named(n, "summary");
            let replaced = n.parent == Some(p) && pn.is_html_named("slot") && !pn.assigned.is_empty();
            if closed || replaced {
                return false;
            }
            at = p;
        }
        false
    }
    fn transparent(&mut self, id: NodeId) -> bool {
        std::iter::successors(Some(id), |&n| parent_element(self.arena, n)).any(|n| primary_style(self.arena, n).is_some_and(|s| s.get_effects().opacity == 0.0))
    }

    // Whether an element has a size, or holds — its overflow not hidden — an element that does, or any text at all. (A
    // straight `<path>`, whose box has no area, by its stroke.)
    fn sized(&mut self, id: NodeId, n: &NodeData) -> bool {
        let [_, _, w, h] = self.client_rect(id);
        if w > 0.0 && h > 0.0 {
            return true;
        }
        if named(n, "path") && (w > 0.0 || h > 0.0) {
            return self.style(id).is_some_and(|s| 2.0 * half_stroke(s.get_inherited_svg(), [100.0; 2]) >= 1.0);
        }
        let hides = self.own_overflow(id) == [Overflow::Hidden; 2];
        !hides
            && n.children.iter().any(|&c| match self.arena.get(c) {
                Some(cn) if cn.kind == NodeKind::Element => self.sized(c, cn),
                Some(cn) => cn.kind == NodeKind::Text,
                None => false,
            })
    }

    // Whether the boxes around an element hide it, and it holds nothing that shows past them.
    fn hidden_by_overflow(&mut self, id: NodeId, n: &NodeData) -> bool {
        self.overflowed(id) == Overflowed::Hidden
            && n.children.iter().all(|&c| match self.arena.get(c) {
                Some(cn) if cn.kind == NodeKind::Element => self.hidden_by_overflow(c, cn) || !self.sized(c, cn),
                _ => true,
            })
    }
    // …where an element lies against each box it may overflow: one of no size hides it, as one it is wholly outside does
    // where that box can't be scrolled to it.
    fn overflowed(&mut self, id: NodeId) -> Overflowed {
        let rect = self.client_rect(id);
        let mut fixed = false;
        let mut container = self.overflow_parent(id, &mut fixed);
        while let Some(at) = container {
            if let Some(overflowed) = self.overflowed_of(at, rect, fixed) {
                return overflowed;
            }
            // (…a `fixed` container leaving what is around it to the root, of which what it holds is asked as `fixed` too)
            container = self.overflow_parent(at, &mut fixed);
        }
        Overflowed::Not
    }
    // …against the one of them `at`, for a box `fixed` to the viewport or not: None where it lies in it, or its overflow shows.
    fn overflowed_of(&mut self, at: NodeId, [left, top, w, h]: [f64; 4], fixed: bool) -> Option<Overflowed> {
        let (right, bottom) = (left + w, top + h);
        let [x, y] = self.overflow_of(at);
        if x == Overflow::Visible && y == Overflow::Visible {
            return None;
        }
        let [cx, cy, cw, ch] = self.client_rect(at);
        if cw == 0.0 || ch == 0.0 {
            return Some(Overflowed::Hidden);
        }
        let outside = |before_x: bool, before_y: bool| {
            let hidden = (before_x && x == Overflow::Hidden) || (before_y && y == Overflow::Hidden);
            let past = (before_x && x != Overflow::Visible) || (before_y && y != Overflow::Visible);
            (hidden, past)
        };
        let [sx, sy] = self.arena.get(at).map_or([0.0; 2], |n| n.scroll);
        let (hidden, before) = outside(right < cx, bottom < cy);
        if hidden || (before && outside(right < cx - sx, bottom < cy - sy).1) {
            return Some(Overflowed::Hidden);
        }
        let (hidden, after) = outside(left >= cx + cw, top >= cy + ch);
        if hidden && !before {
            return Some(Overflowed::Hidden);
        }
        if !before && !after {
            return None;
        }
        // (…a fixed box no scrolling brings in. The atom holds its right edge to the document's HEIGHT)
        if !before && fixed {
            let [sw, sh] = self.arena.layout_root.and_then(|html| scroll_size(self.arena, html)).map_or(self.viewport, |[w, h, ..]| [w, h]);
            if left >= sw - sx || right >= sh - sy {
                return Some(Overflowed::Hidden);
            }
        }
        Some(if self.overflowed(at) == Overflowed::Hidden { Overflowed::Hidden } else { Overflowed::Scroll })
    }
    // The nearest element `id` may overflow: the root's, where it is `fixed`; else an ancestor that is no inline one, nor
    // a static one around an absolutely positioned box.
    fn overflow_parent(&mut self, id: NodeId, fixed: &mut bool) -> Option<NodeId> {
        let html = self.arena.layout_root;
        let position = self.style(id).map(|s| s.get_box().position);
        if position == Some(Position::Fixed) {
            *fixed = true;
            return html.filter(|&html| html != id);
        }
        let mut at = parent_element(self.arena, id);
        while let Some(p) = at.filter(|&p| Some(p) != html) {
            if let Some(s) = self.style(p) {
                let d = s.get_box().clone_display();
                let inline = d.is_contents() || d.outside() == DisplayOutside::Inline;
                if !inline && !(position == Some(Position::Absolute) && s.get_box().position == Position::Static) {
                    break;
                }
            }
            at = parent_element(self.arena, p);
        }
        at
    }
    // What an element does with its overflow: the viewport's is the root's, or the body's where the root's is visible —
    // whose own is visible then — and never visible.
    fn overflow_of(&mut self, id: NodeId) -> [Overflow; 2] {
        const VISIBLE: [Overflow; 2] = [Overflow::Visible; 2];
        let mut own = self.own_overflow(id);
        let body = |html| self.arena.get(html)?.children.iter().copied().find(|&c| self.arena.get(c).is_some_and(|c| c.is_html_named("body")));
        let Some(html) = self.arena.layout_root.filter(|&html| id == html || parent_element(self.arena, id) == Some(html)) else { return own };
        let body = body(html);
        if id == html {
            if let Some(body) = body.filter(|_| own == VISIBLE) {
                own = self.own_overflow(body);
            }
            return own.map(|o| if o == Overflow::Visible { Overflow::Auto } else { o });
        }
        if Some(id) == body && self.own_overflow(html) == VISIBLE { VISIBLE } else { own }
    }
    fn own_overflow(&mut self, id: NodeId) -> [Overflow; 2] {
        self.style(id).map_or([Overflow::Visible; 2], |s| [s.get_box().overflow_x, s.get_box().overflow_y])
    }

    // An element's box in the viewport, `[left, top, width, height]`: all 0 where it has none, the viewport the root's,
    // the image's an image map's.
    fn client_rect(&self, id: NodeId) -> [f64; 4] {
        if Some(id) == self.arena.layout_root {
            return [0.0, 0.0, self.viewport[0], self.viewport[1]];
        }
        match self.arena.get(id).and_then(|n| self.image_map(id, n)) {
            Some(map) => map.map(|(_, rect)| rect),
            None => rendered_box(self.arena, id),
        }
        .unwrap_or([0.0; 4])
    }
    // The image a `<map>`, or an `<area>` of one, is of — the first whose `usemap` names it — and the part of its box it is:
    // none of either for one of no image. None for any other element.
    #[allow(clippy::option_option)]
    fn image_map(&self, id: NodeId, n: &NodeData) -> Option<Option<(NodeId, [f64; 4])>> {
        let area = named(n, "area");
        if !area && !named(n, "map") {
            return None;
        }
        let map = if area { parent_element(self.arena, id).and_then(|p| self.arena.get(p)).filter(|p| named(p, "map")) } else { Some(n) };
        let Some(name) = map.and_then(|m| m.plain_attr("name")).filter(|name| !name.is_empty()) else { return Some(None) };
        let uses = |i: NodeId| self.arena.get(i).and_then(|i| i.plain_attr("usemap")).and_then(|u| u.strip_prefix('#')) == Some(name);
        let Some(image) = descendants(self.arena, self.arena.root_of(id)).into_iter().find(|&i| uses(i)) else { return Some(None) };
        let [x, y, w, h] = self.client_rect(image);
        if !area || n.plain_attr("shape").is_some_and(|s| s.eq_ignore_ascii_case("default")) {
            return Some(Some((image, [x, y, w, h])));
        }
        let [ax, ay, aw, ah] = area_rect(n);
        let (ax, ay) = (ax.max(0.0).min(w), ay.max(0.0).min(h));
        Some(Some((image, [x + ax, y + ay, aw.min(w - ax), ah.min(h - ay)])))
    }
}

// The bounds of an `<area>`'s shape, in its image.
fn area_rect(n: &NodeData) -> [f64; 4] {
    let coords: Vec<f64> = n.plain_attr("coords").unwrap_or_default().split(',').map(|c| c.trim().parse().unwrap_or(0.0)).collect();
    let shape = n.plain_attr("shape").unwrap_or_default().to_ascii_lowercase();
    match (shape.as_str(), &coords[..]) {
        ("rect", &[x, y, right, bottom]) => [x, y, right - x, bottom - y],
        ("circle", &[cx, cy, r]) => [cx - r, cy - r, 2.0 * r, 2.0 * r],
        ("poly", points) if points.len() > 2 => {
            let bounds = |k: usize| points.chunks_exact(2).map(|p| p[k]).fold([f64::INFINITY, f64::NEG_INFINITY], |[low, high], v| [low.min(v), high.max(v)]);
            let ([left, right], [top, bottom]) = (bounds(0), bounds(1));
            [left, top, right - left, bottom - top]
        }
        _ => [0.0; 4],
    }
}

// __dom.displayed(nid, laidOut) -> whether the element is displayed (`displayed`), over the layout as it stands or by its
// styles alone; undefined where the realm has no engine.
fn displayed_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let viewport = crate::viewport::here(scope, &args);
    let laid_out = args.get(1).is_true();
    if let Some(answer) = crate::rendered::with_engine(scope, &args, |engine, arena, now| displayed(engine, arena, id, viewport, laid_out, now)) {
        rv.set_bool(answer);
    }
}
pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    crate::dom::register(scope, ns, "displayed", displayed_op, context_id);
}

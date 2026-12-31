// Whether a person looking at the page would say an element is DISPLAYED, as a WebDriver answers it ("element
// displayedness"): Selenium's `isDisplayed` atom, which WebDriver's appendix asks an implementation to behave as, and
// which ChromeDriver's endpoint, geckodriver's sessions and Capybara's own copy of it all run. It is what Capybara's
// `visible?` filters every find by. It asks more than `rendered` does — of an element's size, its opacity and the boxes
// that clip it — and at places less: an `<option>` is displayed as its `<select>` is, and what a `content-visibility:
// hidden` skips is. A `clip` or a `clip-path` is none of its business: an element of either is displayed, and refuses its
// click (`hit_test::ClippedOff`).

use crate::content_visibility::Contents;
use crate::deep_stack::on_deep_stack;
use crate::dom::{NodeData, NodeId, NodeKind, RealmArena};
use crate::focus::descendants;
use crate::geometry::{rendered_box, scroll_size};
use crate::rendered::ANSWER_KEY;
use crate::svg_geometry::half_stroke;
use crate::style::{element_styles, StyleEngine};
use crate::walk_ops::{lay_out_around, lay_out_with};
use rustc_hash::FxHashMap;
use std::cell::Cell;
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

// The two halves of the question: what `id`'s styles alone say, and — only of one they leave displayed — where the last
// layout put it.
#[derive(Clone, Copy, PartialEq)]
enum By {
    Styles,
    Layout,
}

// Each element's answer, for as long as nothing it reads can have moved — Capybara's every find asks it of every element its
// selector matches, and polls: the realm's generations (`ANSWER_KEY`, the scrolling's), its viewport, and the timeline's
// time where anything is animated, an opacity or a transform moving with nothing laid out or restyled for it.
#[derive(Default)]
pub(crate) struct Kept {
    key: Option<Key>,
    // …and whether the page is known to be laid out as they stand: what an element's answer waits for.
    laid_out: bool,
    answers: FxHashMap<NodeId, bool>,
    // …the elements no layout is asked about (`Displayedness::in_flow`), and whether anything on the page `sets_back`.
    in_flow: FxHashMap<NodeId, bool>,
    set_back: Option<bool>,
}
#[derive(PartialEq)]
struct Key {
    generations: [u32; ANSWER_KEY.len()],
    scroll: u32,
    viewport: [f64; 2],
    animated_at: Option<f64>,
}
impl Kept {
    fn at(&mut self, key: Key) -> &mut Kept {
        if self.key.as_ref() != Some(&key) {
            self.key = Some(key);
            self.laid_out = false;
            self.answers.clear();
            self.in_flow.clear();
            self.set_back = None;
        }
        self
    }
}

struct Displayedness<'a> {
    engine: &'a mut StyleEngine,
    arena: &'a RealmArena,
    viewport: [f64; 2],
    by: By,
    now: f64,
    // An element whose box was asked for, and is in contents the layout left out (content_visibility.rs).
    lacked: Cell<Option<NodeId>>,
}

// (…the atom compares tag names alone, whatever their namespace)
fn named(n: &NodeData, name: &str) -> bool {
    str::eq_ignore_ascii_case(&n.local_name, name)
}
fn parent_element(arena: &RealmArena, id: NodeId) -> Option<NodeId> {
    arena.get(id)?.parent.filter(|&p| arena.is_element(p))
}

impl<'a> Displayedness<'a> {
    fn new(engine: &'a mut StyleEngine, arena: &'a RealmArena, viewport: [f64; 2], by: By, now: f64) -> Self {
        Displayedness { engine, arena, viewport, by, now, lacked: Cell::new(None) }
    }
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
            return map.is_some_and(|(image, [_, _, w, h])| (self.by == By::Styles || (w > 0.0 && h > 0.0)) && self.shown(image, ignore_opacity));
        }
        if named(n, "noscript") || (named(n, "input") && n.plain_attr("type").is_some_and(|t| t.eq_ignore_ascii_case("hidden"))) {
            return false;
        }
        match self.by {
            By::Styles => self.engine.shown(self.arena, id, self.now) == 1 && self.composed(id) && (ignore_opacity || !self.transparent(id)),
            By::Layout => self.sized(id, n) && !self.hidden_by_overflow(id, n),
        }
    }
    // The elements around `id` in its own tree: a shadow tree's end at its root.
    fn ancestors(&self, id: NodeId) -> impl Iterator<Item = NodeId> + use<'_> {
        std::iter::successors(parent_element(self.arena, id), |&p| parent_element(self.arena, p))
    }
    fn style(&mut self, id: NodeId) -> Option<Arc<ComputedValues>> {
        self.engine.computed_style(self.arena, id, None, self.now)
    }

    // Whether nothing up the composed tree leaves `id` out of it: a closed `<details>`, of which its summaries alone are
    // shown, a host with no slot for a child of its, a slot that something is assigned to for its fallback content, and SVG
    // content for what is no SVG element. (…where the atom finds a button in a `<desc>` displayed, which no user sees)
    // (…a `display: none` ancestor the style engine has answered for: it styles nothing in one.)
    fn composed(&self, id: NodeId) -> bool {
        let mut at = id;
        // (…the box of a `<details>`'s content no element to the atom)
        let up = |id: NodeId| {
            let boxed = |&p: &NodeId| self.arena.get(p).is_some_and(|p| p.is_element_backed());
            let p = crate::geometry::flat_parent(self.arena, id)?;
            if boxed(&p) { crate::geometry::flat_parent(self.arena, p) } else { Some(p) }
        };
        while let Some(p) = up(at) {
            let (Some(n), Some(pn)) = (self.arena.get(at), self.arena.get(p)) else { return false };
            if pn.kind == NodeKind::Document {
                return true;
            }
            let closed = named(pn, "details") && pn.plain_attr("open").is_none() && !named(n, "summary");
            let replaced = n.parent == Some(p) && pn.is_html_named("slot") && !pn.assigned.is_empty();
            if closed || replaced || crate::svg_geometry::unrendered(self.arena, n) {
                return false;
            }
            at = p;
        }
        false
    }
    fn transparent(&mut self, id: NodeId) -> bool {
        std::iter::successors(Some(id), |&n| parent_element(self.arena, n)).any(|n| element_styles(self.arena, n).and_then(|d| Some(d.styles.get_primary()?.get_effects().opacity == 0.0)).unwrap_or(false))
    }

    // Whether the layout, wherever it puts `id`, leaves it displayed: what most finds need none for, a page polled between two
    // changes of it. (…an option or an image map's area is asked of another element)
    fn shown_wherever_laid(&mut self, id: NodeId, kept: &mut Kept) -> bool {
        // (…a viewport of no size — a frame's hidden before it was ever shown, or of none — shows nothing)
        let Some(n) = self.arena.get(id).filter(|_| !self.viewport.contains(&0.0)) else { return false };
        !["option", "optgroup", "area", "map"].iter().any(|tag| named(n, tag)) && self.holds_text(id, n) && self.in_flow(id, kept)
    }
    // …of some size whatever its box's: it holds text, its overflow not hidden.
    fn holds_text(&mut self, id: NodeId, n: &NodeData) -> bool {
        self.own_overflow(id) != [Overflow::Hidden; 2]
            && n.children.iter().any(|&c| match self.arena.get(c) {
                Some(cn) if cn.kind == NodeKind::Element => on_deep_stack(|| self.holds_text(c, cn)),
                Some(cn) => cn.kind == NodeKind::Text,
                None => false,
            })
    }
    // Whether the boxes around `id` hide none of it wherever the layout puts it: none of them has an overflow, and all of it
    // is laid out from the page's top left corner on — no box of it, nor one beside it, set back past where it starts.
    fn in_flow(&self, id: NodeId, kept: &mut Kept) -> bool {
        self.chain_in_flow(id, &mut kept.in_flow)
            && !*kept.set_back.get_or_insert_with(|| {
                let root = std::iter::successors(Some(id), |&n| crate::geometry::flat_parent(self.arena, n).filter(|&p| self.arena.is_element(p))).last();
                root.is_none_or(|root| sets_back(self.arena, root))
            })
    }
    // (…the boxes it is laid out in, a shadow tree's and a slot's among them)
    fn chain_in_flow(&self, id: NodeId, known: &mut FxHashMap<NodeId, bool>) -> bool {
        let mut around = Vec::new();
        let mut at = id;
        let answer = loop {
            if !self.arena.get(at).is_some_and(|n| starts_in_flow(self.arena, at, n)) {
                break false;
            }
            let Some((p, pn)) = crate::geometry::flat_parent(self.arena, at).and_then(|p| Some((p, self.arena.get(p)?))) else { break true };
            // (…a `<button>` centres what it holds)
            if pn.kind != NodeKind::Element || named(pn, "button") {
                break pn.kind != NodeKind::Element;
            }
            if let Some(&answer) = known.get(&p) {
                break answer;
            }
            around.push(p);
            at = p;
        };
        known.extend(around.into_iter().map(|p| (p, answer)));
        answer
    }

    // Whether an element has a size, or holds — its overflow not hidden — an element that does, or any text at all. (A
    // straight `<path>`, whose box has no area, by its stroke.)
    fn sized(&mut self, id: NodeId, n: &NodeData) -> bool {
        let [_, _, w, h] = self.client_rect(id);
        if w > 0.0 && h > 0.0 {
            return true;
        }
        if named(n, "path") && (w > 0.0 || h > 0.0) {
            return self.style(id).is_some_and(|s| 2.0 * half_stroke(&s, [100.0; 2]) >= 1.0);
        }
        let hides = self.own_overflow(id) == [Overflow::Hidden; 2];
        !hides
            && n.children.iter().any(|&c| match self.arena.get(c) {
                Some(cn) if cn.kind == NodeKind::Element => on_deep_stack(|| self.sized(c, cn)),
                Some(cn) => cn.kind == NodeKind::Text,
                None => false,
            })
    }

    // Whether the boxes around an element hide it, and it holds nothing that shows past them.
    fn hidden_by_overflow(&mut self, id: NodeId, n: &NodeData) -> bool {
        self.overflowed(id) == Overflowed::Hidden
            && n.children.iter().all(|&c| match self.arena.get(c) {
                Some(cn) if cn.kind == NodeKind::Element => on_deep_stack(|| self.hidden_by_overflow(c, cn) || !self.sized(c, cn)),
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
            None => self.box_of(id),
        }
        .unwrap_or([0.0; 4])
    }
    fn box_of(&self, id: NodeId) -> Option<[f64; 4]> {
        let rect = rendered_box(self.arena, id);
        if rect.is_none() && self.arena.lacks(Contents::Around(&[id])) {
            self.lacked.set(Some(id));
        }
        rect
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

// Whether an element's box is laid out from where it starts, down and to the right, as what it holds is, and shows all of it.
// (…not SVG content, which says where it is)
fn starts_in_flow(arena: &RealmArena, id: NodeId, n: &NodeData) -> bool {
    use style::computed_values::direction::T as Direction;
    use style::computed_values::flex_direction::T as FlexDirection;
    use style::computed_values::flex_wrap::T as FlexWrap;
    use style::computed_values::float::T as Float;
    use style::values::specified::align::AlignFlags;
    let Some(data) = element_styles(arena, id).filter(|_| !crate::svg_geometry::is_svg(n)) else { return false };
    let Some(s) = data.styles.get_primary() else { return false };
    let b = s.get_box();
    let p = s.get_position();
    let at_start = |flags: AlignFlags| {
        matches!(
            flags.value(),
            AlignFlags::AUTO | AlignFlags::NORMAL | AlignFlags::START | AlignFlags::FLEX_START | AlignFlags::STRETCH | AlignFlags::BASELINE | AlignFlags::SPACE_BETWEEN
        )
    };
    [b.overflow_x, b.overflow_y] == [Overflow::Visible; 2]
        && b.clone_position() == Position::Static
        && b.clone_float() == Float::None
        && s.get_inherited_box().direction == Direction::Ltr
        && s.writing_mode.is_horizontal()
        && !crate::geometry::has_transform(b)
        && s.get_inherited_text().text_indent.length.to_length().is_some_and(|l| l.px() >= 0.0)
        && p.flex_direction != FlexDirection::RowReverse
        && p.flex_direction != FlexDirection::ColumnReverse
        && p.flex_wrap != FlexWrap::WrapReverse
        && at_start(p.justify_content.primary())
        && at_start(p.align_content.primary())
        && at_start(p.align_items.0)
        && at_start(p.justify_items.computed.0.0)
        && at_start(p.align_self.0)
        && at_start(p.justify_self.0)
}
// Whether a box under `root` can set back one laid out in flow beside or inside it: by a negative margin, or text spaced so.
fn sets_back(arena: &RealmArena, root: NodeId) -> bool {
    use style::values::computed::{LengthPercentage, Margin};
    let negative = |lp: &LengthPercentage| lp.to_length().map(|l| l.px()).or_else(|| lp.to_percentage().map(|p| p.0)).is_none_or(|v| v < 0.0);
    let styled_back = |s: &ComputedValues| {
        let m = s.get_margin();
        let t = s.get_inherited_text();
        [&m.margin_top, &m.margin_right, &m.margin_bottom, &m.margin_left].into_iter().any(|m| match m {
            Margin::Auto => false,
            Margin::LengthPercentage(lp) => negative(lp),
            _ => true,
        }) || negative(&t.letter_spacing.0)
            || negative(&t.word_spacing)
    };
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        let Some(n) = arena.get(id).filter(|n| n.kind == NodeKind::Element) else { continue };
        // (…a `display: none` one's contents are unstyled)
        let Some(data) = element_styles(arena, id) else { continue };
        let Some(s) = data.styles.get_primary() else { continue };
        if styled_back(s) || crate::walk::PSEUDOS.iter().filter_map(|p| data.styles.pseudos.get(p)).any(|s| styled_back(s)) {
            return true;
        }
        stack.extend(crate::geometry::flat_children(arena, n));
    }
    false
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

// __dom.displayed(nid) -> whether the element is displayed, kept (`Kept`); null where the realm has no engine.
fn displayed_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let cid = crate::dom::realm_id(scope);
    match displayed(scope, cid, id) {
        Some(answer) => rv.set_bool(answer),
        None => rv.set_null(),
    }
}
fn displayed(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) -> Option<bool> {
    let viewport = crate::viewport::of(scope, cid);
    let kept = kept(scope, cid, viewport);
    if let Some(&answer) = kept.answers.get(&id) {
        return Some(answer);
    }
    // (…lent to the question, which reads the arena it is kept in)
    let mut lent = std::mem::take(kept);
    let animated = lent.key.as_ref().is_some_and(|key| key.animated_at.is_some());
    let known = crate::rendered::with_engine_in(scope, cid, |engine, arena, now| {
        let mut ask = Displayedness::new(engine, arena, viewport, By::Styles, now);
        if !ask.shown(id, false) {
            return Some(false);
        }
        if !lent.laid_out {
            // (…not where anything is animated: what it moves, no style of a box says)
            return (!animated && ask.shown_wherever_laid(id, &mut lent)).then_some(true);
        }
        ask.by = By::Layout;
        Some(ask.shown(id, false)).filter(|_| ask.lacked.get().is_none())
    });
    crate::dom::realm(scope, cid).displayed = lent;
    let known = known?;
    let answer = match known {
        Some(answer) => answer,
        None => by_layout(scope, cid, id, false)?,
    };
    let kept = self::kept(scope, cid, viewport);
    kept.laid_out |= known.is_none();
    kept.answers.insert(id, answer);
    Some(answer)
}
// …by the boxes it and what it holds are laid out as: those a skipped box around it holds at once, those one in it does
// (content_visibility.rs) where the answer goes by them.
fn by_layout(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, ignore_opacity: bool) -> Option<bool> {
    lay_out_around(scope, cid, id).ok()?;
    let (answer, lacked) = ask_layout(scope, cid, id, ignore_opacity)?;
    let Some(lacked) = lacked else { return Some(answer) };
    lay_out_with(scope, cid, Contents::Within(id)).ok()?;
    lay_out_around(scope, cid, lacked).ok()?;
    ask_layout(scope, cid, id, ignore_opacity).map(|(answer, _)| answer)
}
// …as they are, and one that was left out.
fn ask_layout(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, ignore_opacity: bool) -> Option<(bool, Option<NodeId>)> {
    let viewport = crate::viewport::of(scope, cid);
    crate::rendered::with_engine_in(scope, cid, |engine, arena, now| {
        let mut ask = Displayedness::new(engine, arena, viewport, By::Layout, now);
        (ask.shown(id, ignore_opacity), ask.lacked.get())
    })
}
// Whether element `id` of realm `cid` is displayed whatever its opacity: what WebDriver clears.
pub(crate) fn displayed_but_for_opacity(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) -> bool {
    let viewport = crate::viewport::of(scope, cid);
    let by_styles = crate::rendered::with_engine_in(scope, cid, |engine, arena, now| Displayedness::new(engine, arena, viewport, By::Styles, now).shown(id, true));
    by_styles == Some(true) && by_layout(scope, cid, id, true) == Some(true)
}
// The answers kept of realm `cid`, as it stands now.
fn kept<'s>(scope: &'s mut v8::PinScope<'_, '_>, cid: i32, viewport: [f64; 2]) -> &'s mut Kept {
    let d = crate::dom::dom(scope);
    let animated = d.styles.get(&cid).is_some_and(|engine| !engine.web_animations.effects.is_empty());
    let animated_at = animated.then(|| d.arena.timeline_time(cid));
    let arena = crate::dom::realm(scope, cid);
    let g = &arena.generations;
    let key = Key { generations: ANSWER_KEY.map(|w| g.get(w)), scroll: g.get(crate::dom::GEN_SCROLL), viewport, animated_at };
    arena.displayed.at(key)
}
pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "displayed", displayed_op);
}

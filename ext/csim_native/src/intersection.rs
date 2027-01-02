// Intersection Observer's geometry (§3.2.8 "run the update intersection observations steps"), in one realm's layout:
// the root intersection rectangle — the viewport for a document root, a root element's padding box where it clips its
// content (in both axes: Chrome and Firefox take the border box of one clipping in one), else its border box, grown by
// the observer's margin — and each target's intersection with it, "computed" as the spec says:
// the target's bounding box clipped by every box up its containing-block chain that clips its overflow — a scroll
// container's scrollport grown by the scroll margin — or has a `clip-path`, up to the root
// (none where the root is an element the target is not under), then by the root's rectangle — edge-adjacent rectangles
// intersecting, with no area. The ratio of that area to the target's, and the threshold index it reaches. The update
// that measures and what it keeps — each target's previous index and state, the entries — are
// intersection_observers.rs'.

use crate::clip_path::Clips;
use crate::deep_stack::on_deep_stack;
use crate::dom::{NodeId, RealmArena};

// A margin side: a length (px) or a percentage of the root rectangle's width (left, right) or height (top, bottom).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Margin {
    pub(crate) value: f64,
    pub(crate) percent: bool,
}
// …and none on any side.
pub(crate) const NO_MARGIN: [Margin; 4] = [Margin { value: 0.0, percent: false }; 4];

// One target's observation.
#[derive(Debug, PartialEq)]
pub(crate) struct Observation {
    pub(crate) target: Option<[f64; 4]>,
    pub(crate) intersection: Option<[f64; 4]>,
    pub(crate) ratio: f64,
    pub(crate) threshold_index: usize,
}

// "To apply scroll margin to a scrollport" (§2.2), and the root margin to the root's: `rect` with each edge moved out by
// its margin. (…a percentage at the top or the bottom of the height, as Chrome and Firefox both have it, where the text
// has all four "relative to the width of the undilated rectangle")
fn grown([x, y, w, h]: [f64; 4], margin: &[Margin; 4]) -> [f64; 4] {
    let side = |m: &Margin, basis: f64| if m.percent { m.value / 100.0 * basis } else { m.value };
    let [t, r, b, l] = [side(&margin[0], h), side(&margin[1], w), side(&margin[2], h), side(&margin[3], w)];
    // (…a size a hair under 0, what two percentages that add up to it leave of it in floating point, is 0: a browser's
    // fixed-point layout has no such sliver — root-margin-rounding.html)
    let sized = |size: f64| if size > -1.0 / 64.0 { size.max(0.0) } else { size };
    [x - l, y - t, sized(w + l + r), sized(h + t + b)]
}

pub(crate) fn intersect(a: [f64; 4], b: [f64; 4]) -> Option<[f64; 4]> {
    let (x, y) = (a[0].max(b[0]), a[1].max(b[1]));
    let (right, bottom) = ((a[0] + a[2]).min(b[0] + b[2]), (a[1] + a[3]).min(b[1] + b[3]));
    (right >= x && bottom >= y).then_some([x, y, right - x, bottom - y])
}

// IntersectionObserver "parse a margin" (rootMargin / scrollMargin): one to four tokens separated by whitespace, CSS
// comments dropped — each a number with `px`, another absolute length unit (converted) or `%`, ASCII case-insensitive —
// mirrored top / right / bottom / left; none at all 0px. None for anything else (a SyntaxError).
pub(crate) fn parse_margin(text: &str) -> Option<[Margin; 4]> {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("/*") {
        plain.push_str(&rest[..at]);
        plain.push(' ');
        rest = rest[at + 2..].find("*/").map_or("", |end| &rest[at + 2 + end + 2..]);
    }
    plain.push_str(rest);
    let tokens: Vec<&str> = plain.split(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C')).filter(|t| !t.is_empty()).collect();
    if tokens.len() > 4 {
        return None;
    }
    let side = |token: &str| -> Option<Margin> {
        let (value, unit) = split_number(token)?;
        let px_per = match unit.to_ascii_lowercase().as_str() {
            "%" => return Some(Margin { value, percent: true }),
            "px" => 1.0,
            "cm" => 96.0 / 2.54,
            "mm" => 96.0 / 25.4,
            "q" => 96.0 / 101.6,
            "in" => 96.0,
            "pt" => 4.0 / 3.0,
            "pc" => 16.0,
            _ => return None,
        };
        Some(Margin { value: value * px_per + 0.0, percent: false })
    };
    let sides: Vec<Margin> = if tokens.is_empty() { vec![Margin { value: 0.0, percent: false }] } else { tokens.into_iter().map(side).collect::<Option<_>>()? };
    let top = sides[0];
    let right = sides.get(1).copied().unwrap_or(top);
    let bottom = sides.get(2).copied().unwrap_or(top);
    let left = sides.get(3).copied().unwrap_or(right);
    Some([top, right, bottom, left])
}

// A token's leading number — a sign, digits with a fraction (or a fraction alone), an exponent where digits follow it —
// and the rest.
fn split_number(token: &str) -> Option<(f64, &str)> {
    let b = token.as_bytes();
    let digits = |mut i: usize| {
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        i
    };
    let mut i = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let whole = digits(i);
    let mut end = whole;
    if b.get(whole) == Some(&b'.') && digits(whole + 1) > whole + 1 {
        end = digits(whole + 1);
    } else if whole == i {
        return None;
    }
    i = end;
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let j = i + 1 + usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
        if digits(j) > j {
            end = digits(j);
        }
    }
    Some((token[..end].parse().ok()?, &token[end..]))
}

impl RealmArena {
    // The root intersection rectangle of `root` (None: the document's viewport) grown by `margin` — None where the root
    // element has no box — as an entry's `rootBounds` give it; and with `scroll`, by that scroll margin too where the root
    // is a scrollport, as a target is clipped to it: "Both the scrollMargin and the rootMargin are applied to a scrollable
    // intersection root's rectangle" (Chrome; Firefox grows an implicit root's `rootBounds` by both, and an element's by
    // neither).
    pub(crate) fn root_intersection_rect(&self, root: Option<NodeId>, margin: &[Margin; 4], scroll: Option<&[Margin; 4]>) -> Option<[f64; 4]> {
        let scrolled = |rect: [f64; 4]| scroll.map_or(rect, |scroll| grown(rect, scroll));
        let base = match root {
            None => scrolled([0.0, 0.0, self.viewport[0], self.viewport[1]]),
            Some(r) => {
                use crate::layout::{CLIP_SCROLLS, CLIP_X, CLIP_Y};
                let clip = self.get(r).and_then(|n| crate::geometry::laid(self, n)).map_or(0, |b| b.clip);
                match clip & (CLIP_X | CLIP_Y) == CLIP_X | CLIP_Y && !self.clips_in_its_content(r) {
                    true if clip & CLIP_SCROLLS != 0 => crate::hit_test::clip_rect_grown(self, r, scrolled)?,
                    true => crate::hit_test::clip_rect(self, r)?,
                    false => crate::geometry::rendered_box(self, r)?,
                }
            }
        };
        Some(grown(base, margin))
    }

    // Whether what clips the content of `id` is no box of its own but the anonymous one of its content, inside it: a
    // fieldset, whose intersection root rectangle is its border box, its content clipped short of that (Chrome and Firefox).
    fn clips_in_its_content(&self, id: NodeId) -> bool {
        self.get(id).is_some_and(|n| n.is_html_named("fieldset"))
    }

    // Whether `id` is in the skipped contents of an element up its flat tree (content_visibility.rs `in_skipped_contents`),
    // each answer kept for the pass.
    pub(crate) fn in_skipped_contents(&self, id: NodeId, kept: &Clips) -> bool {
        if !self.content_visibility.may_skip() {
            return false;
        }
        let mut passed = Vec::new();
        let mut at = id;
        let skipped = loop {
            let Some(around) = crate::geometry::flat_parent(self, at) else { break false };
            if let Some(skipped) = kept.skipped_in(around) {
                break skipped;
            }
            passed.push(around);
            let plain = self.get(around).and_then(|n| crate::geometry::laid(self, n)).is_some_and(|b| b.traits & crate::layout::TRAIT_SKIPS == 0);
            if !plain && crate::rendered::skips(self, around) {
                break true;
            }
            at = around;
        };
        for around in passed {
            kept.keep_skipped_in(around, skipped);
        }
        skipped
    }

    // A target's bounding box: an SVG graphics element's its stroke's too (svg-stroke-change.html, Chrome and Firefox), and
    // a point for one in a `<defs>` or the like, which intersects as any box does (both) — and none in skipped contents, a closed
    // `<details>`'s or a box's its `content-visibility` hides (css-contain-2 §4: "as if it was not rendered", both).
    fn intersection_bounds(&self, target: NodeId, kept: &Clips) -> Option<[f64; 4]> {
        (!self.in_skipped_contents(target, kept)).then(|| self.box_bounds(target)).flatten()
    }
    // …wherever it is.
    fn box_bounds(&self, target: NodeId) -> Option<[f64; 4]> {
        match crate::svg_geometry::outer_svg(self, target) {
            Some(_) => crate::svg_geometry::rect_in_viewport(self, target, true).or_else(|| crate::svg_geometry::unseen_rect(self, target)),
            None => crate::geometry::rendered_box(self, target),
        }
    }

    // `rect`, of what is in the box of `from`, clipped by every box up to `root` — the viewport, for none — each
    // scrollport on the way grown by `scroll`, and whether it is under that root.
    fn clipped_up(&self, from: NodeId, mut rect: Option<[f64; 4]>, root: Option<NodeId>, scroll: &[Margin; 4], kept: &Clips) -> (Option<[f64; 4]>, bool) {
        let mut reached_root = root.is_none();
        if rect.is_none() {
            return (None, reached_root);
        }
        // (…what clips an SVG element inside its outer `<svg>`)
        let in_svg = |id: NodeId, rect: Option<[f64; 4]>| rect.and_then(|r| crate::svg_geometry::clip_rect(self, id, kept).of(r));
        rect = in_svg(from, rect);
        crate::hit_test::clipping_ancestors(self, from, |at, clip| {
            let is_root = Some(at) == root;
            reached_root |= is_root;
            if is_root && !self.clips_in_its_content(at) {
                return false;
            }
            // (…clipped away whole, whether it is under the root still asked)
            if rect.is_none() {
                return !reached_root;
            }
            let scrollport = clip != 0 && self.get(at).and_then(|n| crate::geometry::laid(self, n)).is_some_and(|b| b.clip & crate::layout::CLIP_SCROLLS != 0);
            if clip != 0 {
                let port = crate::hit_test::clip_rect_grown(self, at, |port| if scrollport { grown(port, scroll) } else { port });
                rect = rect.zip(port).and_then(|(r, c)| {
                    let (cx, cw) = if clip & crate::layout::CLIP_X != 0 { (c[0], c[2]) } else { (f64::NEG_INFINITY, f64::INFINITY) };
                    let (cy, ch) = if clip & crate::layout::CLIP_Y != 0 { (c[1], c[3]) } else { (f64::NEG_INFINITY, f64::INFINITY) };
                    intersect(r, [cx, cy, cw, ch])
                });
            }
            if is_root {
                return false;
            }
            if let Some(left) = crate::clip_path::clip_bounds(self, at, kept, |edge| if scrollport { grown(edge, scroll) } else { edge }) {
                rect = rect.and_then(|r| intersect(r, left));
            }
            rect = in_svg(at, rect);
            rect.is_some() || !reached_root
        });
        (rect, reached_root)
    }

    // One target's observation against `root_rect` (`root_intersection_rect`) of `root`, in its own document, its
    // thresholds ascending, the scrollports between them grown by `scroll`.
    pub(crate) fn observe_intersection(&self, target: NodeId, root: Option<NodeId>, root_rect: Option<[f64; 4]>, scroll: &[Margin; 4], thresholds: &[f64], kept: &Clips) -> Observation {
        let bounds = self.intersection_bounds(target, kept);
        match self.clipped_up(target, bounds, root, scroll, kept) {
            (rect, true) => Observation::of(bounds, rect.zip(root_rect).and_then(|(r, root)| intersect(r, root)), thresholds),
            // (…a target not under its root is skipped: no box, no intersection — the spec's zeros, Chrome's)
            (_, false) => Observation { target: None, intersection: None, ratio: 0.0, threshold_index: 0 },
        }
    }
}

impl Observation {
    fn of(target: Option<[f64; 4]>, intersection: Option<[f64; 4]>, thresholds: &[f64]) -> Observation {
        let area = target.map_or(0.0, |b| b[2] * b[3]);
        let ratio = match intersection {
            // (…at most all of it, which the rectangle around a rotated frame's part of it can be larger than: Chrome and
            // Firefox)
            Some(i) if area > 0.0 => (i[2] * i[3] / area).min(1.0),
            Some(_) => 1.0,
            None => 0.0,
        };
        // (…its threshold index 0 where it does not intersect, whatever thresholds sit at 0)
        let threshold_index = if intersection.is_some() { thresholds.iter().filter(|&&t| t <= ratio).count() } else { 0 };
        Observation { target, intersection, ratio, threshold_index }
    }
}

// Where a frame's document is drawn in the viewport of its container's: from the container's content box, under what
// transforms that.
struct FrameMap {
    origin: [f64; 2],
    zoom: f64,
    chain: Option<crate::geometry::M4>,
}
impl FrameMap {
    fn out(&self, [x, y, w, h]: [f64; 4]) -> [f64; 4] {
        let [x, y, w, h] = [x, y, w, h].map(|v| v * self.zoom);
        let rect = [x + self.origin[0], y + self.origin[1], w, h];
        self.chain.as_ref().map_or(rect, |m| crate::geometry::transformed_rect(m, rect))
    }
    // (…one drawn on edge, or at no size, has no way back: the rectangle stays where it is drawn, as Chrome and Firefox
    // leave it)
    fn back(&self, rect: [f64; 4]) -> [f64; 4] {
        let [x, y, w, h] = match self.chain.as_ref().map(crate::geometry::inverse_homography) {
            Some(Some(inverse)) => crate::geometry::transformed_rect(&inverse, rect),
            Some(None) => return rect,
            None => rect,
        };
        [x - self.origin[0], y - self.origin[1], w, h].map(|v| v / self.zoom)
    }
    // The part of `frame` — the frame's own viewport — that is drawn in `port`, in front of whoever looks at it: the rectangle
    // round it, None for one drawn on edge.
    fn seen(&self, frame: [f64; 4], port: [f64; 4]) -> Option<[f64; 4]> {
        // (…a turn of 90° as near to it as its cosine is)
        const ON_EDGE: f64 = 1e-9;
        let Some(m) = self.chain.as_ref() else { return intersect(self.out(frame), port).map(|rect| self.back(rect)) };
        crate::geometry::inverse_homography(m).filter(|inverse| inverse.iter().all(|v| v.abs() < 1.0 / ON_EDGE))?;
        let plane = |[a, b, c]: [f64; 3]| [a * self.zoom, b * self.zoom, a * self.origin[0] + b * self.origin[1] + c];
        let [x, y, w] = [[m[0], m[4], m[12]], [m[1], m[5], m[13]], [m[3], m[7], m[15]]].map(plane);
        let past = |of: [f64; 3], edge: f64| [0, 1, 2].map(|k| of[k] - edge * w[k]);
        let short = |of: [f64; 3], edge: f64| past(of, edge).map(|v| -v);
        let [fx, fy, fw, fh] = frame;
        let mut shape = vec![[fx, fy], [fx + fw, fy], [fx + fw, fy + fh], [fx, fy + fh]];
        for side in [w, past(x, port[0]), past(y, port[1]), short(x, port[0] + port[2]), short(y, port[1] + port[3])] {
            let of = |p: [f64; 2]| side[0] * p[0] + side[1] * p[1] + side[2];
            shape = (0..shape.len())
                .flat_map(|i| {
                    let (p, next) = (shape[i], shape[(i + 1) % shape.len()]);
                    let (here, there) = (of(p), of(next));
                    let crossing = (here < 0.0) != (there < 0.0);
                    let at = here / (here - there);
                    [(here >= 0.0).then_some(p), crossing.then(|| [p[0] + (next[0] - p[0]) * at, p[1] + (next[1] - p[1]) * at])].into_iter().flatten()
                })
                .collect();
        }
        let span = |axis: usize| shape.iter().map(|p| p[axis]).fold([f64::INFINITY, f64::NEG_INFINITY], |[from, to], v| [from.min(v), to.max(v)]);
        let ([l, right], [t, bottom]) = (span(0), span(1));
        (!shape.is_empty()).then(|| [l, t, right - l, bottom - t])
    }
}

// One target's observation against the IMPLICIT root, its top-level document's viewport grown by `margin` and then
// `scroll`: "If container is the document of a nested browsing context, update intersectionRect by clipping to the
// viewport of the document, and update container to be the browsing context container of container" (§3.2.7, "compute
// the intersection"), a frame's viewport grown by `scroll` as any scrollport — and "map intersectionRect to the
// coordinate space of the viewport of the document containing target". With it the root's rectangle, grown by `margin`.
// None where the target has no place in it: its document is in no browsing context now — a frame removed, a window
// closed, or either gone on to its next document — or in a frame of no box (`display: none`): Firefox, whose entries are
// then of zeros, the root's bounds too, as Chrome's are of the second (Chrome notifies nothing of the first). (Every
// document on the way laid out already; `kept` the pass's.)
pub(crate) fn observe_in_top_viewport(scope: &mut v8::PinScope<'_, '_>, target: NodeId, margin: &[Margin; 4], scroll: &[Margin; 4], thresholds: &[f64], kept: &Clips) -> Option<(Observation, [f64; 4])> {
    let realm = crate::dom::dom(scope).arena.get(target)?.realm;
    let (bounds, rect) = crate::rendered::measured_in(scope, realm, kept, |arena| {
        let bounds = arena.intersection_bounds(target, kept);
        (bounds, arena.clipped_up(target, bounds, None, scroll, kept).0)
    });
    let (seen, viewport) = seen_through_frames(scope, realm, rect, margin, scroll, kept)?;
    // (…an edge the way there and back moved by a hair is the target's own: a whole target's ratio is 1)
    let seen = seen.zip(bounds).map(|(s, b)| {
        let edge = |v: f64, own: f64| if (v - own).abs() < 1e-6 { own } else { v };
        let [l, t, r, d] = [edge(s[0], b[0]), edge(s[1], b[1]), edge(s[0] + s[2], b[0] + b[2]), edge(s[1] + s[3], b[1] + b[3])];
        [l, t, if (l, r) == (b[0], b[0] + b[2]) { b[2] } else { r - l }, if (t, d) == (b[1], b[1] + b[3]) { b[3] } else { d - t }]
    });
    Some((Observation::of(bounds, seen, thresholds), grown(viewport, margin)))
}
// What is seen of `rect`, in the viewport of realm `realm`'s document, in that of its top-level document grown by `margin` and then
// `scroll`, clipped by all it is in on the way — in its own viewport again, with the top one's. Out of a frame of another SITE than
// its container's, which draws itself apart, it is what of its own viewport is drawn there that clips it, where out of any other it
// is where the rectangle is drawn that is clipped: a frame seen on edge, or from behind the eye, shows nothing of the one, and what
// the rectangle round its corners does of the other (Chrome and Firefox, transformed-iframe-00{1,3,4}-cross-origin.html).
fn seen_through_frames(scope: &mut v8::PinScope<'_, '_>, realm: i32, rect: Option<[f64; 4]>, margin: &[Margin; 4], scroll: &[Margin; 4], kept: &Clips) -> Option<(Option<[f64; 4]>, [f64; 4])> {
    const EVERYWHERE: [f64; 4] = [-1e9, -1e9, 2e9, 2e9];
    let arena = crate::dom::realm(scope, realm);
    let viewport = [0.0, 0.0, arena.viewport[0], arena.viewport[1]];
    let Some((container, parent)) = arena.live_container(realm).and_then(|c| Some((c, arena.get(c)?.realm))) else {
        // (…a window's document, or one of no navigable: a frame's, or a closed or navigated window's)
        let nav = &arena.navigables;
        if arena.top_level_realm(realm) != realm || !nav.fully_active(realm) || nav.lost_navigable(realm) {
            return None;
        }
        return Some((rect.and_then(|r| intersect(r, grown(grown(viewport, scroll), margin))), viewport));
    };
    let [own, around] = [realm, parent].map(|realm| arena.realm_state(realm).map_or("", |s| s.location.origin()));
    let site = crate::realm_location::site;
    let apart = own != around && site(own).zip(site(around)).is_some_and(|(own, around)| own != around);
    let rect = rect.and_then(|r| intersect(r, grown(viewport, scroll)));
    let arena = crate::dom::realm(scope, parent);
    let [x, y, ..] = crate::geometry::frame_viewport(arena, container)?;
    let map = FrameMap { origin: [x, y], zoom: crate::geometry::zoom_of(arena, container), chain: crate::geometry::transform_chain(arena, container) };
    let drawn = if apart { rect.map(|_| EVERYWHERE) } else { rect.map(|r| map.out(r)) };
    let drawn = crate::rendered::measured_in(scope, parent, kept, |arena| {
        // (…none of it where the frame is in skipped contents itself)
        let drawn = drawn.filter(|_| !arena.in_skipped_contents(container, kept));
        // (…by its own `clip-path` too, "container" being the frame's element from here on: Chrome)
        let left = crate::clip_path::clip_bounds(arena, container, kept, |edge| edge);
        let drawn = left.map_or(drawn, |left| drawn.and_then(|r| intersect(r, left)));
        arena.clipped_up(container, drawn, None, scroll, kept).0
    });
    let (drawn, top) = on_deep_stack(|| seen_through_frames(scope, parent, drawn, margin, scroll, kept))?;
    let seen = if apart { drawn.and_then(|port| map.seen(grown(viewport, scroll), port)).zip(rect).and_then(|(seen, r)| intersect(r, seen)) } else { drawn.map(|r| map.back(r)) };
    Some((seen, top))
}
// Whether the box of `target` is within `margin` of the viewport of its top-level document, by that viewport's size: the box is
// what is grown, and then clipped by all it is in, so one within that of what a scroller or a frame shows is too (Chrome;
// Firefox grows the viewport, which leaves out what a scroller has out of sight) — in skipped contents too.
pub(crate) fn is_near_viewport(scope: &mut v8::PinScope<'_, '_>, target: NodeId, margin: f64, kept: &Clips) -> bool {
    let Some(realm) = crate::dom::dom(scope).arena.get(target).map(|n| n.realm) else { return false };
    let top = crate::dom::dom(scope).arena.top_level_realm(realm);
    // (…none for a frame of another origin than the page's, as an intersection observer's: Chrome and the WPT)
    let margin = if crate::dom::dom(scope).arena.realms_same_origin_domain(realm, top) { margin } else { 0.0 };
    let [w, h] = crate::dom::realm(scope, top).viewport;
    let none = [Margin { value: 0.0, percent: false }; 4];
    let (rect, solid) = crate::rendered::measured_in(scope, realm, kept, |arena| {
        let bounds = arena.box_bounds(target);
        let solid = bounds.is_some_and(|[_, _, w, h]| w > 0.0 && h > 0.0);
        let bounds = bounds.map(|[x, y, bw, bh]| [x - w * margin, y - h * margin, bw + 2.0 * w * margin, bh + 2.0 * h * margin]);
        (arena.clipped_up(target, bounds, None, &none, kept).0, solid)
    });
    // (…a box with no size by its edge alone: Chrome)
    let reaches = |[_, _, w, h]: [f64; 4]| !solid || w > 0.0 && h > 0.0;
    seen_through_frames(scope, realm, rect, &none, &none, kept).is_some_and(|(seen, _)| seen.is_some_and(reaches))
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "ioOptions", io_options_op);
}

// A margin as its attribute gives it back: each side's pixels or percentage, top / right / bottom / left.
fn serialize_margin(sides: &[Margin; 4]) -> String {
    let side = |m: &Margin| format!("{}{}", crate::numbers::to_js_string(m.value), if m.percent { "%" } else { "px" });
    sides.iter().map(side).collect::<Vec<_>>().join(" ")
}

// What `ioOptions` refuses: a margin that does not parse (a SyntaxError), a threshold outside 0-1 (a RangeError).
const BAD_ROOT_MARGIN: i32 = 1;
const BAD_SCROLL_MARGIN: i32 = 2;
const BAD_THRESHOLD: i32 = 3;

// __dom.ioOptions(rootMargin, scrollMargin, threshold, trackVisibility, delay) -> an IntersectionObserver's options as
// its constructor (§3.2.1 "initialize a new IntersectionObserver") makes them: [margin, rootMargin, scrollMargin,
// thresholds, delay] — the root margin and then the scroll margin parsed, [top, topPercent, right, …] each (a side's
// value, and 1 for a percentage), as an observer keeps them (intersection_observers.rs `ioObserve`), then both
// serialized; the thresholds (a number or a list) ascending, [0] for none; the delay at least 100 where it tracks
// visibility. Or what refuses them (`BAD_*`).
fn io_options_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let margins = [0, 1].map(|i| parse_margin(&args.get(i).to_rust_string_lossy(scope)));
    let [Some(root_margin), Some(scroll_margin)] = margins else {
        return rv.set_int32(if margins[0].is_none() { BAD_ROOT_MARGIN } else { BAD_SCROLL_MARGIN });
    };
    let threshold = args.get(2);
    let mut thresholds: Vec<f64> = match v8::Local::<v8::Array>::try_from(threshold) {
        Ok(list) => (0..list.length()).filter_map(|i| list.get_index(scope, i).and_then(|v| v.number_value(scope))).collect(),
        Err(_) => threshold.number_value(scope).into_iter().collect(),
    };
    if thresholds.iter().any(|t| !(0.0..=1.0).contains(t)) {
        return rv.set_int32(BAD_THRESHOLD);
    }
    thresholds.sort_by(f64::total_cmp);
    if thresholds.is_empty() {
        thresholds.push(0.0);
    }
    let delay = args.get(4).number_value(scope).unwrap_or(0.0);
    let delay = if args.get(3).is_true() { delay.max(100.0) } else { delay };
    let flat: Vec<f64> = root_margin.iter().chain(&scroll_margin).flat_map(|m| [m.value, f64::from(u8::from(m.percent))]).collect();
    // (…the thresholds a list, which the bindings freeze: the attribute's FrozenArray)
    let thresholds: Vec<v8::Local<v8::Value>> = thresholds.into_iter().map(|t| v8::Number::new(scope, t).into()).collect();
    let values: Vec<v8::Local<v8::Value>> = vec![
        crate::dom::f64_array(scope, &flat).into(),
        v8::String::new(scope, &serialize_margin(&root_margin)).unwrap().into(),
        v8::String::new(scope, &serialize_margin(&scroll_margin)).unwrap().into(),
        v8::Array::new_with_elements(scope, &thresholds).into(),
        v8::Number::new(scope, delay).into(),
    ];
    rv.set(v8::Array::new_with_elements(scope, &values).into());
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn margins() {
        let px = |value| Margin { value, percent: false };
        assert_eq!(parse_margin(""), Some([px(0.0); 4]));
        assert_eq!(parse_margin("10px /* c */ 5%"), Some([px(10.0), Margin { value: 5.0, percent: true }, px(10.0), Margin { value: 5.0, percent: true }]));
        assert_eq!(parse_margin("1in 0PX 2px 3px"), Some([px(96.0), px(0.0), px(2.0), px(3.0)]));
        assert_eq!(parse_margin("10"), None);
        assert_eq!(parse_margin("1px 1px 1px 1px 1px"), None);
        assert_eq!(parse_margin("1em"), None);
        assert_eq!(parse_margin("1e1px"), Some([px(10.0); 4]));
        assert_eq!(parse_margin(".5px"), Some([px(0.5); 4]));
        assert_eq!(parse_margin("5.px"), None);
        assert_eq!(intersect([0.0, 0.0, 10.0, 10.0], [10.0, 0.0, 5.0, 5.0]), Some([10.0, 0.0, 0.0, 5.0]));
        assert_eq!(intersect([0.0, 0.0, 10.0, 10.0], [11.0, 0.0, 5.0, 5.0]), None);
    }
}

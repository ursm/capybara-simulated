// Paint Timing: a document's `first-paint` and `first-contentful-paint` entries (perf_timeline.rs's type `paint`). What is on the
// page that counts is a walk of the laid-out document, which a page that never asks for the entries does not pay for: it is
// walked as the page first reads or observes them, and from there as each rendering update ends, until both are told. For a page
// that asks later than it painted, the time of its first rendering is kept (timers.rs `RENDER_REVEAL`), and that of the first
// update there was something in it to show, by the tree alone (`has_content`): what is on the page as it asks has these.
//
// `paintTime` is the time the update ends at and there is no `presentationTime`, as in Firefox 162, whose `startTime` is so its
// `paintTime`; Chrome 159 tells the time the frame was shown. Chrome marks `first-paint`, which the text leaves to the user agent
// (§5.3.3), Firefox does not: marked, since a page that reads it by name finds one in one of them.

use std::cell::Cell;

use style::computed_values::visibility::T as Visibility;
use style::properties::ComputedValues;
use style::values::computed::image::Image as CssImage;

use crate::clip_path::Clips;
use crate::dom::{NodeData, NodeId, NodeKind, RealmArena, AFTER, BEFORE, FIRST_LETTER, MARKER};
use crate::geometry::{box_style, flat_children, has_box, rendered_box};
use crate::style::StyleEngine;
use crate::walk::WalkDisplay;

// A paint, a bit each.
pub(crate) const FIRST_PAINT: u8 = 1;
pub(crate) const FIRST_CONTENTFUL_PAINT: u8 = 2;
pub(crate) const PAINTS: [(&str, u8); 2] = [("first-paint", FIRST_PAINT), ("first-contentful-paint", FIRST_CONTENTFUL_PAINT)];

// What a realm's document has told of its paints (`RealmState::paint_timing`).
#[derive(Default)]
pub(crate) struct PaintTiming {
    // The time of its first rendering update…
    pub(crate) first_rendered: Option<f64>,
    // …and that of the first there was something written, a control or an image in its tree at, the page not having asked.
    first_content: Option<f64>,
    // Whether the page has asked for the entries, and those told.
    asked: bool,
    told: u8,
    // What the page was as it was last looked at (walk_ops.rs `layout_state`), none where an image has come since, or it never was.
    looked_at: Option<[u32; 3]>,
    // …and as a look for what to note last found nothing in it.
    empty_at: Cell<Option<[u32; 3]>>,
}
impl PaintTiming {
    // Whether a rendering update that ends has the document looked at.
    pub(crate) fn due(&self) -> bool {
        self.asked && self.told != FIRST_PAINT | FIRST_CONTENTFUL_PAINT
    }
    // Whether the page has not asked, and nothing it would be told of has been found.
    fn notes(&self) -> bool {
        !self.asked && self.first_rendered.is_some() && self.first_content.is_none()
    }
    // What is painted moved in a way no generation says: an image CSS names has come, a canvas has a context.
    pub(crate) fn look_again(&mut self) {
        self.looked_at = None;
    }
}
// Whether there may be more to paint than when realm `cid`'s document was last looked at, for a page that asked, or something to
// note for one that has not: a rendering update to come for.
pub(crate) fn look_owed(arena: &RealmArena, cid: i32) -> bool {
    let Some(state) = arena.realm_state(cid) else { return false };
    let timing = &state.paint_timing;
    let layout = Some(crate::walk_ops::layout_state(state));
    if timing.due() {
        return timing.looked_at != layout;
    }
    if !timing.notes() || timing.empty_at.get() == layout {
        return false;
    }
    let found = has_content(arena, cid).unwrap_or(false);
    if !found {
        timing.empty_at.set(layout);
    }
    found
}

// Whether the rendering update that ends in realm `cid` has paints to mark, for a page that asked: for one that has not, what
// there is noted.
pub(crate) fn update_due(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> bool {
    let d = crate::dom::dom(scope);
    let Some(state) = d.arena.realm_state(cid) else { return false };
    let timing = &state.paint_timing;
    let layout = crate::walk_ops::layout_state(state);
    if timing.notes() {
        if look_owed(&d.arena, cid) {
            let noted = Some(crate::agent_clock::perf_now(d, cid));
            crate::dom::realm(scope, cid).paint_timing.first_content = noted;
        }
        return false;
    }
    // (…a frame's document looked at again whatever became of it, its frame's to be seen or not)
    timing.due() && (timing.looked_at != Some(layout) || d.arena.top_level_realm(cid) != cid)
}
// Whether the body of realm `cid`'s document has something to show, by the tree alone: a text, a control or an image, in nothing
// `hidden` — None where there is no body.
fn has_content(arena: &RealmArena, cid: i32) -> Option<bool> {
    let mut stack = vec![arena.body_element(arena.realm_document(cid)?)?];
    while let Some(id) = stack.pop() {
        let Some(node) = arena.get(id) else { continue };
        match node.kind {
            NodeKind::Text if is_written(&node.data) => return Some(true),
            NodeKind::Element if node.plain_attr("hidden").is_none() => match &*node.local_name {
                "script" | "style" | "template" | "noscript" | "iframe" => {}
                "img" | "canvas" | "video" | "svg" | "input" | "select" | "textarea" if node.input_type() != "hidden" => return Some(true),
                _ => stack.extend(flat_children(arena, node)),
            },
            _ => {}
        }
    }
    Some(false)
}

// The page asks for the paints of realm `cid`'s document: those there have been, each with its time — nothing where it
// asked before, and each rendering update since has looked.
pub(crate) fn ask(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Vec<(u8, f64)> {
    let timing = &mut crate::dom::realm(scope, cid).paint_timing;
    if std::mem::replace(&mut timing.asked, true) {
        return Vec::new();
    }
    let (Some(first), content) = (timing.first_rendered, timing.first_content) else { return Vec::new() };
    let seen = look(scope, cid);
    let arena = crate::dom::realm(scope, cid);
    let content = content.unwrap_or(first);
    // (…a page of no background blank until there was content on it)
    let backed = canvas(arena, cid).into_iter().flatten().any(|id| box_style(arena, id).is_some_and(|s| crate::paint::has_background(&s)));
    let first = if seen & FIRST_CONTENTFUL_PAINT == 0 || backed { first } else { content };
    [(FIRST_PAINT, first), (FIRST_CONTENTFUL_PAINT, content)].into_iter().filter(|(paint, _)| seen & paint != 0).collect()
}
// Those the rendering update that ends in realm `cid` is the first of ("mark paint timing"), and its time.
pub(crate) fn mark(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> (u8, f64) {
    let seen = look(scope, cid);
    let state: &mut crate::dom::RealmState = crate::dom::realm(scope, cid);
    state.paint_timing.looked_at = Some(crate::walk_ops::layout_state(state));
    (seen, crate::agent_clock::perf_now(crate::dom::dom(scope), cid))
}
// What is on the page now that no paint has been told for.
fn look(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> u8 {
    // (…a document not rendered yet, a hidden one, having painted nothing)
    if crate::dom::realm(scope, cid).paint_timing.first_rendered.is_none() {
        return 0;
    }
    if !crate::rendered::frames_rendered(scope, cid, false) || crate::walk_ops::lay_out_shown(scope, cid).is_err() || !frame_in_sight(scope, cid) {
        return 0;
    }
    let told = crate::dom::realm(scope, cid).paint_timing.told;
    let seen = crate::rendered::with_engine_in(scope, cid, |engine, arena, _| painted(arena, engine, cid, told)).unwrap_or(0);
    crate::dom::realm(scope, cid).paint_timing.told |= seen;
    seen & !told
}
// Whether the frame realm `cid`'s document is in, where it is in one, is seen by the user: some of it in the window, and it and
// what it is in neither hidden nor of no opacity — Chrome 159 and Firefox 162, whose first paints of a document in another
// wait until it is, where the text has a paint of each document whatever its frame.
fn frame_in_sight(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> bool {
    let Some(container) = crate::dom::realm(scope, cid).live_container(cid) else { return true };
    let mut frame = Some(container);
    while let Some(at) = frame {
        let Some(outer) = crate::dom::dom(scope).arena.get(at).map(|n| n.realm) else { return false };
        if crate::walk_ops::lay_out_shown(scope, outer).is_err() {
            return false;
        }
        let arena = crate::dom::realm(scope, outer);
        let shown = box_style(arena, at).is_some_and(|s| s.get_inherited_box().visibility == Visibility::Visible);
        let faint = |id| box_style(arena, id).is_some_and(|s| s.get_effects().opacity == 0.0);
        if !shown || std::iter::successors(Some(at), |&id| crate::geometry::flat_parent(arena, id)).any(faint) {
            return false;
        }
        frame = arena.live_container(outer);
    }
    let margin = &crate::intersection::NO_MARGIN;
    crate::intersection::observe_in_top_viewport(scope, container, margin, margin, &[0.0], &Clips::default()).is_some_and(|(seen, _)| has_area(seen.intersection))
}
fn has_area(rect: Option<[f64; 4]>) -> bool {
    rect.is_some_and(|[_, _, w, h]| w > 0.0 && h > 0.0)
}

// The paints realm `cid`'s document, laid out, has something for: a contentful element that is paintable (§2) makes both, one
// that draws anything else the first alone — looked for until nothing not `told` is left to find.
fn painted(arena: &RealmArena, engine: &StyleEngine, cid: i32, told: u8) -> u8 {
    let Some(root) = arena.realm_document(cid).and_then(|doc| arena.first_element_child(doc)) else { return 0 };
    let all = FIRST_PAINT | FIRST_CONTENTFUL_PAINT;
    let area = scrolling_area(arena, cid, root);
    let canvas = canvas(arena, cid);
    let clips = Clips::default();
    let mut seen = 0;
    // (…each element with whether the box around it — its own, if it has one — is in the document's scrolling area)
    let mut stack = vec![(root, false)];
    while let Some((id, around)) = stack.pop() {
        let (Some(node), Some(style)) = (arena.get(id), box_style(arena, id)) else { continue };
        let boxed = has_box(arena, id);
        if (!boxed && !style.get_box().walk_display(node.rendering_tag()).is_contents()) || style.get_effects().opacity == 0.0 {
            continue;
        }
        // (…the canvas's own background as large as that, whatever the box it is the root's or the body's of)
        let canvas = boxed && crate::paint::has_background(&style) && canvas.contains(&Some(id));
        let within = if boxed { canvas || rendered_box(arena, id).is_some_and(|b| meets(b, area)) } else { around };
        if within && style.get_inherited_box().visibility == Visibility::Visible {
            let contentful = contentful(arena, engine, id, node, &style);
            if (contentful || draws(arena, engine, id, node, &style)) && (canvas || !clipped_off(arena, id, node, area, &clips)) {
                if contentful {
                    return all;
                }
                seen |= FIRST_PAINT;
            }
        }
        if seen | told == all {
            return seen;
        }
        let boxes = [MARKER, BEFORE, AFTER].into_iter().filter_map(|which| node.pseudo_box(which)).chain(node.image_boxes(arena));
        stack.extend(flat_children(arena, node).iter().rev().copied().filter(|&c| arena.is_element(c)).chain(boxes).map(|c| (c, within)));
    }
    seen
}

// The elements whose background the canvas is painted with.
fn canvas(arena: &RealmArena, cid: i32) -> [Option<NodeId>; 2] {
    let doc = arena.realm_document(cid);
    [doc.and_then(|doc| arena.first_element_child(doc)), doc.and_then(|doc| arena.body_element(doc))]
}
// Whether its own `clip-path`, or the boxes it is in, leave nothing of the element `id`.
fn clipped_off(arena: &RealmArena, id: NodeId, node: &NodeData, area: [f64; 4], clips: &Clips) -> bool {
    if node.generated_of.is_some() || !has_box(arena, id) {
        return false;
    }
    let left = crate::clip_path::clip_bounds(arena, id, clips, |edge| edge);
    left.is_some_and(|left| !has_area(Some(left))) || !has_area(arena.observe_intersection(id, None, Some(area), &crate::intersection::NO_MARGIN, &[0.0], clips).intersection)
}

// The document's scrolling area where the viewport is over it, `[x, y, width, height]` in the viewport's coordinates.
fn scrolling_area(arena: &RealmArena, cid: i32, root: NodeId) -> [f64; 4] {
    let [vw, vh] = arena.viewport;
    let [w, h, from_left, from_top] = crate::geometry::scroll_size(arena, root).unwrap_or([vw, vh, 1.0, 1.0]);
    let [x, y] = arena.viewport_offset(cid);
    [if from_left == 0.0 { vw - w } else { 0.0 } - x, if from_top == 0.0 { vh - h } else { 0.0 } - y, w, h]
}
// (…a box turned to its edge as wide as the rounding of its matrix is one of no size)
fn meets([x, y, w, h]: [f64; 4], [ax, ay, aw, ah]: [f64; 4]) -> bool {
    w > 1e-6 && h > 1e-6 && x < ax + aw && ax < x + w && y < ay + ah && ay < y + h
}

// "An element target is contentful when" (§2) — `id`, of `style`, a generated box as much as an element.
fn contentful(arena: &RealmArena, engine: &StyleEngine, id: NodeId, node: &NodeData, style: &ComputedValues) -> bool {
    if let Some((origin, which)) = node.generated_of {
        return arena.content_image_size(id).is_some()
            || crate::walk::rendered_generated_text(arena, engine, origin, usize::from(which)).is_some_and(|text| is_written(&text))
            || has_picture(arena, style);
    }
    let replaced = match node.is_html().then_some(&*node.local_name) {
        Some("img") => !arena.image_natural_size(id).contains(&0) || shows_fallback(arena, id, node),
        Some("canvas") => arena.canvas_contexts.contains_key(&id),
        Some("video") => arena.video_shows_poster(id) || arena.video_source_facts(id).0.is_some(),
        Some("input") => matches!(node.input_type(), "file" | "date" | "time" | "datetime-local" | "month" | "week") || shows_fallback(arena, id, node) || shows_control_text(arena, id),
        // (…the label of one with no `<summary>`)
        Some("details") => !node.children.iter().any(|&c| arena.get(c).is_some_and(|n| n.is_html_named("summary"))),
        Some("textarea" | "select") => shows_control_text(arena, id),
        // (…the outer one, whose descendants have no box of the layout's)
        _ => crate::svg_geometry::is_svg(node) && crate::svg_geometry::content_rect(arena, id).is_some_and(|[.., w, h]| w > 0.0 || h > 0.0),
    };
    replaced || has_picture(arena, style) || arena.content_image_size(id).is_some() || shows_text(arena, id, node) || matches!(counts_items(arena, engine, id, style), Some(true))
}
// Whether the marker of the list item `id` counts it (`1.`), or is a symbol — for Firefox 162 content as much, for Chrome 159
// none — None where it has no such marker.
fn counts_items(arena: &RealmArena, engine: &StyleEngine, id: NodeId, style: &ComputedValues) -> Option<bool> {
    if !crate::walk::is_list_item(arena, id, style) {
        return None;
    }
    let marker = crate::counters::marker_of(arena, Some(engine), id, style, 0);
    let names = crate::counters::names(arena, Some(engine), id, style, style::properties::LonghandId::ListStyleType);
    matches!(marker, crate::counters::Marker::Type(_)).then(|| marker.reads_tree(&names))
}
// Whether the image `id`, its own having failed, shows the text in its place.
fn shows_fallback(arena: &RealmArena, id: NodeId, node: &NodeData) -> bool {
    crate::walk::fallback_text(arena, id, node).is_some_and(|text| is_written(&text))
}
// Whether the control `id` shows a text: its value, its placeholder, its label, the option it is at.
fn shows_control_text(arena: &RealmArena, id: NodeId) -> bool {
    arena.shown_text(id).is_some_and(|(text, _)| is_written(&text))
}
// Whether a text of `node`'s own has a character that is no white space, and is not all in a `::first-letter` of no opacity.
fn shows_text(arena: &RealmArena, id: NodeId, node: &NodeData) -> bool {
    let texts = flat_children(arena, node).iter().filter_map(|&c| Some((c, arena.get(c).filter(|n| n.kind == NodeKind::Text)?)));
    let hidden = node.pseudo_box(FIRST_LETTER).filter(|&at| at != id && box_style(arena, at).is_some_and(|s| s.get_effects().opacity == 0.0));
    let letters = arena.first_letters.borrow();
    let hidden = hidden.and_then(|at| letters.get(&at));
    texts.into_iter().any(|(c, n)| match hidden.filter(|letter| letter.text == c) {
        Some(letter) => n.data.get(letter.range.end as usize..).is_some_and(is_written),
        None => is_written(&n.data),
    })
}
// (…white space, and the characters that show nothing: a soft hyphen, the zero-width ones, the marks of direction, a word joiner,
// a byte order mark)
fn is_written(text: &[u16]) -> bool {
    text.iter().any(|&u| !matches!(u, 0x9 | 0xa | 0xc | 0xd | 0x20 | 0xad | 0x200b..=0x200f | 0x2060 | 0xfeff))
}
// Whether `style` paints an image its `background-image` or `border-image-source` names, which has come — or its `mask-image`: the
// text has none of it, nor Firefox; Chrome and WPT's fcp-only/mask-image.html count it.
fn has_picture(arena: &RealmArena, style: &ComputedValues) -> bool {
    let come = |image: &CssImage| crate::paint::content_size(arena, image).is_some();
    let background = style.get_background();
    let sizes = &background.background_size.0;
    background.background_image.0.iter().enumerate().any(|(i, image)| come(image) && !is_nothing(&sizes[i % sizes.len()]))
        || style.get_svg().mask_image.0.iter().any(|image| crate::paint::is_mask_picture(arena, image))
        || come(&style.get_border().border_image_source) && crate::paint::has_image_width(style)
}
// Whether a `background-size` has a width or a height of 0.
fn is_nothing(size: &style::values::computed::BackgroundSize) -> bool {
    use style::values::generics::background::BackgroundSize;
    use style::values::generics::length::GenericLengthPercentageOrAuto;
    let none = |side: &style::values::computed::NonNegativeLengthPercentageOrAuto| matches!(side, GenericLengthPercentageOrAuto::LengthPercentage(v) if v.0.to_length().is_some_and(|v| v.px() == 0.0));
    matches!(size, BackgroundSize::ExplicitSize { width, height } if none(width) || none(height))
}
// Whether the box `id`, of `style`, draws anything of its own, a frame's too (§5.3.1): a background, a border, an outline, a
// shadow, a marker, a control.
fn draws(arena: &RealmArena, engine: &StyleEngine, id: NodeId, node: &NodeData, style: &ComputedValues) -> bool {
    crate::paint::has_background(style)
        || crate::paint::has_borders(style)
        || crate::paint::outline_width(style) > 0.0
        || !style.get_effects().box_shadow.0.is_empty()
        || node.is_html() && matches!(&*node.local_name, "iframe" | "input" | "select" | "textarea" | "button" | "progress" | "meter")
        || counts_items(arena, engine, id, style).is_some()
}

// A 2D context's `filter` (HTML §4.12.5.1.20): a <filter-value-list>, which every drawing operation but `clearRect` and
// `putImageData` goes through before it is composited — its shadow cast by what comes out, the clip and the operator that
// one's (canvas.rs `draw_with`). Of the canvas's pixels, whatever the current transformation matrix. Its steps are the
// painter's (paint/effects.rs `Step`).

use style::color::AbsoluteColor;
use style::values::computed::effects::Filter;

use crate::canvas::{filter_reach, Edges, Oom};
use crate::dom::NodeId;
use crate::paint::effects::{filtered, function_step, Step};
use crate::svg_paint::{Applied, Source};

const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

// How far from what they are of the filter functions `functions` draw, one after another, in px.
pub(crate) fn reach(functions: &[Filter]) -> f64 {
    let of = |f: &Filter| match f {
        Filter::Blur(sigma) => filter_reach(f64::from(sigma.0.px())),
        Filter::DropShadow(s) => filter_reach(f64::from(s.blur.0.px())) + f64::from(s.horizontal.px()).abs().max(f64::from(s.vertical.px()).abs()),
        _ => 0.0,
    };
    functions.iter().map(of).sum()
}

pub(crate) struct CanvasFilter {
    // …as it was set, which it reads back as.
    pub(crate) text: String,
    functions: Vec<Filter>,
    // The `<canvas>`, whose document's `<filter>`s a `url()` names: none for an OffscreenCanvas's, for which one names none.
    canvas: Option<NodeId>,
}
impl CanvasFilter {
    // The filter `text` sets, its font-relative lengths of a font of `px` — the context's `font` as it is set (Chrome and
    // Firefox, where HTML has the canvas element's): None where it is no list of filters.
    pub(crate) fn of(scope: &mut v8::PinScope<'_, '_>, text: String, px: f64, canvas: Option<NodeId>) -> Option<CanvasFilter> {
        let cid = crate::dom::realm_id(scope);
        let d = crate::dom::dom(scope);
        let functions = crate::style::parse_filter(d.styles.get(&cid), d.arena.enter(cid), &text, px)?;
        Some(CanvasFilter { text, functions, canvas })
    }
    // Whether it changes what is drawn.
    pub(crate) fn applies(&self) -> bool {
        !self.functions.is_empty()
    }
    // How far from what is drawn it draws, in px — whether it draws whatever the shape is.
    pub(crate) fn reach(&self) -> (f64, bool) {
        (reach(&self.functions), self.functions.iter().any(|f| matches!(f, Filter::Url(_))))
    }
    // The picture `rgba` of `size` px, its corner at `corner` of a canvas of `canvas` px, taken through it: whether an image
    // that taints a canvas is in what comes out.
    pub(crate) fn take(&self, scope: &mut v8::PinScope<'_, '_>, rgba: &mut [u8], corner: [f64; 2], size: [usize; 2], canvas: [usize; 2]) -> Result<bool, Oom> {
        let steps: Vec<Step> = self.functions.iter().filter_map(|f| match f {
            Filter::Url(url) => self.element_step(scope, url, corner, size, canvas),
            _ => function_step(f, &IDENTITY, &AbsoluteColor::BLACK),
        }).collect();
        filtered(scope, rgba, size[0], &steps, Edges::Held)?;
        let arena = &crate::dom::dom(scope).arena;
        Ok(steps.iter().any(|step| step.images().iter().any(|image| match &image.of {
            Source::Element(el) => arena.fe_image_taints(*el),
            Source::Held(held) => held.as_ref().is_some_and(|held| held.tainted),
        })))
    }
    // …through the `<filter>` one of its functions names, the bounding box it is of the canvas's: None for none, or
    // for one of no primitives (Chrome and Firefox).
    fn element_step(&self, scope: &mut v8::PinScope<'_, '_>, url: &style::values::computed::url::ComputedUrl, corner: [f64; 2], size: [usize; 2], canvas: [usize; 2]) -> Option<Step> {
        // (…of the document's tree for a canvas that is in none: Chrome and Firefox)
        let canvas_el = self.canvas?;
        let el = if crate::dom::dom(scope).arena.is_connected(canvas_el) {
            canvas_el
        } else {
            let doc = crate::dom::node_document(scope, canvas_el)?;
            crate::scroll_boxes::document_element(&crate::dom::dom(scope).arena, doc)?
        };
        let rect = canvas.map(|n| n as f64);
        let of = Applied { el, map: [1.0, 0.0, 0.0, 1.0, -corner[0], -corner[1]], rect, bbox: [0.0, 0.0, rect[0], rect[1]], size: size.map(|n| n as f64) };
        crate::rendered::ask_engine(scope, el, |engine, arena, now| {
            engine.flush(arena, now);
            let filter = crate::svg_geometry::with_instance_styles(engine, || crate::svg_geometry::url_target(arena, el, url))?;
            let primitives = |n: &crate::dom::NodeData| n.children.iter().any(|&c| arena.get(c).is_some_and(crate::svg_paint::is_primitive));
            let applies = arena.get(filter).is_some_and(|n| &*n.local_name == "filter" && primitives(n)) && !crate::svg_paint::undone(arena, filter);
            applies.then(|| crate::svg_paint::filter_document(arena, engine, &of, filter, false).map(Step::Svg)).flatten()
        })??
    }
}

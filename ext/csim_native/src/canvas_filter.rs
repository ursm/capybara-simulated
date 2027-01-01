// A 2D context's `filter` (HTML §4.12.5.1.20): a <filter-value-list>, which every drawing operation but `clearRect` and
// `putImageData` goes through before it is composited — its shadow cast by what comes out, the clip and the operator that
// one's (canvas.rs `draw_with`). Of the canvas's pixels, whatever the current transformation matrix. Its steps are the
// painter's (paint/effects.rs `Step`).

use style::color::AbsoluteColor;
use style::values::computed::effects::Filter;
use style::values::computed::url::ComputedUrl;

use crate::canvas::{filter_reach, Edges, Oom};
use crate::dom::{NodeId, RealmArena};
use crate::paint::effects::{filtered, function_step, Step};
use crate::style::StyleEngine;
use crate::svg_paint::{Applied, Source};

// The furthest past the canvas a `<filter>`'s picture goes, in px: no further than the painter goes past the page.
pub(crate) const PAST: f64 = 2048.0;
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
    // How far from what is drawn its functions draw, in px.
    pub(crate) fn reach(&self) -> f64 {
        reach(&self.functions)
    }
    // What a `<filter>` one of them names takes in of a canvas of `canvas` px and what is round it, `[left, top, right, bottom]`,
    // which it may draw anywhere, and with nothing in it: None where they name none.
    pub(crate) fn region(&self, scope: &mut v8::PinScope<'_, '_>, canvas: [usize; 2]) -> Option<[f64; 4]> {
        let named = self.functions.iter().filter_map(|f| if let Filter::Url(url) = f { Some(url) } else { None });
        let regions = named.filter_map(|url| {
            let of = self.applied(scope, [0.0; 2], canvas, canvas)?;
            let [x, y, w, h] = with_element(scope, &of, url, |_, arena, filter| crate::svg_paint::filter_region(arena, filter, &of))?;
            Some([x, y, x + w, y + h])
        });
        regions.reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
    }
    // How far past the edges of a canvas of `canvas` px what is drawn may come to show on it, in px.
    pub(crate) fn past(&self, scope: &mut v8::PinScope<'_, '_>, canvas: [usize; 2]) -> f64 {
        let [w, h] = canvas.map(|n| n as f64);
        let region = self.region(scope, canvas).map_or(0.0, |[l, t, r, b]| (-l).max(-t).max(r - w).max(b - h));
        self.reach() + region.clamp(0.0, PAST)
    }
    // The picture `rgba` of `size` px, its corner at `corner` of a canvas of `canvas` px, taken through it: whether an image
    // that taints a canvas is in what comes out, or a colour made of `currentcolor` (Chrome 159 and Firefox 162).
    pub(crate) fn take(&self, scope: &mut v8::PinScope<'_, '_>, rgba: &mut [u8], corner: [f64; 2], size: [usize; 2], canvas: [usize; 2]) -> Result<bool, Oom> {
        let mut colored = false;
        let steps: Vec<Step> = self.functions.iter().filter_map(|f| match f {
            Filter::Url(url) => {
                let of = self.applied(scope, corner, size, canvas)?;
                let (document, current) = with_element(scope, &of, url, |engine, arena, filter| {
                    let document = crate::svg_paint::filter_document(arena, engine, &of, filter, false)?;
                    Some((document, crate::svg_paint::shows_current_color(arena, filter)))
                })?;
                colored |= current;
                Some(Step::Svg(document))
            }
            _ => function_step(f, &IDENTITY, &AbsoluteColor::BLACK),
        }).collect();
        filtered(scope, rgba, size[0], &steps, Edges::Held)?;
        let arena = &crate::dom::dom(scope).arena;
        Ok(colored || steps.iter().any(|step| step.images().iter().any(|image| match &image.of {
            Source::Element(el) => arena.fe_image_taints(*el),
            Source::Held(held) => held.as_ref().is_some_and(|held| held.tainted),
        })))
    }
    // What a `<filter>` is told it applies to: a picture of `size` px whose corner is at `corner` of a canvas of `canvas` px, the
    // canvas the bounding box.
    fn applied(&self, scope: &mut v8::PinScope<'_, '_>, corner: [f64; 2], size: [usize; 2], canvas: [usize; 2]) -> Option<Applied> {
        // (…of the document's tree for a canvas that is in none: Chrome and Firefox)
        let canvas_el = self.canvas?;
        let el = if crate::dom::dom(scope).arena.is_connected(canvas_el) {
            canvas_el
        } else {
            let doc = crate::dom::node_document(scope, canvas_el)?;
            crate::scroll_boxes::document_element(&crate::dom::dom(scope).arena, doc)?
        };
        let rect = canvas.map(|n| n as f64);
        Some(Applied { el, map: [1.0, 0.0, 0.0, 1.0, -corner[0], -corner[1]], rect, bbox: [0.0, 0.0, rect[0], rect[1]], size: size.map(|n| n as f64) })
    }
}
// What `ask` says of the `<filter>` `url` names in the tree of what it applies to: None for none, or for one of no primitives (Chrome
// and Firefox).
fn with_element<R>(scope: &mut v8::PinScope<'_, '_>, of: &Applied, url: &ComputedUrl, ask: impl Fn(&StyleEngine, &RealmArena, NodeId) -> Option<R>) -> Option<R> {
    crate::rendered::ask_engine(scope, of.el, |engine, arena, now| {
        engine.flush(arena, now);
        crate::svg_geometry::with_instance_styles(engine, || {
            crate::svg_geometry::with_resource(arena, of.el, url, crate::svg_paint::FILTER, |arena, its, filter, n| {
                let primitives = n.children.iter().any(|&c| arena.get(c).is_some_and(crate::svg_paint::is_primitive));
                (primitives && !crate::svg_paint::undone(arena, filter)).then(|| ask(its.unwrap_or(engine), arena, filter)).flatten()
            })?
        })
    })??
}

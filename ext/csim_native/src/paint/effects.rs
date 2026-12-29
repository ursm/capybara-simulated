// The graphical effects of a box: what is done to the picture of its group — the box and all it holds — before that is
// drawn, in their order (Filter Effects 1 §5, Compositing 1 §3.1): its `filter`, the clips it is under and its own, its mask,
// its `opacity`, its `mix-blend-mode`; and its `backdrop-filter` (Filter Effects 2 §2), whose picture of what is under the
// box goes under the group's.
//
// A picture is of what of the group the paint can reach and, where a filter brings in what is around that, of as much more
// (`Painter::needed`) — up to the size of the page and `PAST` px around it (`Painter::made`), past which a blur has spread
// whatever is there thinner than it shows: a filter's cost is of the pixels shown, whatever its radius.
//
// What is behind a group's is what is drawn so far on the surface it goes on, which is its Backdrop Root's or its stacking
// context's. (…an isolated context that is no Backdrop Root one all the same where something blends in it, as Chrome has it.)

use rustc_hash::{FxHashMap, FxHashSet};
use style::color::AbsoluteColor;
use style::computed_values::mix_blend_mode::T as MixBlendMode;
use style::properties::ComputedValues;
use style::values::computed::effects::{Filter, SimpleShadow};
use style::values::computed::url::ComputedUrl;
use style_traits::ToCss;

use super::edges::{self, Piece};
use super::masks::has_mask;
use super::{affine_product, around, overlap, pictures, transformed_bounds, visible, whole_pixels, Cmd, Group, Page, Painter, IDENTITY};
use crate::canvas::{bytes_read, Edges, Image, Oom, Paint, Past, Rgb};
use crate::canvas_path::Ring;
use crate::canvas_state::{CanvasStateHandle, Color};
use crate::dom::{NodeId, RealmArena};
use crate::geometry::{box_style, laid_out_box, render_parent};
use crate::hit_test::Layer;
use crate::style::StyleEngine;
use crate::svg_paint::Applied;

// How far past the page, each way, a filter's picture goes at most — or as far as the page is long, where that is less.
pub(super) const PAST: f64 = 2048.0;

// One step of a filter, as it is taken on a picture's pixels.
pub(crate) enum Step {
    // Each colour the matrix and what is added of it, the alpha a factor of itself.
    Colors { matrix: [[f64; 4]; 3], alpha: f64 },
    // …the luminance of each the depth of a mask (CSS Masking 1 §7.10.1).
    Luminance,
    Blur([f64; 2]),
    Shadow { color: Color, offset: [f64; 2], sigma: [f64; 2] },
    // A `<filter>`: the document that draws the picture through it (svg_paint.rs `filter_document`).
    Svg(crate::svg_paint::Document),
}
impl Step {
    // Each channel a line of itself.
    fn line(slope: f64, more: f64) -> Step {
        Step::Colors { matrix: std::array::from_fn(|k| std::array::from_fn(|j| if j == k { slope } else if j == 3 { more } else { 0.0 })), alpha: 1.0 }
    }
    // Each colour mixed with the grey of its luminance, as much of itself as `kept` says.
    fn saturated(luminance: [f64; 3], kept: f64) -> Step {
        let mixed = |k: usize, j: usize| luminance[j] * (1.0 - kept) + if j == k { kept } else { 0.0 };
        Step::Colors { matrix: std::array::from_fn(|k| [mixed(k, 0), mixed(k, 1), mixed(k, 2), 0.0]), alpha: 1.0 }
    }
    // Whether it draws anything of a picture of nothing.
    pub(super) fn makes_ink(&self) -> bool {
        matches!(self, Step::Svg(_))
    }
    // The images it draws.
    pub(crate) fn images(&self) -> &[crate::svg_paint::Shown] {
        if let Step::Svg(document) = self { &document.images } else { &[] }
    }
    // The pixels `w` wide taken through it.
    fn take(&self, scope: &mut v8::PinScope<'_, '_>, rgba: &mut [u8], w: usize, edges: Edges) -> Result<(), Oom> {
        let byte = |v: f64| v.round_ties_even().clamp(0.0, 255.0) as u8;
        match self {
            Step::Colors { matrix, alpha } => {
                for px in rgba.chunks_exact_mut(4).filter(|px| px[3] > 0) {
                    let [r, g, b] = [px[0], px[1], px[2]].map(f64::from);
                    for (channel, m) in px.iter_mut().zip(matrix) {
                        *channel = byte(m[0] * r + m[1] * g + m[2] * b + m[3] * 255.0);
                    }
                    px[3] = byte(f64::from(px[3]) * alpha);
                }
            }
            Step::Luminance => {
                for px in rgba.chunks_exact_mut(4) {
                    let [r, g, b, a] = [px[0], px[1], px[2], px[3]].map(f64::from);
                    px[3] = byte((0.2125 * r + 0.7154 * g + 0.0721 * b) * a / 255.0);
                }
            }
            Step::Blur(sigma) => crate::canvas::blur_pixels(rgba, w, *sigma, edges)?,
            Step::Shadow { color, offset, sigma } => {
                let [r, g, b] = color.rgb.map(f64::from);
                crate::canvas::drop_shadow(rgba, w, *offset, *sigma, Rgb { r, g, b }, color.a)?;
            }
            Step::Svg(document) => {
                let h = rgba.len() / 4 / w.max(1);
                let source = crate::svg_paint::png([w as u32, h as u32], rgba);
                let drawn = crate::svg_paint::raster(document, [0.0, 0.0, w as f64, h as f64], &pictures(scope, document), &[source]);
                rgba.fill(0);
                if let Some(([x, y, columns, _], pixels)) = drawn {
                    let (x, y, columns) = (x as usize, y as usize, columns as usize);
                    for (row, line) in pixels.chunks_exact(columns * 4).enumerate() {
                        rgba[((y + row) * w + x) * 4..][..columns * 4].copy_from_slice(line);
                    }
                }
            }
        }
        Ok(())
    }
}
// RGBA pixels, rows of `w`, taken through a filter's steps.
pub(crate) fn filtered(scope: &mut v8::PinScope<'_, '_>, rgba: &mut [u8], w: usize, steps: &[Step], edges: Edges) -> Result<(), Oom> {
    steps.iter().try_for_each(|step| step.take(scope, rgba, w, edges))
}

// What is behind a box, as its `backdrop-filter` shows it: the rectangle of the surface `[left, top, width, height]` it is the
// picture of, the filter's steps, and the box's border edge, which it is drawn inside.
pub(super) struct Backdrop {
    pub(super) rect: [f64; 4],
    pub(super) steps: Vec<Step>,
    pub(super) edge: Vec<Ring>,
}
impl Backdrop {
    // …its pixels, of what is drawn on `g` so far: None where nothing is.
    pub(super) fn shown(&self, scope: &mut v8::PinScope<'_, '_>, g: &CanvasStateHandle) -> Option<Vec<u8>> {
        let columns = g.size()[0];
        let [left, top, w, h] = self.rect.map(|v| v as usize);
        let pixels = g.readable_bitmap(scope);
        let pixels = bytes_read(pixels, None)?;
        let rows = pixels.chunks_exact(columns * 4).skip(top).take(h);
        let mut rgba: Vec<u8> = rows.flat_map(|row| &row[left * 4..][..w * 4]).copied().collect();
        filtered(scope, &mut rgba, w, &self.steps, Edges::Mirrored).ok().map(|()| rgba)
    }
    // …which it is drawn as on the surface `g` of the group, whose corner is at `from` of the one it is behind.
    pub(super) fn draw(&self, scope: &mut v8::PinScope<'_, '_>, g: &CanvasStateHandle, rgba: Vec<u8>, from: [f64; 2]) {
        let [.., w, h] = self.rect;
        let (iw, ih) = (w as usize, h as usize);
        g.set_matrix([1.0, 0.0, 0.0, 1.0, -from[0], -from[1]]);
        let image = Image { px: rgba.into(), iw, ih, src: [0.0, 0.0, w, h], dst: self.rect, scale: (1.0, 1.0), smooth: false, past: [Past::Held(0, iw), Past::Held(0, ih)] };
        crate::canvas::paint_rings(scope, g, &self.edge, false, Paint::Image(image));
    }
}

// What effects are of: an element's box, or its `::backdrop` (`of_box` false) — its style, its border box, and the maps that
// put it in the viewport, `m`, and on the canvas — and the bounding box of what a `<filter>` it names is applied to, where that
// is not its border box (`Painter::measure`).
#[derive(Clone, Copy)]
pub(super) struct Subject<'s> {
    pub(super) el: NodeId,
    pub(super) of_box: bool,
    pub(super) s: &'s ComputedValues,
    pub(super) rect: [f64; 4],
    pub(super) m: [f64; 6],
    pub(super) map: [f64; 6],
    pub(super) bbox: Option<[f64; 4]>,
}
impl Subject<'_> {
    pub(super) fn pieces(&self, arena: &RealmArena) -> Vec<Piece> {
        if self.of_box { edges::pieces(arena, self.el, self.s, self.rect, &self.map) } else { vec![Piece::unbroken(self.s, self.rect, [0.0; 4], [0.0; 4])] }
    }
    // …as a `<mask>` or a `<filter>` it names is told of it, for a picture of `size` whose corner is at `from` of the canvas.
    pub(super) fn applied(&self, from: [f64; 2], size: [f64; 2]) -> Applied {
        let zoom = f64::from(self.s.effective_zoom.value());
        let [x, y, w, h] = self.rect;
        let map = affine_product(&[1.0, 0.0, 0.0, 1.0, -from[0], -from[1]], &affine_product(&self.map, &[zoom, 0.0, 0.0, zoom, x, y]));
        let bbox = self.bbox.unwrap_or([0.0, 0.0, w, h]).map(|v| v / zoom);
        Applied { el: self.el, map, rect: [w / zoom, h / zoom], bbox, size }
    }
}
// What a filter function does to a picture, in px of it that `map` makes of the function's; a colour's `currentcolor` `current`.
// (…None for a `url()`, which is a `<filter>`'s to say)
pub(crate) fn function_step(f: &Filter, map: &[f64; 6], current: &AbsoluteColor) -> Option<Step> {
    Some(match f {
        Filter::Blur(sigma) => Step::Blur(deviation(map, f64::from(sigma.0.px()))),
        Filter::Brightness(by) => Step::line(f64::from(by.0), 0.0),
        Filter::Contrast(by) => Step::line(f64::from(by.0), 0.5 - 0.5 * f64::from(by.0)),
        Filter::Invert(by) => Step::line(1.0 - 2.0 * f64::from(by.0), f64::from(by.0)),
        Filter::Grayscale(by) => Step::saturated([0.2126, 0.7152, 0.0722], 1.0 - f64::from(by.0)),
        Filter::Saturate(by) => Step::saturated([0.213, 0.715, 0.072], f64::from(by.0)),
        Filter::Sepia(by) => {
            const SEPIA: [[f64; 3]; 3] = [[0.393, 0.769, 0.189], [0.349, 0.686, 0.168], [0.272, 0.534, 0.131]];
            let by = f64::from(by.0);
            let mixed = |k: usize, j: usize| SEPIA[k][j] * by + if j == k { 1.0 - by } else { 0.0 };
            Step::Colors { matrix: std::array::from_fn(|k| [mixed(k, 0), mixed(k, 1), mixed(k, 2), 0.0]), alpha: 1.0 }
        }
        Filter::HueRotate(by) => {
            const GREY: [f64; 3] = [0.213, 0.715, 0.072];
            const SINE: [[f64; 3]; 3] = [[-0.213, -0.715, 0.928], [0.143, 0.140, -0.283], [-0.787, 0.715, 0.072]];
            let (sin, cos) = by.radians64().sin_cos();
            let turned = |k: usize, j: usize| GREY[j] + cos * (if j == k { 1.0 } else { 0.0 } - GREY[j]) + sin * SINE[k][j];
            Step::Colors { matrix: std::array::from_fn(|k| [turned(k, 0), turned(k, 1), turned(k, 2), 0.0]), alpha: 1.0 }
        }
        Filter::Opacity(by) => Step::Colors { matrix: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]], alpha: f64::from(by.0) },
        Filter::DropShadow(shadow) => {
            let (offset, sigma) = shadowed(map, shadow);
            Step::Shadow { color: Color::of(shadow.color.resolve_to_absolute(current)), offset, sigma }
        }
        Filter::Url(_) => return None,
    })
}
// A deviation of a blur in px of the canvas each way.
fn deviation([a, b, c, d, ..]: &[f64; 6], sigma: f64) -> [f64; 2] {
    [sigma * a.hypot(*c), sigma * b.hypot(*d)]
}
// A `drop-shadow()`: its offset and deviation there.
fn shadowed(map: &[f64; 6], shadow: &SimpleShadow) -> ([f64; 2], [f64; 2]) {
    let [a, b, c, d, ..] = map;
    let (x, y) = (f64::from(shadow.horizontal.px()), f64::from(shadow.vertical.px()));
    ([a * x + c * y, b * x + d * y], deviation(map, f64::from(shadow.blur.0.px())))
}
// `r` grown as far as a blur of these deviations reaches; and moved.
fn blurred([x, y, w, h]: [f64; 4], sigma: [f64; 2]) -> [f64; 4] {
    let [dx, dy] = sigma.map(|sigma| if sigma > 0.0 { crate::canvas::filter_reach(sigma) } else { 0.0 });
    [x - dx, y - dy, w + 2.0 * dx, h + 2.0 * dy]
}
fn moved([x, y, w, h]: [f64; 4], [dx, dy]: [f64; 2]) -> [f64; 4] {
    [x + dx, y + dy, w, h]
}

// What clips `chain` leave of the rectangle of the canvas between these edges, as the edges of what is around it: None for
// nothing.
fn left_by(chain: &[Cmd], rect: [f64; 4]) -> Option<[f64; 4]> {
    let (mut map, mut left) = (IDENTITY, rect);
    for cmd in chain {
        match cmd {
            Cmd::Matrix(m) => map = *m,
            Cmd::Clip(region) => left = overlap(left, region.under(&map).bounds()?),
            _ => {}
        }
    }
    (left[2] >= left[0] && left[3] >= left[1]).then_some(left)
}

// Whether a box of style `s` is drawn as one picture, of what is in it too.
pub(super) fn groups(s: &ComputedValues) -> bool {
    let effects = s.get_effects();
    effects.opacity < 1.0 || !effects.filter.0.is_empty() || !effects.backdrop_filter.0.is_empty() || blends(s) || has_mask(s)
}
pub(super) fn blends(s: &ComputedValues) -> bool {
    s.get_effects().mix_blend_mode != MixBlendMode::Normal
}
pub(super) fn refers(s: &ComputedValues) -> bool {
    s.get_effects().filter.0.iter().any(|f| matches!(f, Filter::Url(_)))
}
pub(super) fn filters_backdrop(s: &ComputedValues) -> bool {
    !s.get_effects().backdrop_filter.0.is_empty()
}
// What makes a box a Backdrop Root.
const ROOTS: [&str; 7] = ["filter", "opacity", "mask", "mask-image", "clip-path", "backdrop-filter", "mix-blend-mode"];
// Whether one is a Backdrop Root (Filter Effects 2 §3): for its effects, its clip, or a `will-change` that promises some.
fn is_backdrop_root(s: &ComputedValues) -> bool {
    let will_change = &s.get_box().will_change;
    groups(s) || crate::clip_path::clips(s) || will_change.to_css_string().split(", ").any(|name| ROOTS.contains(&name))
}
// The operator a blend mode is on a canvas.
pub(super) fn operator(mode: &impl ToCss) -> &'static str {
    let mode = mode.to_css_string();
    if mode == "plus-lighter" {
        return "lighter";
    }
    crate::canvas_state::COMPOSITE_OPS.iter().find(|op| **op == mode).copied().unwrap_or("source-over")
}

// The boxes that are one picture for what is in them: the stacking context each of `blended` blends in ("everything in CSS that
// creates a stacking context must be considered an 'isolated' group": Compositing 1 §3.2), and the Backdrop Root of each of
// `through`, which filters what is behind it — none for what is in the top layer, over the whole page, nor for what no box but
// the root is around: the canvas is under it (Chrome, and WPT's backdrop-filter tests), but a frame's, which has none (`framed`).
pub(super) fn isolated_by(arena: &RealmArena, painting: &crate::hit_test::Painting<'_>, root: Option<NodeId>, framed: bool, blended: &[NodeId], through: &[NodeId]) -> FxHashSet<NodeId> {
    let above = |id: NodeId, isolates: &dyn Fn(NodeId, &ComputedValues) -> bool| {
        let mut up = std::iter::successors(render_parent(arena, id), |&at| render_parent(arena, at));
        up.find(|&at| Some(at) == root || (laid_out_box(arena, at).is_some() && box_style(arena, at).is_some_and(|s| isolates(at, &s))))
    };
    let contexts = blended.iter().filter_map(|&id| above(id, &|at, s| painting.establishes(at, s)));
    // (…by its style, or by an animation of it still in effect: "as though the target element has a corresponding will-change
    // property", Web Animations 1 §5.7)
    let properties = ROOTS.map(str::to_owned);
    let roots = through.iter().filter_map(|&id| above(id, &|at, s| is_backdrop_root(s) || painting.animates(at, &properties))).filter(|&at| framed || Some(at) != root);
    contexts.chain(roots).collect()
}

impl Painter<'_> {
    // The group of `el` — what `paint` paints, which inks the rectangle `ink` of the canvas at most — drawn with its effects,
    // `opacity` for its own.
    pub(super) fn paint_group(&mut self, el: NodeId, opacity: f64, ink: [f64; 4], paint: impl FnOnce(&mut Self)) {
        let Some((s, rect)) = box_style(self.arena, el).zip(laid_out_box(self.arena, el)) else { return };
        let of = self.subject(el, &s, rect);
        self.composite(&of, opacity, ink, paint);
    }
    fn subject<'s>(&self, el: NodeId, s: &'s ComputedValues, rect: [f64; 4]) -> Subject<'s> {
        let m = crate::geometry::paint_transform(self.arena, el).flatten().unwrap_or(IDENTITY);
        Subject { el, of_box: true, s, rect, m, map: affine_product(&self.view.map, &m), bbox: self.boxes.get(&el).copied() }
    }
    // The functions of a filter — none where it names a `<filter>` that is none: "then the whole filter chain is ignored. No
    // filter is applied to the object" (Filter Effects 1 §5).
    fn functions<'s>(&self, el: NodeId, filter: &'s [Filter]) -> &'s [Filter] {
        let named = |f: &Filter| !matches!(f, Filter::Url(url) if self.with_filter(el, url, |_, _, _| ()).is_none());
        if filter.iter().all(named) { filter } else { &[] }
    }
    // What `ask` says of the `<filter>` `url` names for `el`, with its document's arena and engine.
    fn with_filter<R>(&self, el: NodeId, url: &ComputedUrl, ask: impl Fn(&RealmArena, &StyleEngine, NodeId) -> R) -> Option<R> {
        self.with_resource(el, url, crate::svg_paint::FILTER, ask)
    }
    // What the filter of the group of `el` makes of ink in the rectangle `ink` of the canvas can reach.
    pub(super) fn spread_by(&self, el: NodeId, ink: [f64; 4]) -> [f64; 4] {
        let Some((s, rect)) = box_style(self.arena, el).filter(|s| !s.get_effects().filter.0.is_empty()).zip(laid_out_box(self.arena, el)) else { return ink };
        self.spread(&self.subject(el, &s, rect), self.functions(el, &s.get_effects().filter.0), ink)
    }
    // The bounding box of each of `referring`, which are drawn through a `<filter>`, `[left, top, right, bottom]` from the corner
    // of its border box: around what it and all in it inks, clipped as it is in it (Chrome and Firefox, where SVG 2 §8.10 has only
    // SVG's). Those in others first, which their own filters spread the ink of.
    pub(super) fn measure(&mut self, page: &Page<'_>, referring: &[NodeId]) {
        if referring.is_empty() {
            return;
        }
        let mut layers: FxHashMap<NodeId, Vec<(usize, Vec<NodeId>)>> = referring.iter().map(|&el| (el, Vec::new())).collect();
        for (i, &layer) in page.layers.iter().enumerate() {
            let groups = self.groups_of(layer);
            for (depth, el) in groups.iter().enumerate() {
                if let Some(layers) = layers.get_mut(el) {
                    layers.push((i, groups[depth + 1..].to_vec()));
                }
            }
        }
        let (view, within) = (self.view, self.within);
        for &el in referring.iter().rev() {
            let Some([x, y, w, h]) = laid_out_box(self.arena, el) else { continue };
            // (…on a canvas of its own, from that corner)
            let m = crate::geometry::paint_transform(self.arena, el).flatten().unwrap_or(IDENTITY);
            let Some(back) = crate::canvas_path::invert(&affine_product(&m, &[1.0, 0.0, 0.0, 1.0, x, y])) else { continue };
            self.view.map = back;
            self.within = Some(el);
            let mut bbox = [0.0, 0.0, w, h];
            for (i, groups) in layers.remove(&el).unwrap_or_default() {
                let (Layer::Box(at) | Layer::Content(at) | Layer::Outline(at) | Layer::Collapsed(at)) = page.layers[i] else { continue };
                let mut inked = Vec::new();
                self.reached_by(page, i, bbox, true, &mut |b| inked.push(b));
                let clips = self.clip_chain(at, None, matches!(page.layers[i], Layer::Content(_)));
                for [x, y, w, h] in inked.into_iter().filter(|r| r[2] > 0.0 && r[3] > 0.0) {
                    let Some([left, top, right, bottom]) = left_by(&clips, [x, y, x + w, y + h]) else { continue };
                    let ink = [left, top, right - left, bottom - top];
                    bbox = around(bbox, groups.iter().rev().fold(ink, |r, &group| self.spread_by(group, r)));
                }
            }
            let [x, y, w, h] = bbox;
            self.boxes.insert(el, [x, y, x + w, y + h]);
        }
        (self.view, self.within) = (view, within);
    }
    // What `paint` paints of `of`, which inks the rectangle `ink` of the canvas at most, drawn with its effects at
    // `opacity`.
    pub(super) fn composite(&mut self, of: &Subject<'_>, opacity: f64, ink: [f64; 4], paint: impl FnOnce(&mut Self)) {
        let effects = of.s.get_effects();
        if opacity <= 0.0 {
            return;
        }
        let filter = self.functions(of.el, &effects.filter.0);
        let backdrop = self.functions(of.el, &effects.backdrop_filter.0);
        // (…what is around the box clips what its filters make of it, and not what they are of: the containing block of all in it
        // — where another group may hold a box that what is around it does not clip. A clip path cuts either's picture, not each
        // layer of it, whose edge would show what is under the last)
        let clipped = of.of_box && !(filter.is_empty() && backdrop.is_empty());
        let cut = of.of_box && !clipped && crate::clip_path::clips(of.s);
        if cut {
            self.cut.push(of.el);
        }
        let within = if clipped { self.within.replace(of.el) } else { self.within };
        let made = self.made(self.spread(of, filter, ink), self.needed(of, filter));
        let behind = if backdrop.is_empty() { None } else { self.backdrop(of, backdrop) };
        let made = self.picture(made, |p| {
            paint(p);
            p.list.clips(Vec::new());
        });
        self.within = within;
        if cut {
            self.cut.pop();
        }
        let Some((list, rect)) = made else { return };
        let steps = self.steps(of, filter, rect, false);
        let mask = self.mask_of(of, rect);
        let clips = if clipped {
            self.clip_chain(of.el, None, false)
        } else if cut {
            self.own_clips(of.el)
        } else {
            Vec::new()
        };
        self.list.clips(clips);
        self.under_op(operator(&effects.mix_blend_mode), |p| p.list.group(Group { behind, steps, mask, opacity, ..Group::of(list, rect) }));
    }
    // What `draw` draws composited by the operator `op`.
    pub(super) fn under_op(&mut self, op: &'static str, draw: impl FnOnce(&mut Self)) {
        const OVER: &str = "source-over";
        if op == OVER {
            return draw(self);
        }
        self.list.cmds.push(Cmd::Op(op));
        draw(self);
        self.list.cmds.push(Cmd::Op(OVER));
    }

    // What the filter of `of` makes of ink in the rectangle `ink` of the canvas can reach…
    fn spread(&self, of: &Subject<'_>, filter: &[Filter], ink: [f64; 4]) -> [f64; 4] {
        filter.iter().fold(ink, |r, f| self.passed(of, f, r, 1.0))
    }
    // …and what it takes of the canvas to know what of that the paint can reach.
    fn needed(&self, of: &Subject<'_>, filter: &[Filter]) -> [f64; 4] {
        filter.iter().rev().fold(self.everywhere(), |r, f| self.passed(of, f, r, -1.0))
    }
    // …of one function: a shadow the way it is cast, or (`way` -1) back.
    fn passed(&self, of: &Subject<'_>, f: &Filter, r: [f64; 4], way: f64) -> [f64; 4] {
        match f {
            Filter::Blur(sigma) => blurred(r, deviation(&of.map, f64::from(sigma.0.px()))),
            Filter::DropShadow(shadow) => {
                let (offset, sigma) = shadowed(&of.map, shadow);
                around(r, blurred(moved(r, offset.map(|v| v * way)), sigma))
            }
            // (…a `<filter>`, which can move what it draws anywhere in its region)
            Filter::Url(url) => {
                let applied = of.applied([0.0; 2], [0.0; 2]);
                let region = self.with_filter(of.el, url, |arena, _, filter| crate::svg_paint::filter_region(arena, filter, &applied));
                region.flatten().map_or(r, |region| around(r, transformed_bounds(&applied.map, region)))
            }
            _ => r,
        }
    }
    // The edges of the picture of both `spread` and `needed` — no larger than the page and what is around it, in which it is
    // where it would be (`View::limit`): one long and thin, of a box far from the shadow it casts, is as it is.
    fn made(&self, spread: [f64; 4], needed: [f64; 4]) -> [f64; 4] {
        let area = |[left, top, right, bottom]: [f64; 4]| (right - left).max(0.0) * (bottom - top).max(0.0);
        let made = overlap(whole_pixels(spread), whole_pixels(needed));
        if area(made) <= area(self.view.limit) { made } else { overlap(made, self.view.limit) }
    }
    // All the paint can reach.
    pub(super) fn everywhere(&self) -> [f64; 4] {
        let [left, top, right, bottom] = self.view.reach;
        [left, top, right - left, bottom - top]
    }
    // The steps of a filter on a picture of the rectangle `rect` of the canvas.
    fn steps(&self, of: &Subject<'_>, filter: &[Filter], rect: [f64; 4], srgb: bool) -> Vec<Step> {
        filter.iter().filter_map(|f| self.step(of, f, rect, srgb)).collect()
    }
    // …each function's as the equivalent `<filter>` has it (Filter Effects 1 §6.1, §13.1), in sRGB; a `<filter>`'s in the space
    // its primitives name, or in that too (`srgb`).
    fn step(&self, of: &Subject<'_>, f: &Filter, [left, top, w, h]: [f64; 4], srgb: bool) -> Option<Step> {
        let Filter::Url(url) = f else { return function_step(f, &of.map, &of.s.clone_color()) };
        let applied = of.applied([left, top], [w, h]);
        let document = self.with_filter(of.el, url, |arena, engine, filter| {
            (!crate::svg_paint::undone(arena, filter)).then(|| crate::svg_paint::filter_document(arena, engine, &applied, filter, srgb)).flatten()
        });
        document.flatten().map(Step::Svg)
    }

    // What the `backdrop-filter` of `of` shows, for the picture of the box's group: what is behind its border edge — as far as
    // the paint can reach, and not only what the clips it is under show, past which the blur mirrors it (Filter Effects 2 §2.1's
    // "clipped, transformed border box" as WPT's backdrop-filter-edge-behavior.html and Chrome have it) — "in the sRGB color
    // space", a `<filter>`'s primitives too (Chrome). None for a box that shows none, a hidden one among them.
    fn backdrop(&mut self, of: &Subject<'_>, filter: &[Filter]) -> Option<Backdrop> {
        if !visible(of.s) || (of.of_box && self.skipped.node(self.arena, of.el)) {
            return None;
        }
        let pieces = of.pieces(self.arena);
        let around = pieces.iter().map(|p| p.edge.rect).reduce(around)?;
        let [left, top, right, bottom] = overlap(self.view.reach, whole_pixels(transformed_bounds(&of.map, around)));
        if !(right > left && bottom > top) {
            return None;
        }
        let rect = [left, top, right - left, bottom - top];
        let [a, b, c, d, e, f] = of.map;
        let edge = pieces.iter().flat_map(|p| p.edge.rings()).map(|ring| ring.into_iter().map(|(x, y)| (a * x + c * y + e, b * x + d * y + f)).collect()).collect();
        Some(Backdrop { rect, steps: self.steps(&Subject { bbox: None, ..*of }, filter, rect, true), edge })
    }
}

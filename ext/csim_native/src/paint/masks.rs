// The masks of a box (CSS Masking 1 §4): the images of its `mask-image`, laid out as a background's layers are
// (paint/background.rs) and put together as `mask-composite` says, are a picture as deep as the box and all it holds show —
// its group's (paint/effects.rs) — a `<mask>` it names a layer among them, drawn over all of its own region (svg_paint.rs
// `mask_document`).

use style::computed_values::background_origin::single_value::T as BackgroundOrigin;
use style::computed_values::mask_composite::single_value::T as MaskComposite;
use style::computed_values::mask_mode::single_value::T as MaskMode;
use style::computed_values::mask_origin::single_value::T as MaskOrigin;
use style::properties::ComputedValues;
use style::values::computed::Image as CssImage;
use style::values::specified::background::BackgroundClip;

use super::background::{edge, mask_layer, nth};
use super::edges::{block_runs, Piece, Rounded};
use super::effects::{Step, Subject};
use super::{affine_product, transformed_bounds, Cmd, Group, List, Painter, Svg, IDENTITY};
use crate::canvas_state::Color;
use crate::svg_paint::Masked;

// Whether a box of style `s` is masked.
pub(super) fn has_mask(s: &ComputedValues) -> bool {
    s.get_svg().mask_image.0.iter().any(|image| !matches!(image, CssImage::None))
}

// What the layers of a mask are laid out in: the pieces of a CSS box, or the boxes of an SVG element — its fill box, its stroke box
// and its view box.
enum Boxes<'a> {
    Css(&'a [Piece]),
    Svg([[f64; 4]; 3]),
}

impl Painter<'_> {
    // What of the rectangle `[left, top, w, h]` of the canvas the mask of `of` shows — None for a box of none.
    pub(super) fn mask_of(&mut self, of: &Subject<'_>, rect @ [left, top, w, h]: [f64; 4]) -> Option<List> {
        if !has_mask(of.s) {
            return None;
        }
        let mut pieces = of.pieces(self.arena);
        if of.of_box {
            pieces.extend(block_runs(self.arena, of.el, of.s, &of.map));
        }
        self.picture([left, top, left + w, top + h], |p| p.paint_mask(of, rect, &Boxes::Css(&pieces))).map(|(list, _)| list)
    }
    // …and the mask of an SVG element, a picture for the `rect` of it.
    pub(super) fn svg_mask(&mut self, Masked { el, s, map, vp, boxes, rect }: &Masked) -> Option<(List, [f64; 4])> {
        let zoom = f64::from(s.effective_zoom.value());
        let map = affine_product(map, &[1.0 / zoom, 0.0, 0.0, 1.0 / zoom, 0.0, 0.0]);
        let m = affine_product(&crate::canvas_path::invert(&self.view.map)?, &map);
        let boxes = boxes.map(|b| b.map(|v| v * zoom));
        let [x, y, w, h] = boxes[0];
        let of = Subject { el: *el, of_box: false, s, rect: [0.0, 0.0, vp[0] * zoom, vp[1] * zoom], m, map, bbox: Some([x, y, x + w, y + h]) };
        let [left, top, w, h] = *rect;
        self.picture([left, top, left + w, top + h], |p| p.paint_mask(&of, *rect, &Boxes::Svg(boxes)))
    }
    // Its layers, the last first, each composited with those under it, which are drawn already.
    fn paint_mask(&mut self, of: &Subject<'_>, rect: [f64; 4], boxes: &Boxes<'_>) {
        let svg = of.s.get_svg();
        let last = svg.mask_image.0.len() - 1;
        for i in (0..=last).rev() {
            let op = match *nth(&svg.mask_composite.0, i) {
                _ if i == last => "source-over",
                MaskComposite::Add => "source-over",
                MaskComposite::Subtract => "source-out",
                MaskComposite::Intersect => "source-in",
                MaskComposite::Exclude => "xor",
            };
            if op == "source-over" {
                self.paint_mask_layer(of, rect, boxes, i);
            } else if let Some((list, at)) = self.apart(self.everywhere(), |p| p.paint_mask_layer(of, rect, boxes, i)) {
                self.under_op(op, |p| p.list.group(Group::of(list, at)));
            }
        }
    }
    // …an image by its alpha unless told otherwise, a `<mask>` as its `mask-type` says unless it is.
    fn paint_mask_layer(&mut self, of: &Subject<'_>, rect: [f64; 4], boxes: &Boxes<'_>, i: usize) {
        let (s, m) = (of.s, of.m);
        let svg = s.get_svg();
        let mode = *nth(&svg.mask_mode.0, i);
        // (…of a CSS box, for its border box, whatever a filter of it is of)
        let bbox = if matches!(boxes, Boxes::Svg(_)) { of.bbox } else { None };
        if self.paint_mask_element(&Subject { bbox, ..*of }, rect, &svg.mask_image.0[i], mode) {
            return;
        }
        let image = |p: &mut Self| {
            let under = p.under(Some(&m));
            p.list.cmds.push(under);
            let clip = *nth(&svg.mask_clip.0, i);
            let everything = (clip == BackgroundClip::NoClip).then(|| Rounded::square(p.canvas_under(&m)));
            match boxes {
                Boxes::Css(pieces) => {
                    for piece in *pieces {
                        p.paint_layer(s, &mask_layer(s, i), piece, &everything.unwrap_or_else(|| edge(piece, clip)), Some(m));
                    }
                }
                // (…the boxes of CSS as those of SVG they stand for: §7.5, §7.6)
                Boxes::Svg([fill, stroke, view]) => {
                    let shown = match clip {
                        BackgroundClip::ContentBox | BackgroundClip::PaddingBox | BackgroundClip::FillBox => fill,
                        BackgroundClip::ViewBox => view,
                        _ => stroke,
                    };
                    // (…a stroke's, asked for as the border box's, that of a line which has no other nothing: Chrome and Firefox)
                    let flat = fill[2] <= 0.0 || fill[3] <= 0.0;
                    let area = match nth(&svg.mask_origin.0, i) {
                        MaskOrigin::BorderBox if flat => fill,
                        MaskOrigin::ContentBox | MaskOrigin::PaddingBox | MaskOrigin::FillBox => fill,
                        MaskOrigin::ViewBox => view,
                        MaskOrigin::BorderBox | MaskOrigin::StrokeBox => stroke,
                    };
                    let mut layer = mask_layer(s, i);
                    layer.origin = BackgroundOrigin::BorderBox;
                    p.paint_layer(s, &layer, &Piece::unbroken(s, *area, [0.0; 4], [0.0; 4]), &everything.unwrap_or_else(|| Rounded::square(*shown)), Some(m));
                }
            }
        };
        if mode != MaskMode::Luminance {
            image(self);
        } else if let Some((list, rect)) = self.apart(self.everywhere(), image) {
            self.list.group(Group { steps: vec![Step::Luminance], ..Group::of(list, rect) });
        }
    }
    // The `<mask>` an `image` of a mask names, where it does, and whether it does: a reference to anything else of the document is
    // an image that is none, and shows nothing.
    fn paint_mask_element(&mut self, of: &Subject<'_>, [left, top, w, h]: [f64; 4], image: &CssImage, mode: MaskMode) -> bool {
        let CssImage::Url(url) = image else { return false };
        let by_alpha = match mode {
            MaskMode::MatchSource => None,
            mode => Some(mode == MaskMode::Alpha),
        };
        let applied = of.applied([left, top], [w, h]);
        // (…of a box of no size, which bounding box units cannot be of, none: the box as it is, in Chrome and Firefox)
        let [x0, y0, x1, y1] = applied.bbox;
        let sizeless = x1 <= x0 && y1 <= y0;
        let drawn = self.with_resource(of.el, url, crate::svg_paint::MASK, |arena, engine, mask| {
            let units = |name: &str, or: &str| arena.get(mask).and_then(|n| n.plain_attr(name)).unwrap_or(or) == "objectBoundingBox";
            let boxed = units("maskUnits", "objectBoundingBox") || units("maskContentUnits", "userSpaceOnUse");
            (!(sizeless && boxed)).then(|| crate::svg_paint::mask_document(arena, engine, &applied, mask, by_alpha))
        });
        match drawn {
            None => return false,
            Some(None) => {
                let black = self.list.color(Color::of(style::color::AbsoluteColor::BLACK));
                self.list.cmds.extend([Cmd::Save, Cmd::Matrix(IDENTITY), Cmd::FillRect(black, [0.0, 0.0, w, h]), Cmd::Restore]);
            }
            Some(Some(document)) => {
                let Some(document) = document else { return true };
                self.list.cmds.push(Cmd::Svg(self.list.svgs.len()));
                self.list.svgs.push(Svg { document, limit: [0.0, 0.0, w, h], objects: Vec::new() });
            }
        }
        true
    }
    // All the paint can reach, in the space `m` maps to the page.
    fn canvas_under(&self, m: &[f64; 6]) -> [f64; 4] {
        let [left, top, right, bottom] = self.view.reach;
        let back = crate::canvas_path::invert(&affine_product(&self.view.map, m));
        back.map_or([0.0; 4], |back| transformed_bounds(&back, [left, top, right - left, bottom - top]))
    }
}

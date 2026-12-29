// The masks of a box (CSS Masking 1 §4): the images of its `mask-image`, laid out as a background's layers are
// (paint/background.rs) and put together as `mask-composite` says, are a picture as deep as the box and all it holds show —
// its group's (paint/effects.rs) — a `<mask>` it names a layer among them, drawn over all of its own region (svg_paint.rs
// `mask_document`).

use style::computed_values::mask_composite::single_value::T as MaskComposite;
use style::computed_values::mask_mode::single_value::T as MaskMode;
use style::properties::ComputedValues;
use style::values::computed::Image as CssImage;
use style::values::specified::background::BackgroundClip;

use super::background::{edge, mask_layer, nth};
use super::edges::{Piece, Rounded};
use super::effects::{Step, Subject};
use super::{affine_product, transformed_bounds, Cmd, Group, List, Painter, Svg, IDENTITY};
use crate::canvas_state::Color;

// Whether a box of style `s` is masked.
pub(super) fn has_mask(s: &ComputedValues) -> bool {
    s.get_svg().mask_image.0.iter().any(|image| !matches!(image, CssImage::None))
}

impl Painter<'_> {
    // What of the rectangle `[left, top, w, h]` of the canvas the mask of `of` shows — None for a box of none.
    pub(super) fn mask_of(&mut self, of: &Subject<'_>, rect @ [left, top, w, h]: [f64; 4]) -> Option<List> {
        if !has_mask(of.s) {
            return None;
        }
        let pieces = of.pieces(self.arena);
        self.picture([left, top, left + w, top + h], |p| p.paint_mask(of, rect, &pieces)).map(|(list, _)| list)
    }
    // Its layers, the last first, each composited with those under it, which are drawn already.
    fn paint_mask(&mut self, of: &Subject<'_>, rect: [f64; 4], pieces: &[Piece]) {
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
                self.paint_mask_layer(of, rect, pieces, i);
            } else if let Some((list, at)) = self.apart(self.everywhere(), |p| p.paint_mask_layer(of, rect, pieces, i)) {
                self.under_op(op, |p| p.list.group(Group::of(list, at)));
            }
        }
    }
    // …an image by its alpha unless told otherwise, a `<mask>` as its `mask-type` says unless it is.
    fn paint_mask_layer(&mut self, of: &Subject<'_>, rect: [f64; 4], pieces: &[Piece], i: usize) {
        let (s, m) = (of.s, of.m);
        let svg = s.get_svg();
        let mode = *nth(&svg.mask_mode.0, i);
        if self.paint_mask_element(of, rect, &svg.mask_image.0[i], mode) {
            return;
        }
        let image = |p: &mut Self| {
            let under = p.under(Some(&m));
            p.list.cmds.push(under);
            for piece in pieces {
                let shown = match *nth(&svg.mask_clip.0, i) {
                    BackgroundClip::NoClip => Rounded::square(p.canvas_under(&m)),
                    clip => edge(piece, clip),
                };
                p.paint_layer(s, &mask_layer(s, i), piece, &shown, Some(m));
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
        // (…of a box of no size, which bounding box units cannot be of, none: the box as it is, in Chrome and Firefox)
        let sizeless = of.rect[2] <= 0.0 && of.rect[3] <= 0.0;
        let applied = Subject { bbox: None, ..*of }.applied([left, top], [w, h]);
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

// A box's backgrounds (CSS Backgrounds 3 §2): its colour, and over it the images of its layers, the first on top — each
// placed in its positioning area, sized, repeated, and clipped to one of the box's edges, or to its text and to what its
// borders cover (Backgrounds 4 `background-clip: border-area text`). A `mask-image`'s layers are laid out alike (paint/masks.rs).

use style::computed_values::background_attachment::single_value::T as Attachment;
use style::computed_values::background_blend_mode::single_value::T as BackgroundBlendMode;
use style::computed_values::background_origin::single_value::T as BackgroundOrigin;
use style::computed_values::mask_origin::single_value::T as MaskOrigin;
use style::properties::ComputedValues;
use style::values::computed::background::BackgroundSize;
use style::values::computed::{Image as CssImage, Length, LengthPercentage};
use style::values::generics::length::GenericLengthPercentageOrAuto;
use style::values::specified::background::{BackgroundClip, BackgroundRepeat, BackgroundRepeatKeyword};

use super::edges::{Piece, Rounded};
use super::images::{source, Tile};
use super::{affine_product, Cmd, Group, Page, Painter, IDENTITY};
use crate::dom::{NaturalSize, NodeId};
use crate::image_requests::{Mode, ANONYMOUS, NO_CORS};

// One layer, of a background or a mask.
pub(super) struct Layer<'a> {
    pub(super) image: &'a CssImage,
    // The CORS mode its URL was asked for under.
    mode: Mode,
    position: [&'a LengthPercentage; 2],
    size: &'a BackgroundSize,
    repeat: BackgroundRepeat,
    pub(super) origin: BackgroundOrigin,
    fixed: bool,
}
// Item `i` of a list as long as another's by its repeating (§2.1).
pub(super) fn nth<T>(list: &[T], i: usize) -> &T {
    &list[i % list.len()]
}

// Whether a box of style `s` has any background to paint.
pub(crate) fn has_background(s: &ComputedValues) -> bool {
    s.resolve_color(&s.get_background().background_color).alpha > 0.0 || has_images(s)
}
// Whether some of it is clipped to the box's text.
pub(super) fn is_through_text(s: &ComputedValues) -> bool {
    s.get_background().background_clip.0.iter().any(BackgroundClip::has_text)
}
pub(super) fn has_images(s: &ComputedValues) -> bool {
    s.get_background().background_image.0.iter().any(|image| !matches!(image, CssImage::None))
}

// Whether a style is a `::first-line`'s.
fn of_first_line(s: &ComputedValues) -> bool {
    s.pseudo().is_some_and(|pseudo| pseudo == style::selector_parser::PseudoElement::FirstLine)
}

impl Painter<'_> {
    // The background of `el`, of style `s`, in each of its `pieces`, drawn under `m`.
    pub(super) fn paint_background(&mut self, page: Option<&Page<'_>>, el: NodeId, s: &ComputedValues, pieces: &[Piece], m: Option<[f64; 6]>) {
        let Some(around) = pieces.iter().map(|p| p.edge.rect).reduce(super::around) else { return };
        self.blending(s, self.bounds(around, m.unwrap_or(IDENTITY)), m, |p| p.paint_background_layers(page, el, s, pieces, m));
    }
    // What `draw` draws of the layers of a background under `m`, `reach` of the canvas at most, as one picture where they are
    // blended together: "the element's background layers must not blend with the content that is behind the element"
    // (Compositing 1 §7).
    fn blending(&mut self, s: &ComputedValues, reach: [f64; 4], m: Option<[f64; 6]>, draw: impl FnOnce(&mut Self)) {
        if !has_images(s) || s.get_background().background_blend_mode.0.iter().all(|mode| *mode == BackgroundBlendMode::Normal) {
            return draw(self);
        }
        let made = self.apart(reach, |p| {
            let under = p.under(m.as_ref());
            p.list.cmds.push(under);
            draw(p);
        });
        if let Some((list, rect)) = made {
            self.list.group(Group::of(list, rect));
        }
    }
    fn paint_background_layers(&mut self, page: Option<&Page<'_>>, el: NodeId, s: &ComputedValues, pieces: &[Piece], m: Option<[f64; 6]>) {
        let bg = s.get_background();
        let images = &bg.background_image.0;
        // (…the colour under the last layer, clipped as it is: §2.6)
        let clip = *nth(&bg.background_clip.0, images.len() - 1);
        let through = |clip: BackgroundClip| clip.has_text() || clip.has_border_area();
        // (…as what is in the box scrolls, the layers that are `local`)
        let scrolled = if bg.background_attachment.0.contains(&Attachment::Local) && page.is_some() && !of_first_line(s) { self.scrolled_piece(el, pieces) } else { None };
        let placed = |i: usize| match &scrolled {
            Some(piece) if *nth(&bg.background_attachment.0, i) == Attachment::Local => std::slice::from_ref(piece),
            _ => pieces,
        };
        let color = s.resolve_color(&bg.background_color);
        if color.alpha > 0.0 {
            // (…a colour of the list it is drawn in, the text's own where that is one)
            let fill = |p: &mut Self| {
                let Some(color) = p.color(color) else { return };
                placed(images.len() - 1).iter().for_each(|piece| p.fill_box(color, &edge(piece, clip)));
            };
            if through(clip) { self.in_drawn(page, el, s, m, pieces, clip, fill) } else { fill(self) }
        }
        if !has_images(s) {
            return;
        }
        let moved = bg.background_attachment.0.contains(&Attachment::Fixed) && self.is_transformed(el);
        for i in (0..images.len()).rev() {
            let layer = background_layer(s, i, moved);
            let clip = *nth(&bg.background_clip.0, i);
            let draw = |p: &mut Self| {
                for piece in placed(i) {
                    let shown = edge(piece, clip);
                    p.paint_layer(s, &layer, piece, &shown, m);
                }
            };
            self.under_op(blend(s, i), |p| if through(clip) { p.in_drawn(page, el, s, m, pieces, clip, draw) } else { draw(p) });
        }
    }
    // The box the `local` layers of the background of `el`, a scroll container of these `pieces`, are of: its scrollable
    // overflow area where it is scrolled to, seen through its padding box (§2.5). None for a box that scrolls nothing.
    fn scrolled_piece(&self, el: NodeId, pieces: &[Piece]) -> Option<Piece> {
        let [piece] = pieces else { return None };
        let whole = crate::geometry::scrolled_area(self.arena, el, piece.edge.rect)?;
        let edge = piece.padding_edge();
        // (…its padding at the edges of that area, what of it shows inside the box's own)
        let content = Rounded::square(whole).inset(piece.padding).rect;
        let shown = super::overlap(crate::geometry::corners(edge.rect), crate::geometry::corners(content));
        let [left, top, right, bottom] = crate::geometry::corners(edge.rect);
        let padding = [shown[1] - top, right - shown[2], bottom - shown[3], shown[0] - left].map(|inside| inside.max(0.0));
        Some(Piece { edge, border: [0.0; 4], padding, whole, sides: [[0.0; 4], piece.padding], ..*piece })
    }
    // The canvas's background (§2.11.2): that of `el`, of style `s` — the root, or the body in its place — over all of the
    // canvas, placed as the root's own box, `piece`, is.
    pub(super) fn paint_canvas_background(&mut self, s: &ComputedValues, piece: &Piece) {
        self.blending(s, self.everywhere(), None, |p| p.paint_canvas_layers(s, piece));
    }
    fn paint_canvas_layers(&mut self, s: &ComputedValues, piece: &Piece) {
        if let Some(color) = self.color(s.resolve_color(&s.get_background().background_color)) {
            self.fill_canvas(color);
        }
        if !has_images(s) {
            return;
        }
        let everywhere = Rounded::square(self.reach_under(&self.view.map));
        for i in (0..s.get_background().background_image.0.len()).rev() {
            self.under_op(blend(s, i), |p| p.paint_layer(s, &background_layer(s, i, false), piece, &everywhere, None));
        }
    }
    // What `draw` draws of `el`'s pieces, a background of style `s`, where `clip` has it show: where the text in it is — its
    // own and its descendants', or the first line's alone of a `::first-line`'s — and where its borders are, whatever their
    // colour.
    #[allow(clippy::too_many_arguments)]
    fn in_drawn(&mut self, page: Option<&Page<'_>>, el: NodeId, s: &ComputedValues, m: Option<[f64; 6]>, pieces: &[Piece], clip: BackgroundClip, draw: impl Fn(&mut Self)) {
        let first_line = of_first_line(s);
        let Some(around) = pieces.iter().map(|p| p.edge.rect).reduce(super::around) else { return };
        let reach = self.bounds(around, m.unwrap_or(IDENTITY));
        let stencil = std::mem::replace(&mut self.stencil, true);
        let shape = self.apart(reach, |p| {
            if let Some(page) = page.filter(|_| clip.has_text()) {
                p.paint_text_of(page, el, first_line);
            }
            if clip.has_border_area() {
                let under = p.under(m.as_ref());
                p.list.cmds.push(under);
                let map = m.map_or(p.view.map, |m| affine_product(&p.view.map, &m));
                p.paint_borders(s, pieces, &map);
            }
        });
        self.stencil = stencil;
        let Some((shape, _)) = shape else { return };
        let Some((list, rect)) = self.apart(reach, |p| {
            let under = p.under(m.as_ref());
            p.list.cmds.push(under);
            draw(p);
        }) else { return };
        self.list.group(Group { mask: Some(shape), ..Group::of(list, rect) });
    }

    // Whether a transform is applied to `el` or to a box it is in, one that moves nothing included.
    fn is_transformed(&self, el: NodeId) -> bool {
        use style::values::specified::box_::WillChangeBits;
        std::iter::successors(Some(el), |&at| crate::geometry::render_parent(self.arena, at)).any(|at| {
            let style = crate::geometry::box_style(self.arena, at);
            style.is_some_and(|s| crate::geometry::has_transform(s.get_box()) || s.get_box().will_change.bits.intersects(WillChangeBits::TRANSFORM))
        })
    }

    // One layer in one piece of a box, inside its edge `shown`.
    pub(super) fn paint_layer(&mut self, s: &ComputedValues, layer: &Layer<'_>, piece: &Piece, shown: &Rounded, m: Option<[f64; 6]>) {
        let Some((source, density)) = source(layer.image, layer.mode) else { return };
        let Some(natural) = source.natural(self.arena, density).map(|n| n.zoomed(f64::from(s.effective_zoom.value()))) else { return };
        let map = m.map_or(self.view.map, |m| affine_product(&self.view.map, &m));
        let whole = Rounded::square(piece.whole);
        let [border, padding] = piece.sides;
        let area = match layer.origin {
            _ if layer.fixed => [0.0, 0.0, self.arena.viewport[0], self.arena.viewport[1]],
            BackgroundOrigin::PaddingBox => whole.inset(border).rect,
            BackgroundOrigin::ContentBox => whole.inset(std::array::from_fn(|k| border[k] + padding[k])).rect,
            _ => piece.whole,
        };
        let room = [area[2], area[3]];
        let Some(mut size) = tile_size(layer.size, natural, room) else { return };
        let repeat = [layer.repeat.0, layer.repeat.1];
        // (…`round`: as many as fit, resized to — and the other way in proportion, where that is `auto`)
        let auto = match layer.size {
            BackgroundSize::ExplicitSize { width, height } => [width.is_auto(), height.is_auto()],
            _ => [false; 2],
        };
        let was = size;
        for k in 0..2 {
            if repeat[k] == BackgroundRepeatKeyword::Round && room[k] > 0.0 {
                size[k] = room[k] / (room[k] / was[k]).round().max(1.0);
                if auto[1 - k] && repeat[1 - k] != BackgroundRepeatKeyword::Round {
                    size[1 - k] = was[1 - k] * size[k] / was[k];
                }
            }
        }
        let upright = map[..4] == IDENTITY[..4];
        let mut at = [0.0; 2];
        let mut step = [None; 2];
        for k in 0..2 {
            let left = room[k] - size[k];
            let place = || f64::from(layer.position[k].resolve(Length::new(left as f32)).px());
            let fit = (room[k] / size[k]).floor();
            let offset;
            (offset, step[k]) = match repeat[k] {
                BackgroundRepeatKeyword::Space if fit >= 2.0 => (0.0, Some(size[k] + (room[k] - fit * size[k]) / (fit - 1.0))),
                BackgroundRepeatKeyword::Space | BackgroundRepeatKeyword::NoRepeat => (place(), None),
                BackgroundRepeatKeyword::Repeat | BackgroundRepeatKeyword::Round => (place(), Some(size[k])),
            };
            at[k] = area[k] + offset;
            // (…on whole pixels, as the box is: one tile's two edges, and the first of tiles of a whole number of them)
            if upright && (step[k].is_none() || size[k].fract() == 0.0) {
                let round = |v: f64| crate::walk::js_round(v + map[4 + k]) - map[4 + k];
                let (near, far) = (round(at[k]), round(at[k] + size[k]));
                if step[k].is_none() && far > near {
                    size[k] = far - near;
                }
                at[k] = near;
            }
        }
        // (…only where a tile is)
        let [x, y, w, h] = shown.rect;
        let (mut near, mut far) = ([x, y], [x + w, y + h]);
        for k in 0..2 {
            if step[k].is_none() {
                near[k] = near[k].max(at[k]);
                far[k] = far[k].min(at[k] + size[k]);
            }
        }
        if !(far[0] > near[0] && far[1] > near[1]) {
            return;
        }
        let scale = crate::canvas::axes_scale(&map);
        let Some(brush) = source.brush(self.arena, s, size, scale) else { return };
        let rings = if shown.is_square() { Rounded::square([near[0], near[1], far[0] - near[0], far[1] - near[1]]).rings() } else { shown.rings() };
        // (…laid right beside itself, where more than one of it shows)
        let brush = brush.meeting(std::array::from_fn(|k| step[k] == Some(size[k]) && (near[k] < at[k] - 0.01 || far[k] > at[k] + size[k] + 0.01)));
        self.list.tile(Tile { brush, from: [0.0; 2], scale: [1.0; 2], at, size, step }, rings, false);
    }

    // A rounded or a square box filled in a colour.
    pub(super) fn fill_box(&mut self, color: usize, shape: &Rounded) {
        if shape.is_empty() {
            return;
        }
        self.list.cmds.push(if shape.is_square() { Cmd::FillRect(color, shape.rect) } else { Cmd::Fill(color, shape.rings(), false) });
    }
}

// The operator layer `i` of a background is laid over those under it by.
fn blend(s: &ComputedValues, i: usize) -> &'static str {
    super::effects::operator(nth(&s.get_background().background_blend_mode.0, i))
}
// Layer `i` of the background of a box, `moved` where a transform applies to it: "a value of fixed for the
// background-attachment property is treated as if it had a value of scroll" there (CSS Transforms 1 §6).
fn background_layer(s: &ComputedValues, i: usize, moved: bool) -> Layer<'_> {
    let bg = s.get_background();
    Layer {
        image: &bg.background_image.0[i],
        mode: NO_CORS,
        position: [nth(&bg.background_position_x.0, i), nth(&bg.background_position_y.0, i)],
        size: nth(&bg.background_size.0, i),
        repeat: nth(&bg.background_repeat.0, i).clone(),
        origin: *nth(&bg.background_origin.0, i),
        fixed: *nth(&bg.background_attachment.0, i) == Attachment::Fixed && !moved,
    }
}

// …and of its mask.
pub(super) fn mask_layer(s: &ComputedValues, i: usize) -> Layer<'_> {
    let svg = s.get_svg();
    Layer {
        image: &svg.mask_image.0[i],
        mode: ANONYMOUS,
        position: [nth(&svg.mask_position_x.0, i), nth(&svg.mask_position_y.0, i)],
        size: nth(&svg.mask_size.0, i),
        repeat: nth(&svg.mask_repeat.0, i).clone(),
        // (…the boxes of SVG as those of CSS they stand for: §4.6 of CSS Masking 1)
        origin: match nth(&svg.mask_origin.0, i) {
            MaskOrigin::PaddingBox => BackgroundOrigin::PaddingBox,
            MaskOrigin::ContentBox | MaskOrigin::FillBox => BackgroundOrigin::ContentBox,
            MaskOrigin::BorderBox | MaskOrigin::StrokeBox | MaskOrigin::ViewBox => BackgroundOrigin::BorderBox,
        },
        fixed: false,
    }
}

// The edge of a piece a background or a mask is clipped to.
pub(super) fn edge(piece: &Piece, clip: BackgroundClip) -> Rounded {
    match clip {
        BackgroundClip::PaddingBox => piece.padding_edge(),
        BackgroundClip::ContentBox | BackgroundClip::FillBox => piece.content_edge(),
        _ => piece.edge,
    }
}

// The size a layer's image is drawn at in its positioning area of size `room` (§2.9): None for one of no size.
fn tile_size(size: &BackgroundSize, natural: NaturalSize, [w, h]: [f64; 2]) -> Option<[f64; 2]> {
    let ratio = natural.ratio();
    let fitted = |cover: bool| natural.fitted([w, h], cover);
    let used = |v: &GenericLengthPercentageOrAuto<style::values::computed::NonNegativeLengthPercentage>, room: f64| match v {
        GenericLengthPercentageOrAuto::LengthPercentage(lp) => Some(f64::from(lp.0.resolve(Length::new(room as f32)).px())),
        GenericLengthPercentageOrAuto::Auto => None,
    };
    let out = match size {
        BackgroundSize::Cover => fitted(true),
        BackgroundSize::Contain => fitted(false),
        BackgroundSize::ExplicitSize { width, height } => match (used(width, w), used(height, h)) {
            (Some(tw), Some(th)) => [tw, th],
            (Some(tw), None) => [tw, ratio.map_or_else(|| natural.height.unwrap_or(h), |r| tw / r)],
            (None, Some(th)) => [ratio.map_or_else(|| natural.width.unwrap_or(w), |r| th * r), th],
            (None, None) => natural.sized_in([w, h]),
        },
    };
    (out[0] > 0.0 && out[1] > 0.0).then_some(out)
}

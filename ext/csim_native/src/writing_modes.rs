// Vertical writing modes (CSS Writing Modes 4): how the walk and the layout tell a box's LOGICAL geometry from its
// PHYSICAL one.
//
// The model. Every box lays its content out in its own FRAME — the coordinate system of its writing mode, where x runs
// along its inline axis (line-left to line-right) and y along its block axis (block-start to block-end). In
// `horizontal-tb` the frame IS the page's; in a vertical mode it is the page's turned a quarter (`vertical-lr`), turned
// and mirrored along the block axis (`vertical-rl` / `sideways-rl`, whose blocks stack right to left), or turned and
// mirrored along the inline axis (`sideways-lr`, whose lines run up). `direction: rtl` is NOT part of the frame: the
// layout already reads a line's inline-start off the box's `rtl`, which in a frame is simply the frame's right.
//
// So the layout's algorithms — block flow, margin collapsing, floats, inline formatting, flex, grid, tables — are written
// once, in the frame, and a vertical box needs none of them taught anything:
//
// - The WALK writes each record in the box's frame (`logical_view`): the computed style it reads is the box's own with its
//   physical properties turned into the frame — `width` is the inline size, `padding-top` the block-start padding,
//   `overflow-x` the inline axis's, the writing mode itself `horizontal-tb` (its direction kept) — so every rule the walk
//   derives from the style, the flex plan's axes and the grid's tracks included, comes out frame-relative with no code
//   of its own. Its MARGINS and INSETS are turned into its PARENT's frame instead: they place the box in the flow it is
//   laid out in, and that flow is its parent's.
// - The LAYOUT measures in frames. A box in its parent's writing mode, or one only mirrored against it (`vertical-lr`
//   inside `vertical-rl`), shares the parent's axes and is laid out as any box is. A box whose block axis is
//   perpendicular to its parent's is an ORTHOGONAL FLOW ROOT (`Input::orthogonal`, §7.3): its parent sizes it by its
//   block size along the parent's inline axis and by its inline size along the parent's block axis, so the layout
//   measures it in its own frame and hands the parent the size turned round. Its inline size, where it is `auto`, is
//   the shrink-to-fit size (§7.3.2) in the available space of §7.3.1 — the containing block's size in that axis where it
//   is fixed, else the initial containing block's. A parent algorithm that reads an item's sizes itself (a flex line
//   distributing its main size, a grid sizing its tracks round its items' contributions) reads them through
//   `Input::outer`, the record turned into the parent's frame — its sizes, declared and used, its edges, its keywords, its
//   ratio — and a change it makes to them is made there and turned back (`Input::through_outer`): a height it imposes is
//   the root's inline size (`Input::with_outer_height`).
// - The GEOMETRY is physical. `place` turns each box's frame-relative position into the page's as it walks down
//   (`physical_rect`), so a box's border box, its inline fragments, its text pieces and its edges are read by
//   getBoundingClientRect, the hit test and the painter exactly as a horizontal page's are.
//
// What is not modelled yet (each a staged gap, not an exclusion): the vertical metrics of a glyph upright in a line of
// `text-orientation: mixed` (its advance is its horizontal one, which is what a rotated glyph advances by, and what an upright
// CJK glyph's 1em advance usually equals), the `text-combine-upright` box, an inline box of another writing mode (an inline-block in Chrome), insets of an out-of-flow box whose
// containing block's frame is not its parent's, and percentages of an orthogonal box's margins (against its parent's
// inline size, which is the spec's).

use crate::walk::{Side, frame_side};
use style::properties::ComputedValues;
use style::servo_arc::Arc;

// A box's writing mode, as its record carries it (`Input::wm`).
pub(crate) const WM_HORIZONTAL_TB: u8 = 0;
pub(crate) const WM_VERTICAL_RL: u8 = 1;
pub(crate) const WM_VERTICAL_LR: u8 = 2;
pub(crate) const WM_SIDEWAYS_RL: u8 = 3;
pub(crate) const WM_SIDEWAYS_LR: u8 = 4;

pub(crate) fn wm_of(style: &ComputedValues) -> u8 {
    use style::computed_values::writing_mode::T as WritingMode;
    match style.get_inherited_box().writing_mode {
        WritingMode::HorizontalTb => WM_HORIZONTAL_TB,
        WritingMode::VerticalRl => WM_VERTICAL_RL,
        WritingMode::VerticalLr => WM_VERTICAL_LR,
        WritingMode::SidewaysRl => WM_SIDEWAYS_RL,
        WritingMode::SidewaysLr => WM_SIDEWAYS_LR,
    }
}
pub(crate) fn is_vertical(wm: u8) -> bool {
    wm != WM_HORIZONTAL_TB
}
// Whether a box of writing mode `own` laid out in a flow of `outer` establishes an orthogonal flow.
pub(crate) fn orthogonal(own: u8, outer: u8) -> bool {
    is_vertical(own) != is_vertical(outer)
}
// Whether the blocks of a box of writing mode `own` stack from the FAR side of a box of writing mode `frame`, along the axis of
// that box's frame they stack along — its right, or its bottom.
pub(crate) fn blocks_from_far(own: u8, frame: u8) -> bool {
    let start = match own {
        WM_HORIZONTAL_TB => Side::Top,
        WM_VERTICAL_RL | WM_SIDEWAYS_RL => Side::Right,
        _ => Side::Left,
    };
    matches!(frame_side(frame, start), Side::Right | Side::Bottom)
}
// …and whether the line-under side of its lines is that far one (§6.4: the left of the vertical typographic modes).
pub(crate) fn under_is_far(own: u8, frame: u8) -> bool {
    let under = match own {
        WM_HORIZONTAL_TB => Side::Bottom,
        WM_SIDEWAYS_LR => Side::Right,
        _ => Side::Left,
    };
    matches!(frame_side(frame, under), Side::Right | Side::Bottom)
}

// A rectangle `[x, y, w, h]` in the frame of a box of writing mode `wm` whose frame is `[lw, lh]` — its logical width and
// height — as the physical rectangle it is, off the same box's physical origin.
pub(crate) fn physical_rect(wm: u8, [x, y, w, h]: [f64; 4], [lw, lh]: [f64; 2]) -> [f64; 4] {
    match wm {
        WM_VERTICAL_RL | WM_SIDEWAYS_RL => [lh - y - h, x, h, w],
        WM_VERTICAL_LR => [y, x, h, w],
        WM_SIDEWAYS_LR => [y, lw - x - w, h, w],
        _ => [x, y, w, h],
    }
}
// …and a physical rectangle in the frame of a box of writing mode `wm` that has the physical origin.
pub(crate) fn logical_rect(wm: u8, [x, y, w, h]: [f64; 4]) -> [f64; 4] {
    match wm {
        WM_VERTICAL_RL | WM_SIDEWAYS_RL => [y, -(x + w), h, w],
        WM_VERTICAL_LR => [y, x, h, w],
        WM_SIDEWAYS_LR => [-(y + h), x, h, w],
        _ => [x, y, w, h],
    }
}
// …a displacement in it (a relative shift), the physical one.
pub(crate) fn physical_vec(wm: u8, [dx, dy]: [f64; 2]) -> [f64; 2] {
    match wm {
        WM_VERTICAL_RL | WM_SIDEWAYS_RL => [-dy, dx],
        WM_VERTICAL_LR => [dy, dx],
        WM_SIDEWAYS_LR => [dy, -dx],
        _ => [dx, dy],
    }
}
// …and a physical displacement, the one in it.
pub(crate) fn logical_vec(wm: u8, [dx, dy]: [f64; 2]) -> [f64; 2] {
    let [x, y, ..] = logical_rect(wm, [dx, dy, 0.0, 0.0]);
    [x, y]
}
// …its four sides `[top, right, bottom, left]` (block-start, line-right, block-end, line-left), the physical ones.
pub(crate) fn physical_sides<T: Copy>(wm: u8, [t, r, b, l]: [T; 4]) -> [T; 4] {
    match wm {
        WM_VERTICAL_RL | WM_SIDEWAYS_RL => [l, t, r, b],
        WM_VERTICAL_LR => [l, b, r, t],
        WM_SIDEWAYS_LR => [r, b, l, t],
        _ => [t, r, b, l],
    }
}
// …and the other way: the physical sides `[top, right, bottom, left]` as the frame's.
pub(crate) fn logical_sides<T: Copy>(wm: u8, [t, r, b, l]: [T; 4]) -> [T; 4] {
    match wm {
        WM_VERTICAL_RL | WM_SIDEWAYS_RL => [r, b, l, t],
        WM_VERTICAL_LR => [l, b, r, t],
        WM_SIDEWAYS_LR => [l, t, r, b],
        _ => [t, r, b, l],
    }
}

// The computed style of a box of writing mode `own` laid out in a flow of writing mode `outer`, as the walk reads it in
// the box's frame: its sizes, padding, borders, overflow, aspect ratio, contained size and emphasis marks turned into its own
// frame, its margins and insets into the outer one, and its writing mode `horizontal-tb` with its direction kept. The style itself
// where both are horizontal — every box of a page with no vertical writing mode.
pub(crate) fn logical_view(device: &style::device::Device, raw: &Arc<ComputedValues>, outer: u8) -> Arc<ComputedValues> {
    use style::computed_values::writing_mode::T as WritingMode;
    let own = wm_of(raw);
    if !is_vertical(own) && !is_vertical(outer) {
        return raw.clone();
    }
    let mut b = style::properties::StyleBuilder::for_derived_style(device, None, raw, None);
    if is_vertical(own) {
        let p = b.mutate_position();
        std::mem::swap(&mut p.width, &mut p.height);
        std::mem::swap(&mut p.min_width, &mut p.min_height);
        std::mem::swap(&mut p.max_width, &mut p.max_height);
        std::mem::swap(&mut p.contain_intrinsic_width, &mut p.contain_intrinsic_height);
        if let style::values::generics::position::PreferredRatio::Ratio(r) = &mut p.aspect_ratio.ratio {
            std::mem::swap(&mut r.0, &mut r.1);
        }
        let pad = b.mutate_padding();
        [pad.padding_top, pad.padding_right, pad.padding_bottom, pad.padding_left] =
            logical_sides(own, [&pad.padding_top, &pad.padding_right, &pad.padding_bottom, &pad.padding_left]).map(Clone::clone);
        let bd = b.mutate_border();
        [bd.border_top_width, bd.border_right_width, bd.border_bottom_width, bd.border_left_width] =
            logical_sides(own, [&bd.border_top_width, &bd.border_right_width, &bd.border_bottom_width, &bd.border_left_width]).map(Clone::clone);
        [bd.border_top_style, bd.border_right_style, bd.border_bottom_style, bd.border_left_style] =
            logical_sides(own, [bd.border_top_style, bd.border_right_style, bd.border_bottom_style, bd.border_left_style]);
        let bx = b.mutate_box();
        std::mem::swap(&mut bx.overflow_x, &mut bx.overflow_y);
        if let Some(position) = crate::emphasis::position_across(raw) {
            b.mutate_inherited_text().text_emphasis_position = position;
        }
    }
    if is_vertical(outer) {
        let m = b.mutate_margin();
        [m.margin_top, m.margin_right, m.margin_bottom, m.margin_left] =
            logical_sides(outer, [&m.margin_top, &m.margin_right, &m.margin_bottom, &m.margin_left]).map(Clone::clone);
        let p = b.mutate_position();
        [p.top, p.right, p.bottom, p.left] = logical_sides(outer, [&p.top, &p.right, &p.bottom, &p.left]).map(Clone::clone);
    }
    b.mutate_inherited_box().writing_mode = WritingMode::HorizontalTb;
    b.writing_mode = style::logical_geometry::WritingMode::new(b.get_inherited_box());
    // (…its characters standing upright in its lines, as they do on the page: `Face::setting`; which run from the left, whatever its
    // `direction`)
    if raw.writing_mode.is_upright() {
        b.writing_mode.insert(style::logical_geometry::WritingMode::UPRIGHT);
        b.writing_mode.remove(style::logical_geometry::WritingMode::RTL | style::logical_geometry::WritingMode::INLINE_REVERSED);
    }
    b.build()
}

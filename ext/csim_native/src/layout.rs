// The layout. The Rust walk (`walk.rs`) builds the records from the arena and the computed styles — one `Input` per
// box, in document order and parent-indexed (the pass root at index 0); a text block's inline content as a stream of
// `Run`s with their `RunText`s; an `InlineBox` per inline element; the grid templates and item placements (`grids`);
// the `calc()` / comparison-function programs (`maths`) — and `layout_block_in_place` turns them into a border-box per
// box in DOCUMENT coordinates, sub-pixel (no rounding — the read boundary rounds the integer CSSOM properties). Two
// phases: `measure` lays each subtree out relative to its own border-box origin, so a margin collapsing through a box
// propagates up without a final position, then `place` walks once top-down adding the absolute offsets. The boxes
// (`Box`) and the inline boxes' fragments (`FragRow`) are kept on the nodes for the geometry (geometry.rs:
// getBoundingClientRect / offset* / client* / scroll*, hit testing, the painter), and for a paint the text pieces
// (`TextRow`) are handed to the painter.
//
// What it models: block flow — used widths and heights, min / max, box-sizing, percentages and `calc()` resolved against
// the box a child is laid out in, `auto` fill, shrink-to-fit and the intrinsic keywords, full margin collapsing,
// clearance — and floats; inline formatting contexts — line breaking over the face's own advances (`font`), the
// `white-space` modes, tab stops, soft hyphens, `text-indent`, `text-align` and justification, `vertical-align` and
// line-box baselines, atomic inlines, `<br>` / `<wbr>`, and each inline box's fragments; relative, absolute and fixed
// positioning from the static position; replaced elements and form controls; flex layout on either axis (line breaking,
// flexible lengths, alignment, baselines); grid (`layout/grid.rs`); CSS Tables 3 auto and fixed table layout with captions;
// multi-column containers, their content broken into columns (`layout/columns.rs`);
// vertical writing modes, orthogonal flows and rtl. A subtree the walk built as the last pass built it gets its measure
// back from `MeasureCache`. A construct it does not model declines the WHOLE pass (`Outcome::Unsupported`): layout.js
// then lays out the root box alone and counts the decline by reason — never a page laid out partly. This module is pure
// (no V8), so its algorithms are unit-tested here.

use crate::deep_stack::on_deep_stack;
use crate::dom::NaturalSize;
use crate::float_shapes::Area;
use crate::unicode::Strictness;
use std::cell::Cell;
use std::rc::Rc;

pub(crate) mod columns;
mod flex_lines;
use flex_lines::Breaking;
use columns::{ColumnStore, StripLines, StripScope, UsedColumns, break_columns, column_bound, columns_in, on_strip, place_columns, shift_columns, spanner_room, store_columns, store_lines};
pub(crate) use columns::{LaidColumns, Stitched};
pub(crate) mod grid;
pub(crate) mod justify;
pub(crate) mod ruby;
pub(crate) use justify::{Justify, LineAlign};
use justify::{ALIGN_END, ALIGN_JUSTIFY, ALIGN_MIDDLE, ALIGN_RIGHT, ALIGN_START, GapKind, LineGap, LineGaps};
use grid::{GridMemo, TrackStore, grid_intrinsic_widths, hand_again, handed_to, item_place, measure_grid, store_tracks, tracks_in};

// Sentinels in the input record: a used value that is `auto` / `none` arrives as f64::NAN (the walk writes
// NaN for auto width/height/margin and for absent min/max), distinguished from a real 0.
fn is_auto(v: f64) -> bool {
    v.is_nan()
}
// Whether the percentage heights in a box are of its containing block's in quirks mode where its own is automatic
// (`Input::looked_past`): not, or so, or — the root and the body — of that less its own edges. (…and a table cell, which has
// none looked past in it to its own height either.)
pub(crate) const PAST_NONE: u8 = 0;
pub(crate) const PAST: u8 = 1;
pub(crate) const PAST_LESS_EDGES: u8 = 2;
pub(crate) const PAST_NONE_TO: u8 = 3;
// (…and a table's of quirks mode, looked past by none in it: it has no height with no row in it, whatever it declares.)
pub(crate) const PAST_NONE_QUIRKY_TABLE: u8 = 4;
// The unit sizes go by where one has to fit another. The layout is in floats, where Chrome's is in 1/64 px and Firefox's in
// 1/60 px, so what is exact, or off by less than a unit, there has to be told so here:
// - what a box's text asks of its width is rounded UP to the unit (`units_up`, by `text_intrinsic`), and what is less than
//   one over its room fits there (`overflows`): a page writes a width it measured back in the digits a style keeps
//   (`rect.width.toFixed(2)`, `getComputedStyle`'s six), and the box so sized holds the lines it held;
// - what a box takes of a row of floats or flex items is rounded DOWN to it (`outer_units`), and fits the row's room exactly
//   or not at all (`exceeds`): six floats of `width: 16.67%` are one row of 300px, and seven of 14.29% are two. The room is the
//   nearest of them, as Firefox has it: a script writes a row the width its boxes came to in those digits too.
// Both as Chrome has them, whose unit this is; Firefox rounds each length to the nearest of its own.
pub(crate) const LAYOUT_UNIT: f64 = 1.0 / 64.0;
// A sum's own rounding, in units: no part of a size.
const UNIT_SLOP: f64 = 1e-4;
fn units_up(v: f64) -> f64 {
    (v / LAYOUT_UNIT - UNIT_SLOP).ceil() * LAYOUT_UNIT
}
// Whether `used` is too much for the `room` of a line of text: its size in units more than one over it.
fn overflows(used: f64, room: f64) -> bool {
    used > room && units_up(used) > room + LAYOUT_UNIT
}
// …and what boxes take, in units, for the room of a row of floats or flex items.
fn exceeds(taken: f64, room: f64) -> bool {
    taken > (room / LAYOUT_UNIT).round() * LAYOUT_UNIT
}
// The whole units of `v`, a negative one's towards zero too.
fn units(v: f64) -> f64 {
    (v / LAYOUT_UNIT + UNIT_SLOP.copysign(v)).trunc() * LAYOUT_UNIT
}
// …and of a margin box, `w` and the margins beside it, each by itself.
fn outer_units(w: f64, ml: f64, mr: f64) -> f64 {
    units(w) + units(ml) + units(mr)
}
// The slack, a sum's own rounding, for whether something on a line stands past where its hanging white space began.
const HANG_CUT_EPS: f64 = 1e-9;
// An `imposed_h` that asks `measure` for a box's content height, its declared height set aside — see
// `Input::with_imposed_height`. (A negative-infinite height is no height a layout could impose.)
const MEASURE_AUTO_HEIGHT: f64 = f64::NEG_INFINITY;

// Display codes the walk writes into each record. A `display: none` node has no record (no box). A block
// container whose children are all block-level is DISPLAY_BLOCK; one that establishes an inline formatting
// context (its content a run stream — text, inline boxes' edges, atomics) is DISPLAY_TEXT_BLOCK; a mixed block
// is a DISPLAY_BLOCK whose inline runs the walk wraps in anonymous DISPLAY_TEXT_BLOCK groups (`anon_group`).
pub(crate) const DISPLAY_BLOCK: u8 = 1;
pub(crate) const DISPLAY_TEXT_BLOCK: u8 = 2;
// `Input::keeps_line`: no line of nothing; one that only makes room for a caret, which is no line box; and a line box.
pub(crate) const KEEPS_NO_LINE: u8 = 0;
pub(crate) const KEEPS_CARET_LINE: u8 = 1;
pub(crate) const KEEPS_LINE_BOX: u8 = 2;
pub(crate) const DISPLAY_FLEX: u8 = 3;
// CSS Tables 3: the table box and its internal structure. Cells are ordinary block / text blocks
// (DISPLAY_BLOCK / DISPLAY_TEXT_BLOCK) laid out at the column width and row height the table computed for them.
pub(crate) const DISPLAY_TABLE: u8 = 4;
pub(crate) const DISPLAY_TABLE_ROW_GROUP: u8 = 5;
pub(crate) const DISPLAY_TABLE_ROW: u8 = 6;
// (…a column or a column group: a child of its table that sizes nothing itself, its declarations in the table's grid
// stream, from the column `cell_col` on over `cell_colspan` of them)
pub(crate) const DISPLAY_TABLE_COLUMN: u8 = 8;
// CSS Grid (`grid.rs`): the container's `grid_start` indexes the parallel `grids` buffer, which holds the grid it
// declares and its items' lines. An out-of-flow child is positioned against its containing block, as a block's is
// (`place_out_of_flow`).
pub(crate) const DISPLAY_GRID: u8 = 7;
// CSS Ruby 1 (`ruby.rs`): a base with its annotations, one box on a line; what each of its children is to it is in the grid
// stream, from its `grid_start`.
pub(crate) const DISPLAY_RUBY: u8 = 9;
// A box's self-alignment in one axis of the room it has (`Input::grid_self`, `Input::inset_self`), by its PHYSICAL sides.
pub(crate) const GRID_STRETCH: u8 = 0;
pub(crate) const GRID_START: u8 = 1;
pub(crate) const GRID_CENTER: u8 = 2;
pub(crate) const GRID_END: u8 = 3;
// …and a grid container's content distribution in one axis (`grid_justify`, `grid_align`): those, or the space between
// its tracks shared out (`space-between`, `space-around`, `space-evenly`).
pub(crate) const GRID_SPACE_BETWEEN: u8 = 4;
pub(crate) const GRID_SPACE_AROUND: u8 = 5;
pub(crate) const GRID_SPACE_EVENLY: u8 = 6;
// …and a grid item's `align-self: normal` where it has a preferred aspect ratio: as tall as its ratio makes it of its
// width, at the start — but stretched where its width is what is asked.
pub(crate) const GRID_BY_RATIO: u8 = 7;
// …a flag on the side a `baseline` or `last baseline` one falls back to: a grid item is aligned in that axis by its baseline
// (`grid.rs` `baseline_shims`), and its container's baseline is its.
pub(crate) const GRID_BASELINE: u8 = 8;
// …with this one, `last baseline`: by its last.
pub(crate) const GRID_LAST: u8 = 128;
// …and one on any of them: `safe`, the start where there is no room for it.
pub(crate) const GRID_SAFE: u8 = 16;
// …and two on an out-of-flow box's (`Input::inset_self`): its containing block's axis runs back from the far side, and it keeps
// its own size in the room where `normal` fills that (a table).
pub(crate) const GRID_REVERSED: u8 = 32;
pub(crate) const GRID_OWN_SIZE: u8 = 64;
// …and one there: `unsafe`, where its side has it whatever it overflows, as `normal` has it at the start.
pub(crate) const GRID_UNSAFE: u8 = 4;
// A table CAPTION keeps its own block / text display (measure lays out its subtree); it is identified
// structurally as the table's only non-row/non-group child, not by a display code.

// One box's computed values for layout, as the Rust walk builds its record. Lengths are px; auto/none are
// NaN. Border-box vs content-box is `border_box`. A PERCENTAGE travels as a fraction beside its length part
// (`pct_sizes` / `pct_px`, `edge_frac` / `edge_px`, …) and is resolved here, by the parent that lays the box
// out (`with_percent_sizes`); what remains auto is genuine `auto` the layout algorithm resolves (width fill /
// height sum).
#[derive(Clone, Copy)]
pub(crate) struct Input {
    pub(crate) nid: f64, // the arena NodeId (packed) to write the box back to
    pub(crate) parent: i32, // index of the parent record in the pass's records, -1 for the pass root
    pub(crate) display: u8,
    pub(crate) border_box: bool,
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) min_w: f64,
    pub(crate) max_w: f64,
    pub(crate) min_h: f64,
    pub(crate) max_h: f64,
    pub(crate) mt: f64,
    pub(crate) mr: f64,
    pub(crate) mb: f64,
    pub(crate) ml: f64,
    pub(crate) pt: f64,
    pub(crate) pr: f64,
    pub(crate) pb: f64,
    pub(crate) pl: f64,
    pub(crate) bt: f64,
    pub(crate) br: f64,
    pub(crate) bb: f64,
    pub(crate) bl: f64,
    // Margin-collapse basis, decided from the DECLARATION not the used size (the walk's `auto_or_zero`):
    // `height_adjoins` is true when `height` is `auto` or resolves to zero (`height:0` / `0%` / …), i.e. the
    // height does NOT keep the box's top and bottom margins apart — a `height:0` box still adjoins, and an
    // indefinite `%` height (used value auto) does NOT. Can't come from the used `height` (0 and NaN can't
    // tell these apart), so the walk sends the boolean.
    pub(crate) height_adjoins: bool,
    pub(crate) minh_adjoins: bool,
    // …and §8.3.1's BOTTOM rule, which is not the same question: it wants an AUTO height where the two above
    // want "auto or zero". A `height: 0` block collapses THROUGH and still keeps its last child's bottom
    // margin in (Chrome: the block around it is 0 tall, not 12).
    pub(crate) bottom_adjoins: bool,
    // Text-block (DISPLAY_TEXT_BLOCK) fields. Its inline content is a RUN SEQUENCE (each run its own
    // font/size/spacing/line-height) in the `runs` buffer at [run_start, run_start+run_count); a run's
    // text is in `run_texts` at the run's index. `strut_lh` is the block's own resolved line-height and
    // `strut_asc` its baseline within that line box — the line-box STRUT each line grows from (a line's
    // box is max(ascent)+max(descent) over the strut and the runs on it, §10.8). Unused for a plain
    // block (run_count 0).
    pub(crate) run_start: i32,
    pub(crate) run_count: i32,
    pub(crate) strut_lh: f64,
    pub(crate) strut_asc: f64,
    // …which its lines do not grow from, but where a `<br>` ends one of nothing (Quirks §3.4, "the blocks ignore line-height
    // quirk"): each is as tall as what is on it, the block's own text as tall as the strut.
    pub(crate) ignores_strut: bool,
    // Float positioning (§9.5). `float_kind` 0 none / 1 left / 2 right; `clear` 0 none / 1 left / 2 right /
    // 3 both. `starts_bfc` marks a block that establishes a BLOCK FORMATTING CONTEXT — one flag because it is
    // one property: no float crosses the boundary in either direction, and its own margins do NOT collapse
    // with its children's (§8.3.1). A float's auto width shrink-to-fits and its auto height is its subtree's
    // (`measure_float`).
    pub(crate) float_kind: u8,
    // …and the number of the shape its `shape-outside` gives the lines beside it (float_shapes.rs), 0 for none.
    pub(crate) shape: u32,
    pub(crate) clear: u8,
    pub(crate) starts_bfc: bool,
    // Flex (§9) — PLACEMENT; the sizing inputs are further down (`flex_basis`, `flex_shrink`, …). On a flex
    // CONTAINER: `flex_justify` (main-axis distribution) 0 start / 1 center / 2 end / 3 space-between /
    // 4 space-around / 5 space-evenly, and `flex_main_gap` (px). On a flex ITEM: `flex_cross_align`
    // 0 start-or-stretch / 1 center / 2 end (a stretched item's cross size fills the line, so stretch folds
    // to a zero offset).
    pub(crate) flex_justify: u8,
    pub(crate) flex_main_gap: f64,
    pub(crate) flex_cross_align: u8,
    // Flex main axis: true = row (main is X / width), false = column (main is Y / height). The item
    // main/cross sizes swap accordingly.
    pub(crate) flex_main_is_x: bool,
    // Flex wrap: false = nowrap (one line, fills the cross), true = wrap or wrap-reverse (multi-line,
    // align-content stacks the lines). `flex_align_content` 0 flex-start / 1 center / 2 flex-end /
    // 3 space-between / 4 space-around / 5 space-evenly / 6 stretch / 7 start / 8 end — the last two kept
    // APART from 0 and 2 because they are flow-relative and only `align_content` knows which way the axis
    // runs. `flex_cross_gap` is the px gap between lines.
    pub(crate) flex_wrap: bool,
    // …those balanced (`flex-wrap: balance`), and its `flex-line-count` (`flex_lines.rs`).
    pub(crate) flex_balanced: bool,
    pub(crate) flex_line_count: u32,
    // `wrap-reverse`, which is NOT the same question as `flex_cross_far`: the wrap reversal is what the
    // flow-relative `start` / `end` follow, the physical direction is what every OFFSET is measured against,
    // and a `sideways-lr` container has one without the other.
    pub(crate) flex_cross_flip: bool,
    pub(crate) flex_align_content: u8,
    pub(crate) flex_cross_gap: f64,
    // Main axis reversed (row-reverse / column-reverse / rtl-row): the main axis runs from the FAR
    // physical edge back toward the near one. The abstract (main-start-relative) placement is unchanged;
    // only the final physical mapping mirrors, and the leading margin is the main-start-side one.
    pub(crate) flex_main_reverse: bool,
    // …and whether the CROSS axis runs from the far physical edge back (the walk's `FlexPlan::cross_far`). The
    // in-flow items do not need it — the walk's `FlexPlan::cross_align` has already flipped each item's align
    // onto the physical axis — but an
    // OUT-OF-FLOW child's static position is measured ALONG the axis itself, so it does. It is its own input
    // rather than `rtl`: those two agreed only while every non-`horizontal-tb` container was declined, and a
    // `vertical-rl` row's cross runs right-to-left with no `rtl` in sight.
    //
    // It is set for a cross running BOTTOM→top as much as for one running right→left, and every reader pairs
    // it with the AXIS rather than assuming the horizontal one — `along` below is the shape of that. Five
    // readers, all in `measure_flex` and the out-of-flow static position: the order the lines stack in, where
    // the stack starts, a `stretch` line's far edge, which edge a baseline GROUP anchors at, and which margin
    // is the leading cross one.
    pub(crate) flex_cross_far: bool,
    // `position: relative` offset (§9.4.3), resolved by the walk where no inset is a percentage (its
    // `relative`). It moves the box and its
    // subtree at PAINT time without touching the flow, so `place` adds it after the absolute origin; the
    // flow (margin collapse, sibling positions, float bands) is computed from the unshifted position. A box's
    // own offset PLUS the accumulated offset of the relative inline boxes whose fragment it sits in — those
    // have no records of their own, so an atomic inline inside them carries their shift here. 0 where neither
    // it nor any inline above it is relative.
    pub(crate) rel_x: f64,
    pub(crate) rel_y: f64,
    // …where its own inset is a PERCENTAGE, the walk sends the pairs instead and `with_percent_sizes` writes `rel_x` /
    // `rel_y` from them: [x fraction (NaN = nothing to resolve), `top` fraction (NaN = no percentage), `top` length
    // (NaN = auto), the same two for `bottom`, and the base `rel_x` / `rel_y` carried before any resolve — the inline
    // boxes' shift alone; the horizontal inset's length part is `rel_x_px`, clamped and negated with its fraction].
    // `top` wins where it resolves; a percentage one does not against an indefinite height, and `bottom` is used then —
    // such a `top` resolves to nothing. The base is kept apart because the resolved box REPLACES the input, and a box
    // measured again must not add its offset twice.
    pub(crate) rel_pct: [f64; 7],
    // …the horizontal inset's LENGTH part beside `rel_pct[0]`, whether that inset is `right` and so NEGATED (after it is
    // resolved: a comparison is negated as a whole), and each inset's PROGRAM — horizontal, `top`, `bottom` — where it
    // is a comparison function over affine operands (`bounded`).
    pub(crate) rel_x_px: f64,
    pub(crate) rel_x_neg: bool,
    // …and the relative INLINE boxes' chain it sits in, where one is a percentage (the walk's `add_chain_rel`): its
    // fraction of the containing block's width, of its height where definite, and the correction to the chain's length
    // in `rel_pct[6]` where that height is not. [0, 0, 0] for none.
    pub(crate) chain_rel: [f64; 3],
    // …and that chain's LENGTH parts, which `rel_pct[5..6]` (the base) already holds — kept apart so
    // the chain's WHOLE shift (`chain_shift`: these plus the fractions and programs at the basis, `set_relative_insets`)
    // can be taken back off, leaving the box's own (`Box::rel`).
    pub(crate) chain_px: [f64; 2],
    pub(crate) chain_shift: [f64; 2],
    // …and that chain's comparison functions, a PROGRAM per axis (the walk's `chain_rel`; `NO_MATH` for none).
    pub(crate) chain_math: [u32; 2],
    pub(crate) rel_math: [u32; 3],
    // A flex ITEM's AUTO margins. MAIN axis (§9.5): bit0 = main-start-side `auto`, bit1 = main-end-side —
    // these absorb the line's free space (free/autos each) before justify-content, which then yields
    // (it distributes nothing). CROSS axis (§8.1): bit2 = cross-start-side `auto`, bit3 = cross-end-side — these eat
    // the line's leftover and win over align-self. Sides are resolved by the walk through the flex axis +
    // main-reverse (`FlexPlan::auto_margin_bits`), so a given bit is always the abstract start/end margin.
    pub(crate) flex_item_auto: u8,
    // An OUT-OF-FLOW box (position:absolute / fixed; for a flex child, §4.1): 1 = out of flow, 2 = out of flow
    // as `position: fixed` (`OOF_FIXED`, which only the answer reads: `Box::out_of_flow`). It is removed from
    // the flow and from flex / grid sizing, and positioned against its containing block (`cb_index`, its
    // insets) by `place_out_of_flow`. 0 = an ordinary in-flow box.
    pub(crate) out_of_flow: u8,
    // …and whether it was BLOCK-LEVEL before its position made a block of it (the `display` it declares: CSS 2.1
    // §10.3.7's hypothetical box): its static position is a block box's — the content's start edge, under the line where
    // one is open — and an inline-level one's is the pen's.
    pub(crate) block_level: bool,
    // …and whether its static position is a top corner of its containing block rather than where the flow would have put
    // it (`STATIC_CORNER_LEFT` / `STATIC_CORNER_RIGHT`, 0 for the flow's): a box in the TOP LAYER's, laid out as the root's
    // sibling (CSS Position 4 §3.1: "its static position for left, right, and top is zero") — at the corner the initial
    // containing block's inline axis starts from.
    pub(crate) static_corner: u8,
    // TABLE border-spacing (§17.6.1), set only on a DISPLAY_TABLE node (0 elsewhere). `measure_table` sizes the
    // columns and rows and prefix-sums the tracks with this spacing to position every cell, row, row-group,
    // and the table box itself.
    pub(crate) sp_x: f64,
    pub(crate) sp_y: f64,
    // A table CELL's grid placement: its starting COLUMN (the Nth cell in a row is NOT at column N once a
    // colspan or a rowspan-from-above shifts it, so the walk's table grid resolves it) and its colspan /
    // rowspan. A spanning cell sits at col_x[col] / row_top[row] and is as large as the tracks it spans plus
    // the spacing between them. 0 / 1 / 1 on a non-cell node — but a COLUMN's, which are the columns it is, and an empty
    // row GROUP's, whose first is how many rows are above it.
    pub(crate) cell_col: usize,
    pub(crate) cell_colspan: usize,
    pub(crate) cell_rowspan: usize,
    // (border-collapse needs no flag here: the walk resolves the whole collapsed-border model (`collapse_borders`,
    // CSS 2.1 §17.6.2) and sends it as ordinary edges — border-spacing 0, each cell's halved borders as its own,
    // and the table's OWN border set to the outer half of its rim cells' borders with no padding — so
    // `measure_table` lays a collapse table out exactly like a separate one.)
    // Caption placement, on a table's CAPTION node: 0 = caption-side top (stacked above the grid, which is
    // offset down past every top caption), 1 = bottom (stacked below the grid). The caption's box is laid out by
    // `measure_table`; the `<table>` box is then the WRAPPER (captions + grid). 0 on every other node.
    pub(crate) caption_side: u8,
    // `direction: rtl`: the box's own INLINE axis runs backwards. 0 = ltr. Which PHYSICAL edge that
    // inline-start is depends on the writing mode, so each consumer pairs this with the axis: the block flow
    // places children from the right edge only where the inline axis is the horizontal one (`from_right`),
    // while a TABLE mirrors its columns off `direction` ALONE (`measure_table`) and mirrors horizontally,
    // because it never runs a table sideways. KNOWN GAP: Chrome reverses the columns down a vertical table's
    // inline axis instead.
    pub(crate) rtl: u8,
    // A text block's line alignment, PHYSICAL (the walk's `line_align` folds `start` / `end` through rtl) but in a block whose
    // paragraphs find their own direction (`plaintext`). It moves a line's content (`line_layout`).
    pub(crate) text_align: LineAlign,
    // A text block's `unicode-bidi` (bidi.rs `BIDI_*`, CSS Writing Modes 3 §2.4.1): `plaintext`, where each bidi
    // paragraph of its lines — up to a forced break — takes the direction of its first strong character
    // (`paragraph_rtl`), not the block's, and its lines start, align and indent from that side; `bidi-override` and
    // `isolate-override`, where its inline content is overridden to its direction.
    pub(crate) unicode_bidi: u8,
    // Whether a text block that nothing makes a line of has one all the same, of its strut alone (walk.rs `keeps_line`) —
    // and a `<textarea>` one after those of its text, for the caret (`control_text`): `KEEPS_*`.
    pub(crate) keeps_line: u8,
    // How far over and under its baseline the marker beside a list item's first line reaches, which that line is at least as
    // tall as (walk.rs `marker_line`): `NO_MARKER` for one beside none.
    pub(crate) marker_line: [f64; 2],
    // A box its contents give no baseline: layout containment's (CSS Contain 2 §3.3; walk.rs `takes_layout_containment`).
    pub(crate) contained: bool,
    // A LINE-CLAMP CONTAINER's line count (CSS Overflow 4 §5.3.1: `-webkit-line-clamp` on a `-webkit-box` whose
    // `-webkit-box-orient` is `vertical`, walk.rs `line_clamp`), 0 on every other box: the content after its Nth line is
    // laid out where it would be, and left out of its automatic height and of every block's around that line
    // (`LineClampPass`).
    pub(crate) line_clamp: u32,
    // A block's OWN `white-space` mode — a text block's, and a block container's too, whose
    // lines an intrinsic measure breaks by it: 0 normal, 1 nowrap, 2 pre, 3 pre-wrap, 4 pre-line,
    // 5 break-spaces. The three orthogonal behaviours it names — COLLAPSE whitespace (0/1/4) vs PRESERVE it
    // (2/3/5), SOFT-WRAP at break opportunities (0/3/4/5) vs never (1/2), a NEWLINE forcing a break (2/3/4/5)
    // — belong to the RUN they are
    // about, so `line_layout` reads those off `Run::ws_mode`. What it still asks of the BLOCK is whether the
    // LINE may break at all (a non-wrapping RUN forbids breaks inside itself, the opportunity before it is
    // the block's to give), `pin` in `text_intrinsic` ("a box that never wraps has its max-content for a
    // min-content", a question about the element), and the mode an empty block and the anonymous groups are
    // read under.
    // 5 shares 3's triple, which is why `line_layout` needs no arm of its own for it: a line under
    // `break-spaces` is a line under `pre-wrap`. The two part in the INTRINSIC measure alone — every
    // preserved space is content that never hangs, with a break after each — which `text_intrinsic`'s `modes`
    // gives 5 a tuple of its own for, rather than measuring it by 3's rule.
    pub(crate) ws_mode: u8,
    // The box is measured for its CONTENT height, its declared height set aside — set here, never by the walk:
    // `with_imposed_height(MEASURE_AUTO_HEIGHT)`, as a flex column asks for an item's content height. Such a box
    // takes the AUTO-height path wherever one is asked: a flex row recomputes its cross from its content clamped by
    // its min/max-height (the line its items align in, §9.4 step 15), and `definite_content_h` reports none.
    pub(crate) item_auto_height: bool,
    // A grid container's offset into the parallel `grids` buffer (see measure_grid). Read only when
    // `display == DISPLAY_GRID`; 0 (unused) for every other node.
    pub(crate) grid_start: i32,
    // The DECLARED inline sizing with NO percentage basis — what an intrinsic measure reads (`intrinsic_widths`):
    // `width` / `min-width` / `max-width` as declared (a percentage is NaN = auto there, having nothing to
    // resolve against), the item's `flex-basis` (NaN = auto / content) and whether it may grow (`flex-grow` > 0),
    // and the declared `box-sizing`. Kept apart from `width` / `min_w` / `max_w` / `border_box`, which the layout
    // overwrites with USED sizes — a resolved percentage, a box a parent imposes (a flexed or stretched item).
    pub(crate) decl_w: f64,
    pub(crate) decl_min_w: f64,
    pub(crate) decl_max_w: f64,
    // …and the block sizing likewise, `height` / `min-height` / `max-height` — which no layout of the box itself reads (its
    // automatic height is its content's), but its record turned into an orthogonal parent's frame does (`Input::turned`):
    // they are its inline sizing there.
    pub(crate) decl_h: f64,
    pub(crate) decl_min_h: f64,
    pub(crate) decl_max_h: f64,
    pub(crate) flex_basis: f64,
    pub(crate) flex_grow: f64,
    pub(crate) decl_border_box: bool,
    // Flex SIZING inputs (an item of a flex container): `flex-shrink`; `flex-basis`
    // resolved against the container's main size, or — beside a `flex_basis_frac` — the constant term that
    // fraction is added to (NaN = auto / a keyword — `flex_basis_kw` 0 none, 1 content,
    // 2 min-content, 3 max-content, 4 fit-content); whether the item scrolls across (its automatic minimum in
    // that axis is then zero, §4.5, and its baseline is clamped into its box); whether it STRETCHES in the
    // cross axis (`align-self: stretch` with an auto cross size and no auto cross margin). The items' main sizes
    // are computed here from these (`flex_row_sizes` / `flex_column_sizes`).
    pub(crate) flex_shrink: f64,
    pub(crate) flex_basis_cb: f64,
    // A PERCENTAGE `flex-basis` as a fraction of the container's main size (NaN = none), resolved here
    // (`flex_basis_at`) over the constant term `flex_basis_cb` carries beside it (a linear `calc()`'s; 0 for a
    // plain percentage) — and a container's main / cross gap percentages, over the px parts in
    // `flex_main_gap` / `flex_cross_gap`.
    pub(crate) flex_basis_frac: f64,
    // …and its PROGRAM, where it is a comparison function over affine operands (`max(30%, 10px)`).
    pub(crate) flex_basis_math: u32,
    // The plain PERCENTAGES among width / height / min-width / max-width / min-height / max-height, as fractions
    // of the containing block (NaN = that size is a length or auto, already in its own field). The parent resolves
    // them when it lays this box out (`with_percent_sizes`), writing the result into those fields.
    pub(crate) pct_sizes: [f64; 6],
    // …and the CONSTANT term beside each of those fractions, for a percentage inside a LINEAR `calc()`:
    // `calc(50% + 10px)` is `10 + 0.5 x basis`. 0 for a plain percentage. It is a field of its own rather than
    // the already-declared size, because `with_percent_sizes` WRITES its answer into `width` / `height` / … and
    // is run again at another basis (a grid item re-resolved at its track width) — a constant read back out of
    // the resolved field would be added once per resolve.
    pub(crate) pct_px: [f64; 6],
    // …and the PROGRAM of each, where the size is a comparison function over affine operands (`min(50%, 60px)`,
    // `min(10%, 5% + 20px, 90px)`): the whole value, evaluated at the basis the pair would be (`bounded`) — as the gaps,
    // the edges, the indent and the relative insets carry theirs. `NO_MATH` where the size is its pair.
    pub(crate) pct_math: [u32; 6],
    // …and which of the width, the height, the min-height and the max-height are `stretch` (CSS Sizing 4 §3.1): 100% in
    // `pct_sizes`, being as definite as a percentage, and here the margin box's of the room there is (`stretched_to`) — a
    // `min-width` or `max-width` of it being `bound_kw`'s.
    pub(crate) stretch_sizes: [bool; 6],
    // …and the margins' and padding's percentage parts (margin top / right / bottom / left, padding top / right /
    // bottom / left) as fractions of the containing-block WIDTH, 0 where there is none, beside the length parts the
    // walk sent (`edge_px`, kept apart from the fields a resolution overwrites).
    pub(crate) edge_frac: [f64; 8],
    pub(crate) edge_px: [f64; 8],
    // …and each edge's PROGRAM where it is a comparison function over affine operands (`padding: clamp(1rem, 5%,
    // 3rem)`), as the sizes carry theirs (`pct_math`) — a padding's floored at 0, as a padding is never negative.
    pub(crate) edge_math: [u32; 8],
    // The containing-block width this box's percentages were last resolved against (`with_percent_sizes`) — the
    // box's `cb_w`, which the geometry reads resolve a percentage padding / margin / inset against again.
    // NaN for a box whose percentages nothing resolved, as for one that has none: any basis answers alike there.
    pub(crate) basis_w: f64,
    // An out-of-flow box's inset percentages (top / right / bottom / left) as fractions of its containing block's
    // padding box — height for top / bottom, width for left / right — beside the length parts in `inset_*`.
    pub(crate) inset_frac: [f64; 4],
    // …and each inset's PROGRAM, where it is a comparison function over affine operands (`bounded`).
    pub(crate) inset_math: [u32; 4],
    pub(crate) flex_main_gap_frac: f64,
    // …and the PROGRAM of a value no pair can express, which is what a comparison function over affine operands is:
    // `min(10%, 20px)` is `10%` capped at 20, `clamp(5px, 10%, 12px)` is `10%` between 5 and 12, `min(10%, 5% + 20px,
    // 90px)` two lines that cross, capped. Every figure that can be written that way carries its program beside its
    // pair, evaluated at the basis (`bounded`); `NO_MATH` where the pair is it.
    pub(crate) flex_main_gap_math: u32,
    pub(crate) flex_cross_gap_math: u32,
    pub(crate) indent_math: u32,
    pub(crate) flex_cross_gap_frac: f64,
    pub(crate) flex_basis_kw: u8,
    pub(crate) scrolls_x: bool,
    pub(crate) scrolls_y: bool,
    // Whether the box CLIPS its content, per axis, and whether it is a SCROLL CONTAINER (`CLIP_X` / `CLIP_Y` /
    // `CLIP_SCROLLS`) — its overflow once the viewport has taken the root's, and the body's where the root has none
    // (`Walk::clip_flags`). It rides to the box, for the geometry (geometry.rs).
    pub(crate) clip: u8,
    // A `<button>`, or an image button that is its label: as wide as its CONTENT wants, whatever display it has and however
    // much room it is given (HTML's button layout IS shrink-to-fit — `block_child_width` routes an auto-width one through
    // the content-sized path), and its baseline is its content's however it scrolls (`child_baselines`).
    pub(crate) is_button: bool,
    // A BLOCK CONTAINER's `align-content` (CSS Box Alignment 3 §5.1.1, `BLOCK_*`): where its contents, moved as one, sit in a
    // content box of another height than theirs. 0 at its start; none for a table cell, which its row aligns (`cell_valign`).
    pub(crate) block_align: u8,
    // …and its `margin-trim` (css-box-4 §3.3, `TRIM_*`): the edges of its content box that the margins next to them stop at.
    pub(crate) margin_trim: u8,
    // TABLE: whether the box is the table's OWN to size — an in-flow block-level table, whose auto width
    // shrink-to-fits its columns (§17.5.2). False where the parent handed it a box (a grid area, a flex item's
    // flexed size, an out-of-flow inset box), and then the width the caller passed is the used one.
    pub(crate) self_sizes: bool,
    // Whether the box is an ORTHOGONAL FLOW ROOT: its block axis perpendicular to that of the flow it is laid out in (its
    // parent's), so that its record — written in its own frame but for its margins and insets, writing_modes.rs — sizes
    // it the other way round from the parent's: its width is its inline size, which the parent's BLOCK axis runs along,
    // and its block size is what the parent's inline axis gets (`measure_as`, `orthogonal_size`).
    pub(crate) orthogonal: bool,
    // …and its writing mode (writing_modes.rs `WM_*`): the frame its content is laid out in, which `place` turns into the
    // page's.
    pub(crate) wm: u8,
    // …and whether its dominant baseline is the CENTRAL one (walk.rs `central_baseline`): what is synthesized for an item of
    // a flex or grid container, or a row of a table, that has none (`item_baseline`, `synthesized_baseline`).
    pub(crate) central_lines: bool,
    // An orthogonal flow root's available INLINE space as its containing block gives it — that block's definite size
    // along the root's inline axis (its parent's block axis), resolved where its percentages are (`set_basis`), or the
    // initial containing block's where that is not definite (CSS Writing Modes 4 §7.3.1) — written into the record so a
    // kept measure is keyed on it. NaN on every other box, and on a root not yet resolved.
    pub(crate) orth_room: f64,
    // The room an orthogonal flow root in this box has along its height (`block_room`) by the bounds it declares, where this
    // record has others (`with_height_bounds`), infinite for none. NaN on every other.
    pub(crate) bounded_room: f64,
    // The horizontal EDGES with NO percentage basis — padding + border (`decl_edges_x`) and the margins
    // (`decl_margin_x`, `auto` counted as 0) as an INTRINSIC measure reads them, a percentage resolving to
    // nothing. The record's own `pl`/`pr`/`ml`/`mr` are cbW-resolved, which is the right
    // figure for LAYOUT and the wrong one for an intrinsic contribution.
    pub(crate) decl_edges_x: f64,
    // …and the vertical padding + border likewise, the horizontal ones of its record turned (`Input::turned`).
    pub(crate) decl_edges_y: f64,
    pub(crate) decl_margin_x: f64,
    // …and the left one of those margins alone, which a float is behind (`intrinsic_widths_of`).
    pub(crate) decl_margin_left: f64,
    // Whether `height` is a USED size settled OUTSIDE this box — a flex line's cross size, an inset box's — rather
    // than its own declaration; set by the layout where it imposes one. Only a TABLE reads it, and the two differ for one: a
    // DECLARED height is shared out over the rows with the caption stacked on top (Chrome: `height: 120px` plus
    // an 18px caption is 138 tall), while an imposed one is the WRAPPER's, the caption inside it (a stretched
    // flex item is exactly as tall as its line).
    pub(crate) height_from_outside: bool,
    // …and whether its height is the one its content came to by itself, or a part of such a box's: no height for a `stretch` in
    // it to fill, where a percentage does resolve against it (Chrome's; the text calls it definite for both, and Firefox has
    // no `stretch` height).
    pub(crate) height_is_own: bool,
    // TABLE CELL: the `%` fraction its `width` declared (NaN where it declares none) — a column's `pct`,
    // resolved against the width the columns share out rather than the table's own box (`distribute_columns`).
    pub(crate) cell_pct: f64,
    // TABLE CELL: its declared `height` is a MINIMUM, not a size (§17.5.3) — content taller than it grows the
    // box, and min/max-height clamp the result. Its natural flow height is kept in
    // `Box::natural_h`, which is the slack `vertical-align` distributes against.
    pub(crate) height_is_floor: bool,
    // A PREFERRED ASPECT RATIO (`aspect-ratio`, CSS Sizing 4 §4), width over height — 0 for none — and whether it is the
    // CONTENT box's (`auto && <ratio>`), where it is otherwise the box-sizing box's. A non-replaced box's automatic
    // height goes through it from its width (`with_ratio_height`); a replaced box's is in its intrinsic size.
    pub(crate) aspect: f64,
    pub(crate) aspect_content: bool,
    // The CONTENT size SIZE CONTAINMENT gives the box in place of its contents' (CSS Contain 2 §3.2, 3 §3.2), `[width,
    // height]`: its `contain-intrinsic-size`, 0 where that names none, and NaN in an axis its contents size.
    pub(crate) contain_size: [f64; 2],
    // …and whether a GRID ITEM is STRETCHED explicitly, `[across, down]` its own frame (`justify-self: stretch`, or `auto`
    // under the container's `justify-items: stretch`, and `align-self` likewise — the other way round for an orthogonal
    // one), which wins over its ratio there, where `normal` lets the ratio size it.
    pub(crate) stretch: [bool; 2],
    // A GRID ITEM's self-alignment in its area, `[inline, block]` (`GRID_STRETCH` … `GRID_END`, `GRID_BY_RATIO`):
    // stretched to fill it, or its own size placed at its left or top, centre, right or bottom (CSS Box Alignment 3 §6.1,
    // §6.2). An out-of-flow box's, the one that places it where neither inset of an axis is given: in a block container too,
    // `GRID_STRETCH` the start there.
    pub(crate) grid_self: [u8; 2],
    // …and an OUT-OF-FLOW box's between its insets, where neither of an axis is `auto` (CSS Positioned Layout 3 §4.1).
    pub(crate) inset_self: [u8; 2],
    // …and a GRID CONTAINER's `justify-content` (`GRID_*`): `normal` / `stretch` its auto columns stretched to fill it
    // (§11.8), any other its columns at their own sizes, placed at its start, centre or end.
    pub(crate) grid_justify: u8,
    // …and its `align-content`, the same for its rows.
    pub(crate) grid_align: u8,
    // …and what the grid it is an item of hands it of its own tracks, where it is a SUBGRID of it (CSS Grid 2 §9): the key of
    // that in the pass's store (`grid::Handed`), made of all it holds — so a record that is the same has the same tracks.
    // 0 for any other box.
    pub(crate) subgrid_tracks: u64,
    // TABLE CELL: how its content sits in the row-tall box (§17.5.3) — 0 baseline (its first baseline meets the
    // row's), 1 top, 2 middle, 3 bottom.
    pub(crate) cell_valign: u8,
    // TABLE CELL: it holds a PERCENTAGE-height descendant, so it may need a SECOND layout at the final row
    // height for that descendant to have a basis (§17.5.3). The walk answers it: the
    // question runs down a subtree of DECLARATIONS, stopping at a definite-height child and at a nested table
    // (each is its own percentages' containing block), and the layout may not walk that subtree at all.
    pub(crate) cell_pct_h_child: bool,
    // A mixed block's ANONYMOUS GROUP (§9.2.1.1, the walk's record for a run of its inline content): an anonymous
    // block box, whose inline content's containing block is the mixed block itself. So the percentage
    // HEIGHTS of what it holds resolve against the basis the mixed block hands its own children (`group_pct_h`,
    // written by that block when it measures its children), never against the group's own auto height.
    pub(crate) anon_group: bool,
    pub(crate) group_pct_h: f64,
    // What an automatic height of this box is to the percentage heights in it in QUIRKS mode (Quirks §3.5, "the percentage
    // height calculation quirk"; `PAST_*`): looked past to what its containing block's are of, `past_h` — NaN where that has
    // none either, and in a box not looked past.
    pub(crate) looked_past: u8,
    pub(crate) past_h: f64,
    // The box DECLARES a percentage height (or min- / max-height), or a vertical percentage offset: what reads an
    // INDEFINITE basis as nothing, which the layout around it counts (`INDEF_PCT_H_READS`), so a flex column lays an
    // item out again at its flexed height wherever its subtree read one: that measure cannot be reused at a definite basis.
    pub(crate) pct_h_decl: bool,
    // …the vertical percentage offset alone, which is the parent's frame's however the box is turned (`Input::turned`).
    pub(crate) pct_offset_y: bool,
    // TABLE ROW: the height it declares as a MINIMUM — the px length, or the `%` fraction resolved against what
    // the rows share out (each NaN where it declares none) — and its group's rank: 0 header, 1 body, 2 footer,
    // which decides who takes a declared table height's surplus.
    pub(crate) row_height: f64,
    pub(crate) row_pct: f64,
    pub(crate) row_rank: u8,
    // TABLE ROW, ROW GROUP, COLUMN: `visibility: collapse`, which takes its rows or its columns out of the table once they
    // are all sized (`measure_table`).
    pub(crate) track_collapsed: bool,
    // LINES the first of which a `::first-line` styles: how tall the strut is on it and its ascent, then each run's —
    // NaN for one it leaves as it is, and for an atomic, with how much further up it is there for its ascent — are in the
    // grid stream, from `grid_start`.
    pub(crate) first_line: bool,
    // TABLE: `table-layout: fixed` is declared. With a width to hand out it sizes the columns from the first
    // row alone (`fixed_column_widths`); with `width: auto` there is nothing to distribute and the content
    // algorithm takes over, which an auto `width` already says.
    pub(crate) table_fixed: bool,
    // TABLE: what its percentage columns make of its max-content width (`table_min_max_with_caption`): 0 for one with none,
    // `PCT_COLUMNS_WIDEN` what each would be that fraction of, `PCT_COLUMNS_ALONE` nothing past the columns' own,
    // `PCT_COLUMNS_OWN` as in its own layout.
    pub(crate) pct_columns: u8,
    pub(crate) flex_stretch: bool,
    // …or is where its cross size, `stretch`, finds no definite one to fill (`stretched_child`).
    pub(crate) stretches_auto_cross: bool,
    // On a flex CONTAINER: `flex-direction` is a `*-reverse` value (its baseline candidates run backwards; an
    // rtl row reverses the main axis without this).
    pub(crate) flex_dir_reverse: bool,
    // A REPLACED leaf (img / svg / a control / iframe …): sized from its intrinsic size — DATA the walk
    // carries (a decoded image's natural size, a control's chrome, an svg's viewBox) — by `replaced_box`. `ratio`
    // = the intrinsic size is a real aspect ratio (an image, a canvas, a viewBox); `ratio_only` = a ratio with no
    // intrinsic SIZE (a viewBox): the box wants what its container gives it. It lays out no children.
    pub(crate) replaced: bool,
    // …unless it LAYS OUT CHILDREN: a `<select multiple>` showing rows is a replaced box whose SIZE is the
    // control's chrome (`replaced_box`) and whose CONTENT is its options, stacked as ordinary blocks inside it
    // (Chrome gives each option a box; a dropdown's have none at all). Its box is pinned from the intrinsic data
    // and the block path lays the rows out inside it.
    pub(crate) lays_out_children: bool,
    pub(crate) ratio: bool,
    pub(crate) ratio_only: bool,
    // …and whether it is a FORM CONTROL — an `<input>`, a `<select>`, a `<textarea>`, a `<meter>`, a `<progress>` —
    // whose percentage max-width compresses nothing, where every other replaced box's does (CSS Sizing 3 §5.2.2 as
    // Chrome and Firefox read it).
    pub(crate) form_control: bool,
    // …and in which axes, [x, y], its container can squeeze it to nothing: one sized by a percentage there (walk.rs
    // `compressible`).
    pub(crate) compressible: [bool; 2],
    // A REPLACED box's baseline: 0 none — every one but a control's; 1 a text-drawing control's line
    // (`control_line_h` tall) centred in the content box plus its ascent (`control_line_asc`); 2 a list box — its content
    // box's bottom; 3 the BORDER box's bottom, which every OTHER control gives (a checkbox, a radio, a range, a meter, a
    // progress); 4 a textarea — its bottom on a line, and its first line of text's to a flex or grid container it is an
    // item of; 5 a file input, whose line is at the top of its content box however tall that is, `control_line_asc` below
    // it; 6 a colour's swatch, that much above its content box's bottom, which is `control_line_h` below its top at the
    // least.
    pub(crate) control_baseline: u8,
    pub(crate) control_line_h: f64,
    pub(crate) control_line_asc: f64,
    // Whether the text a control SHOWS (its runs, `control_lines`) is scrollable overflow of its box — all of it but a
    // field's placeholder, which the field clips and never scrolls to (Chrome: an `<input>`'s scrollWidth is its
    // clientWidth whatever placeholder it shows; a `<textarea>`'s grows with one).
    pub(crate) text_overflows: bool,
    // …and the room beside that line at its end, a number field's spinner's or a drop-down's arrow's.
    pub(crate) beside: f64,
    // Whether what goes past the end of a line of it is cut there (`text-overflow`): the painter is told of its lines (`CutLine`).
    pub(crate) cuts_lines: bool,
    // Its content's size — and of a `<textarea>` its text sizes, no replaced box, the least that is: its caret's.
    pub(crate) intrinsic_w: f64,
    pub(crate) intrinsic_h: f64,
    // …and, per axis, the PROGRAM a list box whose rows have a padding of percentages has its size of (walk.rs
    // `list_box_size`): its height at its content's width — once `turned`, its width at its content's height — the
    // intrinsic size the one without them.
    pub(crate) rows_math: [u32; 2],
    // An OUT-OF-FLOW box (`out_of_flow`), positioned by `place_out_of_flow`: the record index of its CONTAINING
    // BLOCK (or `CB_RECT` / `CB_INLINE`, below; `CB_NONE` on an in-flow box), its insets' length parts (NaN =
    // auto), resolved against the CB's padding box with `inset_frac`, and which of its margins are `auto` (bit 1
    // left, 2 right, 4 top, 8 bottom — they take the slack between two insets).
    pub(crate) cb_index: i32,
    // …where that record is a grid whose lines the box names, the offset of those in the `grids` buffer (−1 for none):
    // its containing block is the area between them (CSS Grid 2 §10.1), which the grid's layout leaves in `cb_rect`.
    pub(crate) area_start: i32,
    // …and the offset there of where it is placed by an anchor (anchors.rs `Place`; −1 for none), `PLACE_LEN` figures in the
    // page's axes from the corner of its containing block's padding box: the area it is laid out in instead, the one it is
    // kept in, each `[x, y, width, height]`, and the point it is centred on, NaN in an axis it is not.
    pub(crate) place_start: i32,
    // …and whether that block's block axis is the horizontal one, its own writing mode's or the principal one.
    pub(crate) cb_block_axis_is_x: bool,
    pub(crate) inset_top: f64,
    pub(crate) inset_right: f64,
    pub(crate) inset_bottom: f64,
    pub(crate) inset_left: f64,
    // A ROOT sized and placed as a float or an absolutely positioned box (`place_out_of_flow`) in the viewport (`ROOT_*`, 0
    // for neither).
    pub(crate) fits_content: u8,
    // Which of this box's margins are `auto` (1 left, 2 right, 4 top, 8 bottom) — the record carries the mask
    // because a resolved `auto` margin arrives as 0, indistinguishable from a declared one. The slack goes to
    // them: between the INSETS of an out-of-flow box (§10.3.7 / §10.6.4), and in the containing block for an
    // in-flow one (§10.3.3 — `margin: 0 auto`, how half the pages on the web centre their shell).
    pub(crate) auto_margins: u8,
    // HTML's LEGACY alignment on this box AS A CONTAINER (0 none, 1 center, 2 right, 3 left): `<center>` and
    // the `align` attribute move a narrower block-level descendant in its band the way `margin: auto` would.
    pub(crate) legacy_align: u8,
    // …and, on a fieldset's RENDERED LEGEND, how it sits across its fieldset (the walk's `legend_align`): 0 not one, 1 by
    // its own margins as a block does, 2 left, 3 center, 4 right (its `justify-self`) — never by its container's legacy
    // alignment.
    pub(crate) legend_align: u8,
    // …and, on a FIELDSET, how much of the space its block-start border takes (`bt`) its rendered legend added: "the
    // element's 'border-block-start-width' or the rendered legend's margin box size in the fieldset's block-flow
    // direction, whichever is greater" (HTML §15.3.12), which each measure of it settles (`lay_legend`) and keeps with its
    // box (`Box::legend_spill`): the record has it while the fieldset's contents are measured and once they are placed,
    // and is as the fieldset declares it whenever its parent asks about it in between. A height it
    // declares holds that much of it: "the space allocated for the rendered legend's margin box that spills out past the
    // border, if any, is expected to be subtracted from the 'block-size'".
    pub(crate) legend_spill: f64,
    // `text-indent` on a TEXT BLOCK: the px the indent narrows a line by, from the line's START edge (the
    // right one in rtl). Which LINES take it: the first, or with `hanging` every line BUT the first, and with
    // `each_line` the first after every forced break as well.
    // Its LENGTH part, and the percentage as a FRACTION of the block's own content width, which
    // the flow resolves (`line_layout`) and an INTRINSIC measure does not — a percentage has nothing to resolve
    // against before the box has been given any room (CSS Sizing 3), so `text_intrinsic` takes the length alone.
    pub(crate) indent_px: f64,
    pub(crate) indent_frac: f64,
    pub(crate) indent_hanging: bool,
    pub(crate) indent_each_line: bool,
    // …and whether the FIRST-LINE indent is already spent: an anonymous text block in a MIXED block carries
    // its container's indent, but only the first group that places a line (and nothing after a block-level
    // child) counts as the block's first line. The per-line rules still apply — a `hanging` indent indents
    // every line of the third group too.
    pub(crate) indent_spent: bool,
    // An INTRINSIC-SIZE KEYWORD on `width` (0 none, 1 min-content, 2 max-content, 3 fit-content): the box is as
    // wide as its own content asks rather than as wide as the room it is given — a block child, a flex or grid
    // item and an out-of-flow box alike. The pass ROOT and a REPLACED element have a basis of their own (the width
    // handed in, the intrinsic size).
    pub(crate) width_kw: u8,
    // …and one on `height`, which is the content height wherever a height is `auto` — so the one
    // place it differs is where an auto height would NOT be its content: an out-of-flow box between both vertical
    // insets, which an auto height stretches over and a keyword does not (CSS Sizing 3 §3.1 — the dialog UA's
    // `height: fit-content; inset-block: 0; margin: auto` is how a modal centres itself). A flex or grid item's
    // cross-axis stretch asks a DECLARED height, which a keyword already is not `auto` for.
    // Coded as `width_kw`.
    pub(crate) height_kw: u8,
    // …and whether its `min-height` and its `max-height` are one, which no length stands for: in the block axis every keyword
    // is the content's height — the height an `auto` one would have (CSS Sizing 3 §3.2) — which only a layout of it tells
    // (`height_bounds`). Chrome's figures; Firefox takes them for `auto` and `none`.
    // Coded as `bound_kw`, where `stretch` (4) is no keyword of the content's: an `auto` one, as a gap.
    pub(crate) height_bound_kw: [u8; 2],
    // …and the ones on `min-width` and `max-width`, coded as `width_kw` and 4 for `stretch`, which `min_w` and `max_w` hold the
    // figures of once the box has a containing block to be sized in (`resolve_keyword_bounds`).
    pub(crate) bound_kw: [u8; 2],
    // …and where that containing block is NOT a record of this pass — the viewport for a `fixed` box, an
    // ancestor above the pass root — its PADDING BOX arrives instead, in the pass's own (document) coordinates:
    // `cb_index` is CB_RECT and these four are x / y / width / height. `place_out_of_flow` reads one or the other
    // and does the same arithmetic either way, so the only difference between a viewport-positioned box and an
    // in-pass one is where the rectangle came from. A relatively-positioned INLINE of the pass is neither: it has
    // no record, but the line layout lays its fragments out, so `cb_index` is CB_INLINE and `cb_rect[0]` / `cb_rect[1]`
    // its first and last entries in the pass's inline table (`inline_padding_box`) — two where it is broken around a
    // block-level box. And where it is an area of a grid (`area_start`), these are its left, top,
    // right and bottom edges from the corner of that grid's padding box, NaN for one that is that box's own.
    pub(crate) cb_rect: [f64; 4],
    // A block-level box an inline box is BROKEN around (CSS 2.1 §9.2.1.1, the walk's `mixed_block`): the inline boxes it is
    // inside, as their entries in the pass's inline table — the first and how many, consecutive, the outermost first —
    // each of which has a fragment around the run of such boxes it is in (`block_part_frags`). `[-1, 0]` for none.
    pub(crate) block_part: [i32; 2],
    // …and whether one of its children is such a box, which only then are asked.
    pub(crate) holds_block_parts: bool,
    // A MULTI-COLUMN container's `column-count` (0 for `auto`) and `column-width` (NaN for `auto`), its gap in `flex_main_gap`
    // and the two beside that; and what any box says of its breaks, and a container of its `column-fill` (columns.rs `BREAK_*`).
    pub(crate) column_count: u16,
    pub(crate) column_width: f32,
    pub(crate) breaks: u8,
    // …and the fewest lines a break leaves of a text block before it and after it (`orphans`, `widows`).
    pub(crate) lines_kept: [u16; 2],
}

// Whether two records are the same to the BIT — NaN is itself and -0 is not 0 — as a layout cache has to ask of the
// record a kept subtree is measured under (`MeasureCache`). Every field is named: a field added to `Input` and not
// here does not compile, where a comparison that skipped it would hand back a layout the new field would have changed.
trait BitEq {
    fn bit_eq(&self, o: &Self) -> bool;
}
impl BitEq for f64 {
    fn bit_eq(&self, o: &f64) -> bool {
        self.to_bits() == o.to_bits()
    }
}
impl BitEq for f32 {
    fn bit_eq(&self, o: &f32) -> bool {
        self.to_bits() == o.to_bits()
    }
}
macro_rules! bit_eq_by_eq {
    ($($t:ty),*) => { $(impl BitEq for $t { fn bit_eq(&self, o: &$t) -> bool { self == o } })* };
}
bit_eq_by_eq!(bool, u8, u16, i32, u32, u64, usize, LineAlign, Justify);
impl<T: BitEq, const N: usize> BitEq for [T; N] {
    fn bit_eq(&self, o: &[T; N]) -> bool {
        self.iter().zip(o).all(|(a, b)| a.bit_eq(b))
    }
}
impl Run {
    // Bit for bit, the NaNs a run carries included (`walk_reuse` holds a pass's runs against the last pass's).
    pub(crate) fn same(&self, o: &Run) -> bool {
        let Run { kind, font, size, ls, ws, line_height, asc, other_faces, metric, ws_mode, tab_px, tab_min, line_mode, lands, plain, isolated, block_level, central, marked, justify } = self;
        kind.bit_eq(&o.kind) && font.bit_eq(&o.font) && size.bit_eq(&o.size) && ls.bit_eq(&o.ls) && ws.bit_eq(&o.ws)
            && line_height.bit_eq(&o.line_height) && asc.bit_eq(&o.asc) && other_faces.map(f64::to_bits) == o.other_faces.map(f64::to_bits) && metric.bit_eq(&o.metric)
            && ws_mode.bit_eq(&o.ws_mode) && tab_px.bit_eq(&o.tab_px) && tab_min.bit_eq(&o.tab_min)
            && line_mode.bit_eq(&o.line_mode) && lands.bit_eq(&o.lands) && plain.bit_eq(&o.plain) && isolated.bit_eq(&o.isolated)
            && block_level.bit_eq(&o.block_level) && central.bit_eq(&o.central) && marked.bit_eq(&o.marked) && justify.bit_eq(&o.justify)
    }
}
impl InlineBox {
    pub(crate) fn same(&self, o: &InlineBox) -> bool {
        let InlineBox {
            ml, right, mr, top, bottom, own_h, own_asc, own_first, strut_asc, strut_lh, quirky, line_mode, rel_x, rel_y, bt, br, bb, bl, f_ml,
            f_left, f_right, f_mr, f_top, f_bottom, left, math, rel_xf, rel_yf, rel_yi, rel_math, unicode_bidi, rtl, clone,
        } = self;
        ml.bit_eq(&o.ml) && right.bit_eq(&o.right) && mr.bit_eq(&o.mr) && top.bit_eq(&o.top) && bottom.bit_eq(&o.bottom)
            && own_h.bit_eq(&o.own_h) && own_asc.bit_eq(&o.own_asc) && own_first.unwrap_or([f64::NAN; 2]).bit_eq(&o.own_first.unwrap_or([f64::NAN; 2])) && strut_asc.bit_eq(&o.strut_asc)
            && strut_lh.bit_eq(&o.strut_lh) && *quirky == o.quirky && line_mode.bit_eq(&o.line_mode) && rel_x.bit_eq(&o.rel_x) && rel_y.bit_eq(&o.rel_y)
            && bt.bit_eq(&o.bt) && br.bit_eq(&o.br) && bb.bit_eq(&o.bb) && bl.bit_eq(&o.bl) && f_ml.bit_eq(&o.f_ml)
            && f_left.bit_eq(&o.f_left) && f_right.bit_eq(&o.f_right) && f_mr.bit_eq(&o.f_mr) && f_top.bit_eq(&o.f_top)
            && f_bottom.bit_eq(&o.f_bottom) && left.bit_eq(&o.left) && math.bit_eq(&o.math) && rel_xf.bit_eq(&o.rel_xf)
            && rel_yf.bit_eq(&o.rel_yf) && rel_yi.bit_eq(&o.rel_yi) && rel_math.bit_eq(&o.rel_math)
            && unicode_bidi.bit_eq(&o.unicode_bidi) && rtl.bit_eq(&o.rtl) && *clone == o.clone
    }
}
// The `marker_line` of a line beside no marker: less than any line, which a `line-height` under its font's can take past its
// baseline on either side.
pub(crate) const NO_MARKER: [f64; 2] = [f64::NEG_INFINITY; 2];
impl Input {
    pub(crate) fn same(&self, o: &Input) -> bool {
        let Input { nid, parent, display, border_box, width, height, min_w, max_w, min_h, max_h, mt, mr, mb, ml, pt, pr, pb, pl, bt, br, bb, bl, height_adjoins, minh_adjoins, bottom_adjoins, run_start, run_count, strut_lh, strut_asc, ignores_strut, float_kind, shape, clear, starts_bfc, flex_justify, flex_main_gap, flex_cross_align, flex_main_is_x, flex_wrap, flex_balanced, flex_line_count, flex_cross_flip, flex_align_content, flex_cross_gap, flex_main_reverse, flex_cross_far, rel_x, rel_y, rel_pct, rel_x_px, rel_x_neg, chain_rel, chain_px, chain_shift, chain_math, rel_math, flex_item_auto, out_of_flow, block_level, static_corner, sp_x, sp_y, cell_col, cell_colspan, cell_rowspan, caption_side, rtl, text_align, unicode_bidi, keeps_line, marker_line, contained, line_clamp, ws_mode, item_auto_height, grid_start, decl_w, decl_min_w, decl_max_w, decl_h, decl_min_h, decl_max_h, flex_basis, flex_grow, decl_border_box, flex_shrink, flex_basis_cb, flex_basis_frac, flex_basis_math, pct_sizes, stretch_sizes, pct_px, pct_math, edge_frac, edge_px, edge_math, basis_w, inset_frac, inset_math, flex_main_gap_frac, flex_main_gap_math, flex_cross_gap_math, indent_math, flex_cross_gap_frac, flex_basis_kw, scrolls_x, scrolls_y, clip, is_button, block_align, margin_trim, self_sizes, orthogonal, wm, central_lines, orth_room, bounded_room, decl_edges_x, decl_edges_y, decl_margin_x, decl_margin_left, height_from_outside, height_is_own, cell_pct, height_is_floor, aspect, aspect_content, contain_size, stretch, grid_self, inset_self, grid_justify, grid_align, subgrid_tracks, cell_valign, cell_pct_h_child, anon_group, group_pct_h, looked_past, past_h, pct_h_decl, pct_offset_y, row_height, row_pct, row_rank, track_collapsed, first_line, table_fixed, pct_columns, flex_stretch, stretches_auto_cross, flex_dir_reverse, replaced, lays_out_children, ratio, ratio_only, form_control, compressible, control_baseline, control_line_h, control_line_asc, text_overflows, beside, cuts_lines, intrinsic_w, intrinsic_h, rows_math, cb_index, area_start, place_start, cb_block_axis_is_x, inset_top, inset_right, inset_bottom, inset_left, auto_margins, legacy_align, legend_align, legend_spill, indent_px, indent_frac, indent_hanging, indent_each_line, indent_spent, width_kw, height_kw, height_bound_kw, bound_kw, cb_rect, fits_content, block_part, holds_block_parts, column_count, column_width, breaks, lines_kept } = self;
        nid.bit_eq(&o.nid)
            && parent.bit_eq(&o.parent)
            && display.bit_eq(&o.display)
            && border_box.bit_eq(&o.border_box)
            && width.bit_eq(&o.width)
            && height.bit_eq(&o.height)
            && min_w.bit_eq(&o.min_w)
            && max_w.bit_eq(&o.max_w)
            && min_h.bit_eq(&o.min_h)
            && max_h.bit_eq(&o.max_h)
            && mt.bit_eq(&o.mt)
            && mr.bit_eq(&o.mr)
            && mb.bit_eq(&o.mb)
            && ml.bit_eq(&o.ml)
            && pt.bit_eq(&o.pt)
            && pr.bit_eq(&o.pr)
            && pb.bit_eq(&o.pb)
            && pl.bit_eq(&o.pl)
            && bt.bit_eq(&o.bt)
            && br.bit_eq(&o.br)
            && bb.bit_eq(&o.bb)
            && bl.bit_eq(&o.bl)
            && height_adjoins.bit_eq(&o.height_adjoins)
            && minh_adjoins.bit_eq(&o.minh_adjoins)
            && bottom_adjoins.bit_eq(&o.bottom_adjoins)
            && run_start.bit_eq(&o.run_start)
            && run_count.bit_eq(&o.run_count)
            && strut_lh.bit_eq(&o.strut_lh)
            && strut_asc.bit_eq(&o.strut_asc)
            && *ignores_strut == o.ignores_strut
            && float_kind.bit_eq(&o.float_kind)
            && shape.bit_eq(&o.shape)
            && clear.bit_eq(&o.clear)
            && starts_bfc.bit_eq(&o.starts_bfc)
            && flex_justify.bit_eq(&o.flex_justify)
            && flex_main_gap.bit_eq(&o.flex_main_gap)
            && flex_cross_align.bit_eq(&o.flex_cross_align)
            && flex_main_is_x.bit_eq(&o.flex_main_is_x)
            && flex_wrap.bit_eq(&o.flex_wrap)
            && flex_balanced.bit_eq(&o.flex_balanced)
            && flex_line_count.bit_eq(&o.flex_line_count)
            && flex_cross_flip.bit_eq(&o.flex_cross_flip)
            && flex_align_content.bit_eq(&o.flex_align_content)
            && flex_cross_gap.bit_eq(&o.flex_cross_gap)
            && flex_main_reverse.bit_eq(&o.flex_main_reverse)
            && flex_cross_far.bit_eq(&o.flex_cross_far)
            && rel_x.bit_eq(&o.rel_x)
            && rel_y.bit_eq(&o.rel_y)
            && rel_pct.bit_eq(&o.rel_pct)
            && rel_x_px.bit_eq(&o.rel_x_px)
            && rel_x_neg.bit_eq(&o.rel_x_neg)
            && chain_rel.bit_eq(&o.chain_rel)
            && chain_px.bit_eq(&o.chain_px)
            && chain_shift.bit_eq(&o.chain_shift)
            && chain_math.bit_eq(&o.chain_math)
            && rel_math.bit_eq(&o.rel_math)
            && flex_item_auto.bit_eq(&o.flex_item_auto)
            && out_of_flow.bit_eq(&o.out_of_flow)
            && block_level.bit_eq(&o.block_level)
            && static_corner.bit_eq(&o.static_corner)
            && sp_x.bit_eq(&o.sp_x)
            && sp_y.bit_eq(&o.sp_y)
            && cell_col.bit_eq(&o.cell_col)
            && cell_colspan.bit_eq(&o.cell_colspan)
            && cell_rowspan.bit_eq(&o.cell_rowspan)
            && caption_side.bit_eq(&o.caption_side)
            && rtl.bit_eq(&o.rtl)
            && text_align.bit_eq(&o.text_align)
            && unicode_bidi.bit_eq(&o.unicode_bidi)
            && keeps_line.bit_eq(&o.keeps_line)
            && marker_line.bit_eq(&o.marker_line)
            && contained.bit_eq(&o.contained)
            && line_clamp.bit_eq(&o.line_clamp)
            && ws_mode.bit_eq(&o.ws_mode)
            && item_auto_height.bit_eq(&o.item_auto_height)
            && grid_start.bit_eq(&o.grid_start)
            && decl_w.bit_eq(&o.decl_w)
            && decl_min_w.bit_eq(&o.decl_min_w)
            && decl_max_w.bit_eq(&o.decl_max_w)
            && decl_h.bit_eq(&o.decl_h)
            && decl_min_h.bit_eq(&o.decl_min_h)
            && decl_max_h.bit_eq(&o.decl_max_h)
            && flex_basis.bit_eq(&o.flex_basis)
            && flex_grow.bit_eq(&o.flex_grow)
            && decl_border_box.bit_eq(&o.decl_border_box)
            && flex_shrink.bit_eq(&o.flex_shrink)
            && flex_basis_cb.bit_eq(&o.flex_basis_cb)
            && flex_basis_frac.bit_eq(&o.flex_basis_frac)
            && flex_basis_math.bit_eq(&o.flex_basis_math)
            && pct_sizes.bit_eq(&o.pct_sizes)
            && stretch_sizes.bit_eq(&o.stretch_sizes)
            && pct_px.bit_eq(&o.pct_px)
            && pct_math.bit_eq(&o.pct_math)
            && edge_frac.bit_eq(&o.edge_frac)
            && edge_px.bit_eq(&o.edge_px)
            && edge_math.bit_eq(&o.edge_math)
            && basis_w.bit_eq(&o.basis_w)
            && inset_frac.bit_eq(&o.inset_frac)
            && inset_math.bit_eq(&o.inset_math)
            && flex_main_gap_frac.bit_eq(&o.flex_main_gap_frac)
            && flex_main_gap_math.bit_eq(&o.flex_main_gap_math)
            && flex_cross_gap_math.bit_eq(&o.flex_cross_gap_math)
            && indent_math.bit_eq(&o.indent_math)
            && flex_cross_gap_frac.bit_eq(&o.flex_cross_gap_frac)
            && flex_basis_kw.bit_eq(&o.flex_basis_kw)
            && scrolls_x.bit_eq(&o.scrolls_x)
            && scrolls_y.bit_eq(&o.scrolls_y)
            && clip.bit_eq(&o.clip)
            && is_button.bit_eq(&o.is_button)
            && block_align.bit_eq(&o.block_align)
            && margin_trim.bit_eq(&o.margin_trim)
            && self_sizes.bit_eq(&o.self_sizes)
            && orthogonal.bit_eq(&o.orthogonal)
            && wm.bit_eq(&o.wm)
            && central_lines.bit_eq(&o.central_lines)
            && orth_room.bit_eq(&o.orth_room)
            && bounded_room.bit_eq(&o.bounded_room)
            && decl_edges_x.bit_eq(&o.decl_edges_x)
            && decl_edges_y.bit_eq(&o.decl_edges_y)
            && decl_margin_x.bit_eq(&o.decl_margin_x)
            && decl_margin_left.bit_eq(&o.decl_margin_left)
            && height_from_outside.bit_eq(&o.height_from_outside)
            && height_is_own.bit_eq(&o.height_is_own)
            && cell_pct.bit_eq(&o.cell_pct)
            && height_is_floor.bit_eq(&o.height_is_floor)
            && aspect.bit_eq(&o.aspect)
            && aspect_content.bit_eq(&o.aspect_content)
            && contain_size.bit_eq(&o.contain_size)
            && stretch.bit_eq(&o.stretch)
            && grid_self.bit_eq(&o.grid_self)
            && inset_self.bit_eq(&o.inset_self)
            && grid_justify.bit_eq(&o.grid_justify)
            && grid_align.bit_eq(&o.grid_align)
            && subgrid_tracks.bit_eq(&o.subgrid_tracks)
            && cell_valign.bit_eq(&o.cell_valign)
            && cell_pct_h_child.bit_eq(&o.cell_pct_h_child)
            && anon_group.bit_eq(&o.anon_group)
            && group_pct_h.bit_eq(&o.group_pct_h)
            && *looked_past == o.looked_past
            && past_h.bit_eq(&o.past_h)
            && pct_h_decl.bit_eq(&o.pct_h_decl)
            && pct_offset_y.bit_eq(&o.pct_offset_y)
            && row_height.bit_eq(&o.row_height)
            && row_pct.bit_eq(&o.row_pct)
            && row_rank.bit_eq(&o.row_rank)
            && track_collapsed.bit_eq(&o.track_collapsed)
            && first_line.bit_eq(&o.first_line)
            && table_fixed.bit_eq(&o.table_fixed)
            && pct_columns.bit_eq(&o.pct_columns)
            && flex_stretch.bit_eq(&o.flex_stretch)
            && stretches_auto_cross.bit_eq(&o.stretches_auto_cross)
            && flex_dir_reverse.bit_eq(&o.flex_dir_reverse)
            && replaced.bit_eq(&o.replaced)
            && lays_out_children.bit_eq(&o.lays_out_children)
            && ratio.bit_eq(&o.ratio)
            && ratio_only.bit_eq(&o.ratio_only)
            && form_control.bit_eq(&o.form_control)
            && compressible.bit_eq(&o.compressible)
            && control_baseline.bit_eq(&o.control_baseline)
            && control_line_h.bit_eq(&o.control_line_h)
            && control_line_asc.bit_eq(&o.control_line_asc)
            && text_overflows.bit_eq(&o.text_overflows)
            && beside.bit_eq(&o.beside)
            && cuts_lines.bit_eq(&o.cuts_lines)
            && intrinsic_w.bit_eq(&o.intrinsic_w)
            && intrinsic_h.bit_eq(&o.intrinsic_h)
            && rows_math.bit_eq(&o.rows_math)
            && cb_index.bit_eq(&o.cb_index)
            && area_start.bit_eq(&o.area_start)
            && place_start.bit_eq(&o.place_start)
            && cb_block_axis_is_x.bit_eq(&o.cb_block_axis_is_x)
            && inset_top.bit_eq(&o.inset_top)
            && inset_right.bit_eq(&o.inset_right)
            && inset_bottom.bit_eq(&o.inset_bottom)
            && inset_left.bit_eq(&o.inset_left)
            && auto_margins.bit_eq(&o.auto_margins)
            && legacy_align.bit_eq(&o.legacy_align)
            && legend_align.bit_eq(&o.legend_align)
            && legend_spill.bit_eq(&o.legend_spill)
            && indent_px.bit_eq(&o.indent_px)
            && indent_frac.bit_eq(&o.indent_frac)
            && indent_hanging.bit_eq(&o.indent_hanging)
            && indent_each_line.bit_eq(&o.indent_each_line)
            && indent_spent.bit_eq(&o.indent_spent)
            && width_kw.bit_eq(&o.width_kw)
            && height_kw.bit_eq(&o.height_kw)
            && height_bound_kw.bit_eq(&o.height_bound_kw)
            && bound_kw.bit_eq(&o.bound_kw)
            && cb_rect.bit_eq(&o.cb_rect)
            && fits_content.bit_eq(&o.fits_content)
            && block_part.bit_eq(&o.block_part)
            && holds_block_parts.bit_eq(&o.holds_block_parts)
            && column_count.bit_eq(&o.column_count)
            && column_width.bit_eq(&o.column_width)
            && breaks.bit_eq(&o.breaks)
            && lines_kept.bit_eq(&o.lines_kept)
    }
}
// `Input::pct_columns`.
pub(crate) const PCT_COLUMNS_WIDEN: u8 = 1;
pub(crate) const PCT_COLUMNS_ALONE: u8 = 2;
const PCT_COLUMNS_OWN: u8 = 3;
// `cb_index` for a box that has no containing block of this kind — an in-flow one.
pub(crate) const CB_NONE: i32 = -1;
// …for an out-of-flow box whose containing block is not in the pass but whose RECTANGLE is (cb_rect).
pub(crate) const CB_RECT: i32 = -2;
// …and for one whose containing block is an inline box of the pass, named by its inline-table index in cb_rect[0].
pub(crate) const CB_INLINE: i32 = -3;
// The figures of `Input::place_start`.
pub(crate) const PLACE_LEN: usize = 10;
// …an out-of-flow box that is `position: fixed` (`Input::out_of_flow`), and the axes one takes its static position in
// (`Box::static_axes`).
pub(crate) const OOF_FIXED: u8 = 2;
// …and one that is an `<svg>`'s `<foreignObject>` (`place_foreign`).
pub(crate) const OOF_FOREIGN: u8 = 3;
// …and one that is a fieldset's rendered legend, laid out with the fieldset itself (`lay_legend`): out of the flow of its
// contents alone, and a box in flow to everything outside the layout (`Box::out_of_flow`).
pub(crate) const OOF_LEGEND: u8 = 4;
pub(crate) const STATIC_BLOCK: u8 = 1;
pub(crate) const STATIC_INLINE: u8 = 2;
// …and the corner of its containing block a box takes its static position at (`Input::static_corner`).
pub(crate) const STATIC_CORNER_LEFT: u8 = 1;
pub(crate) const STATIC_CORNER_RIGHT: u8 = 2;
// …or, for a list item's OUTSIDE marker, the item's first baseline on its start side (`place_out_of_flow`).
pub(crate) const STATIC_CORNER_MARKER: u8 = 3;

pub(crate) const CROSS_BASELINE: u8 = 3;
pub(crate) const CROSS_BASELINE_LAST: u8 = 4;

pub(crate) const FLOAT_LEFT: u8 = 1;
pub(crate) const FLOAT_RIGHT: u8 = 2;
// `clear` 1/2 (left/right) align with FLOAT_LEFT/FLOAT_RIGHT so clearance_y compares against a float's
// side directly; CLEAR_BOTH clears either side.
pub(crate) const CLEAR_BOTH: u8 = 3;

// Run kinds in a text block's inline stream. TEXT is a maximal same-font piece (its text in `run_texts`
// at the run's index); OPEN/CLOSE are an inline element's horizontal edges (open = left margin+border+
// padding, reserved in the fit test and flushed onto the first line content lands on; close = right
// border+padding+margin, added on the last line); BR is a `<br>` hard break.
pub(crate) const RUN_TEXT: u8 = 0;
pub(crate) const RUN_OPEN: u8 = 1;
pub(crate) const RUN_CLOSE: u8 = 2;
pub(crate) const RUN_BR: u8 = 3;
// An ATOMIC inline (an inline replaced element — svg / img / a control): a single box on the line. `metric`
// is its margin-box width (advance), `asc` its ascent above the line baseline, `line_height` its full
// margin-box height (asc + descent). Placed like an unbreakable word; grows the line box by asc / descent. A ruby's
// (`ruby::Rubies`) has in `ls` how far its annotation is over what is before it, in `ws` the space its base ends in, and a
// `size` other than 0 where a justified line's room is in its base too, as its `justify` says.
pub(crate) const RUN_ATOMIC: u8 = 4;
// How an atomic hangs on its line when not by its own baseline (the code the walk's `vertical_align` arm sends): against
// the parent's font box, from the figure of that font its run carries.
const VA_MIDDLE: u8 = 1;
const VA_TEXT_TOP: u8 = 2;
const VA_TEXT_BOTTOM: u8 = 3;
const VA_BASELINE_MIDDLE: u8 = 4;
// A `<wbr>`: a zero-width soft-wrap opportunity carrying no metrics — it only lets the next word break
// before it (modelled as a width-0 collapsed space), and its presence keeps the flanking text runs distinct.
pub(crate) const RUN_WBR: u8 = 5;
// An OUT-OF-FLOW child of this text block: no advance, no line growth, no break opportunity — a marker that
// records where the flow had reached, which is that child's STATIC POSITION (§10.3.7).
pub(crate) const RUN_OOF: u8 = 6;
// A FLOAT written in this text block's inline content (`font` = its record): a block box wherever it was written,
// placed in the float context where the flow has reached — the top of the line it interrupts — and the rest of
// that line routes around it. No advance, no line growth, no break opportunity.
pub(crate) const RUN_FLOAT: u8 = 7;

// One item of a text block's inline stream. For TEXT: font/size/ls/ws/line_height measure its words,
// and `asc` is the run's ascent within its line box — its descent is
// `line_height - asc`, so a line's box height is max(asc)+max(descent) over its runs and the strut.
// For OPEN/CLOSE: the edges are the inline table's (`InlineBox`), `plain` their basis-less width. `kind` selects.
// A run's text, as UTF-16 code units, SHARED: a kept chunk's runs go into every pass that puts it back
// (`walk_reuse.rs` `KeptPass`), and a count is cheaper than a copy per run per pass.
pub(crate) type RunText = Option<std::rc::Rc<[u16]>>;
// What a `::first-line` makes of a run on the first line, where that is another: a TEXT's line height, its ascent, its face,
// size, letter and word spacing and tab stops, and the shift that raises it; the strut of an OPEN's box, its first two; and
// how much further up an ATOMIC is, the second alone. NaN first where it is as on any line. Then where from their start its text
// is, past the figures of all the runs, where its `text-transform` makes it another there: a unit each, as many as it has.
pub(crate) const FIRST_FIGURES: usize = 10;
// …and before them, what its box is on that line: the height and the ascent of the strut, then of its content box.
pub(crate) const FIRST_BOX: usize = 4;
impl Run {
    pub(crate) fn on_first_line(&self, figures: &[f64]) -> Run {
        let [lh, asc, face, size, ls, ws, tab_px, tab_min, shift, _] = *figures else { return *self };
        match self.kind {
            RUN_TEXT if !lh.is_nan() => Run { font: face as i32, size, ls, ws, line_height: lh, asc, other_faces: self.other_faces.map(|_| shift), tab_px, tab_min, ..*self },
            RUN_OPEN => Run { line_height: lh, asc, ..*self },
            RUN_ATOMIC if !asc.is_nan() => Run { asc: self.asc + asc, ..*self },
            _ => *self,
        }
    }
}
// …and all of a block's `runs`, with their texts, of the figures `first` it has for them (`Input::first_line_in`): none where
// no `::first-line` styles them.
fn on_first_line(runs: &[Run], run_texts: &[RunText], first: &[f64]) -> (Vec<Run>, Vec<RunText>) {
    let Some(figures) = first.get(FIRST_BOX..) else { return (Vec::new(), Vec::new()) };
    let figures = figures.chunks_exact(FIRST_FIGURES);
    let of = |((run, text), own): ((&Run, &RunText), &[f64])| {
        let cased = text.as_deref().filter(|_| !own[FIRST_FIGURES - 1].is_nan()).map(|text| {
            let at = own[FIRST_FIGURES - 1] as usize;
            first[at..at + text.len()].iter().map(|&u| u as u16).collect()
        });
        (run.on_first_line(own), cased.or_else(|| text.clone()))
    };
    runs.iter().zip(run_texts).zip(figures).map(of).unzip()
}
#[derive(Clone, Copy)]
pub(crate) struct Run {
    pub(crate) kind: u8,
    pub(crate) font: i32,
    pub(crate) size: f64,
    pub(crate) ls: f64,
    pub(crate) ws: f64,
    // A TEXT run's line-height (an ATOMIC's outer height, `RUN_ATOMIC`).
    pub(crate) line_height: f64,
    // An ascent above the line's baseline: a TEXT run's, or an ATOMIC's (its own baseline plus any shift).
    pub(crate) asc: f64,
    // A TEXT run some of whose characters are set in faces other than its own face — a split's other
    // members, a face a character its font does not map falls back to — under a `line-height` of `normal`: the
    // `vertical-align` shift that raises its glyphs, which the line each piece of it lands on is raised to the deepest
    // face of (`text_extent`). None on every other run, whose own face is all the line needs of it.
    pub(crate) other_faces: Option<f64>,
    pub(crate) metric: f64,
    // The `white-space` mode of the element this run belongs to — not the block's. An inline may declare its
    // own, and each of the three behaviours the property controls is asked of the run that behaviour is about:
    // whether THIS text's spaces collapse, whether a break may fall at THIS space, whether THIS newline forces
    // one. (Chrome: `aaaa<span style="white-space:nowrap"> </span>bbbb` stays on one line, where the same space
    // in a wrapping span opens the line.)
    pub(crate) ws_mode: u8,
    // The TAB STOP a tab in this run advances to, as the walk resolves it: `tab_px` is the spacing between
    // stops — the tab's OWN element's `tab-size`, so an inner `code { tab-size: 4 }` stops every 4 inside a
    // `pre { tab-size: 8 }`, counted in the BLOCK's space advance where the value is a number — and `tab_min`
    // is the block's half-space, the least a tab may advance. Stops are measured from the BLOCK's content
    // edge, so what a tab is worth depends on where the pen stands (`measure_at`'s `from`). The pair arrives
    // FINAL, so a `tab_px` of 0 means there is no stop to reach and a tab advances nothing.
    // (An OUT-OF-FLOW run has no text and reuses the pair for its relative chain's PROGRAMS, across and down — an
    // offset into the math table, NaN for none; see its arm in `line_layout`.)
    pub(crate) tab_px: f64,
    pub(crate) tab_min: f64,
    // How an ATOMIC hangs on its line, where that is not a question about its own ascent: 0 by its ascent
    // (`asc`, which every other `vertical-align` has already folded into), 1 the LINE BOX's top, 2 its bottom.
    // The two line-relative values cannot be an ascent, because the line's height is not known until every run
    // on it is placed — so such a box contributes none, raises `line_outer_min` instead, and is placed at the
    // line close. CSS 2.1 §10.8.1.
    // Its own field rather than one of the slots an ATOMIC leaves unread (`ls`, `ws`, `tab_px`, `tab_min`):
    // `line_height` and `metric` are already overloaded on this kind — they arrive as the alignment code and
    // the parent-font figure and leave as the box's outer height and advance — and a third reused slot is how
    // that pair became hard to read.
    pub(crate) line_mode: u8,
    // A CLOSE edge that MAY land on the line: either of its two halves (border + padding, then margin) has a
    // length or a percentage in it, whatever they sum to — it lands where one of them is still non-zero once
    // resolved in the line's block (`line_layout`). The halves are placed as two edges, so
    // `padding-right:5px; margin-right:-5px` puts a line down — Chrome gives the block 22 — where a test on the
    // SUM saw nothing. False on every other kind.
    pub(crate) lands: bool,
    // An OPEN / CLOSE edge's width with NO percentage basis — what an INTRINSIC measure reads, where the laid-out
    // line resolves the box's edges from the inline table (`InlineBox::resolved`). 0 on every other kind.
    pub(crate) plain: f64,
    // A TEXT run inside an inline box that isolates its content (`unicode-bidi: isolate`, `isolate-override`,
    // `plaintext`): a neutral to the paragraph around it, whose direction it never decides (`paragraph_rtl`).
    pub(crate) isolated: bool,
    // An OUT-OF-FLOW run's box, as its record says (`Input::block_level`).
    pub(crate) block_level: bool,
    // A TEXT or ATOMIC run on a line whose dominant baseline is `central` — a vertical typographic mode's (CSS Inline 3
    // §4.1: `vertical-rl` / `vertical-lr` under any `text-orientation` but `sideways`): its `asc` reaches up to the middle
    // of its box rather than to its alphabetic baseline, so the line lines up the middles. The walk has already folded
    // that into a text run's own `asc`; this asks it of the faces other than its own (`text_extent`) and of an atomic
    // that has no baseline of its own, whose central baseline is halfway between its margin edges.
    pub(crate) central: bool,
    // Whether a TEXT run has emphasis marks over it, and under it.
    pub(crate) marked: [bool; 2],
    // Where a TEXT run takes the room of a justified line (`text-justify`).
    pub(crate) justify: Justify,
}

impl Input {
    // An out-of-flow box with a containing block to be positioned from (every one the walk records has one).
    // This record with a border-box height IMPOSED on it (a flex item stretched to its line, or handed its
    // resolved main size): the declared height is replaced (content-box per `box-sizing`), the min/max clamp
    // still applies after (every box is clamped). NaN imposes nothing; MEASURE_AUTO_HEIGHT asks for the box's
    // CONTENT height whatever it declares (`item_auto_height`).
    fn with_imposed_height(self, h: f64) -> Input {
        if is_auto(h) {
            return self;
        }
        let mut n = self;
        if h == MEASURE_AUTO_HEIGHT {
            n.height = f64::NAN;
            n.item_auto_height = true;
            return n;
        }
        n.height = n.declared_height(h);
        n.item_auto_height = false;
        n
    }
    // Whether it has a `min-height` or a `max-height`.
    fn height_bounded(&self) -> bool {
        self.min_h > 0.0 || !is_auto(self.max_h) || self.height_bound_kw != [0; 2]
    }
    // This record with `min_h` and `max_h` for its bounds, which leave the orthogonal flow roots in it the room its own do —
    // and with neither (…an `auto` minimum left as it is).
    fn with_height_bounds(self, min_h: f64, max_h: f64) -> Input {
        let bounded_room = match self.block_room(f64::NAN) {
            _ if self.orthogonal => self.bounded_room,
            room if room.is_nan() => f64::INFINITY,
            room => room,
        };
        Input { min_h, max_h, height_bound_kw: [0; 2], bounded_room, ..self }
    }
    fn without_height_bounds(self) -> Input {
        self.with_height_bounds(if is_auto(self.min_h) { self.min_h } else { 0.0 }, f64::NAN)
    }
    // The border-box height this record comes to where it is laid out at `h`.
    fn height_at(&self, h: f64) -> f64 {
        clamp_min_max(h, self.border_height(self.min_h), self.border_height(self.max_h)).max(self.least_height())
    }
    // Whether a flex ROW's item is as wide as its ratio makes of the line it is stretched to.
    fn takes_width_of_cross(&self) -> bool {
        self.out_of_flow == 0 && self.flex_stretch && (self.aspect > 0.0 || (self.replaced && self.ratio))
    }
    // Whether a size it declares — by its place in `pct_sizes` — is a percentage.
    fn pct_size(&self, k: usize) -> bool {
        !self.pct_sizes[k].is_nan() || self.pct_math[k] != NO_MATH
    }
    // Whether it is a scroll container, whose automatic minimum size is zero (CSS Sizing 4 §4.3): `clip` makes none.
    fn scroll_container(&self) -> bool {
        self.clip & CLIP_SCROLLS != 0
    }
    // Whether a flex COLUMN's item, or a box as tall as its ratio makes it, is no shorter than its content: its `min-height`
    // is `auto` — which a percentage that finds no height to be of is not, but no minimum at all (CSS 2.2 §10.7).
    fn has_automatic_min_h(&self) -> bool {
        is_auto(self.min_h) && !self.pct_size(4)
    }
    // The border-box height a box's preferred aspect ratio makes of the width `w`, where its own is automatic: no less than its
    // edges.
    fn ratio_height(&self, w: f64) -> Option<f64> {
        if !(self.aspect > 0.0) || self.replaced || !is_auto(self.height) || !w.is_finite() {
            return None;
        }
        let content = self.aspect_content || !self.border_box;
        Some(if content { self.content_w(w) / self.aspect + self.sized_edges_y() } else { (w / self.aspect).max(self.sized_edges_y()) })
    }
    // This record with its automatic height through its preferred aspect ratio from the border-box width `w` it is laid
    // out at (CSS Sizing 4 §4.2) — a non-replaced box's: a replaced one's is its intrinsic size's — the box-sizing box's
    // ratio or the content box's, and a FLOOR its content grows past where it shows its overflow (the automatic minimum
    // size, §4.3): Chrome's `aspect-ratio: 2` block 300 wide is 150 tall, and taller with more content in it.
    #[inline]
    fn with_ratio_height(self, w: f64) -> Input {
        // (…a flex item's CONTENT height asked for — its flex base size in a column — is that one too: the transferred size)
        let Some(border_h) = self.ratio_height(w) else { return self };
        let mut n = self;
        n.item_auto_height = false;
        let h = n.declared_height(border_h);
        // (…a single-line flex COLUMN's a MIN-HEIGHT its content grows past, as the automatic minimum is — its auto height
        // laid out as one, so it flexes its items into its content, not into the ratio: Chrome's `aspect-ratio: 2`
        // column of a 300px item is 300 tall — where a wrapping one breaks its lines at the ratio's, a definite main
        // size, flex-aspect-ratio-008)
        if n.display == DISPLAY_FLEX && !n.flex_main_is_x && !n.flex_wrap && !n.scroll_container() && n.has_automatic_min_h() {
            n.min_h = if is_auto(n.max_h) || n.max_h < 0.0 { h } else { h.min(n.max_h) }; // (…no more than the box may be)
            return n;
        }
        n.height = h;
        // (…the automatic minimum only where `min-height` is `auto`: a `min-height: 0` box keeps its ratio, and so does one of
        // `min-height: min-content`, that being the size its ratio makes it)
        n.height_is_floor = !n.scroll_container() && n.has_automatic_min_h() && n.height_bound_kw[0] == 0;
        n
    }
    // The border-box height its contents' flow came to, or the one size containment gives it in its place.
    fn flow_height(&self, flowed: f64) -> f64 {
        if is_auto(self.contain_size[1]) { flowed } else { self.contain_size[1] + self.sized_edges_y() }
    }
    // This record with the height size containment gives an automatic one: what a flex or a grid container lays its items
    // out in.
    fn with_contained_height(self) -> Input {
        let h = self.contain_size[1];
        if is_auto(h) || !is_auto(self.height) {
            return self;
        }
        Input { height: if self.border_box { h + self.sized_edges_y() } else { h }, item_auto_height: false, ..self }
    }
    // Sum of the horizontal / vertical non-content edges (padding + border), used to convert between
    // content-box and border-box widths/heights.
    fn edges_x(&self) -> f64 {
        self.pl + self.pr + self.bl + self.br
    }
    // What a `::first-line` makes of this block of lines' first (`first_line`), in the grid stream.
    fn first_line_in<'a>(&self, grids: &'a [f64]) -> &'a [f64] {
        if self.first_line { &grids[self.grid_start as usize..] } else { &[] }
    }
    // Whether a table's columns are the FIXED algorithm's: those of `table-layout: fixed` and a width of anything but
    // `auto` or `max-content` (CSS Tables 3 §3.5.1).
    fn columns_fixed(&self) -> bool {
        self.table_fixed && (!is_auto(self.width) || matches!(self.width_kw, 1 | 3))
    }
    // The CONTENT width inside a border box — `w - (left edges) - (right edges)`, subtracted ONE SIDE AT A TIME
    // because floating-point subtraction is not associative. It matters on exactly the box this is for: a
    // SHRINK-TO-FIT width is `max-content + edges` by construction, so its content width lands on the line-break
    // boundary to the last bit, and summing the four edges first put it one ULP under — 249.27343749999997
    // against 249.2734375, which is one more line in the float and a box a different height (`padding: 0 19.2px`
    // around a 37-character run).
    fn content_w(&self, w: f64) -> f64 {
        ((w - (self.pl + self.bl)) - (self.pr + self.br)).max(0.0)
    }
    // How much of that is PERCENTAGE: what an intrinsic contribution leaves out (`decl_edges_x` resolves a
    // percentage to nothing) and what a box's OWN used width — a shrink-to-fit one — has to put back. Zero for
    // the common box, which declares no percentage edge at all.
    fn pct_edges_x(&self) -> f64 {
        self.edges_x() - self.decl_edges_x
    }
    // Whether the OVER side of its lines is their block-END one: `vertical-lr`'s, whose lines go from left to right and
    // whose line-over is on the right as `vertical-rl`'s is (CSS Writing Modes 4 §6.4).
    fn over_is_end(&self) -> bool {
        self.wm == crate::writing_modes::WM_VERTICAL_LR
    }
    // Whether its blocks stack the opposite way to those of `outer`, the box it is laid out in, along the same axis: what
    // is measured from its own block-start is then measured back from the far side there.
    fn opposes(&self, outer: &Input) -> bool {
        !self.orthogonal && crate::writing_modes::blocks_from_far(self.wm, outer.wm)
    }
    // The baseline its lines align on, synthesized from the block-start and the block-end edges of a box in it (CSS Box
    // Alignment 3 §9): the middle of them where it is the central one, else the edge that is their line-under one.
    fn synthesized_baseline(&self, [start, end]: [f64; 2]) -> f64 {
        match () {
            _ if self.central_lines => (start + end) / 2.0,
            _ if self.over_is_end() => start,
            _ => end,
        }
    }
    // The writing mode the baselines of an item of flex or grid container `n` that lie across its `axis` (0 its inline one, 1
    // its block one) are of (CSS Box Alignment 3 §9.1): the item's own, where its blocks stack along that axis, else — "an
    // axis-compatible writing mode must be assumed" — the container's along its block axis, and along its inline one
    // `horizontal-tb` for a vertical item and, for a horizontal one, `vertical-lr` or, right to left, `vertical-rl`: the side
    // its `safe self-start` fallback is on (§4.2). Chrome and Firefox take the side the container starts at for both, which
    // the CSS WG has them change ("the spec is right, change all the implementations", csswg-drafts #13539).
    fn baseline_mode(&self, n: &Input, axis: usize) -> u8 {
        use crate::writing_modes::{WM_HORIZONTAL_TB, WM_VERTICAL_LR, WM_VERTICAL_RL};
        match axis {
            _ if self.orthogonal == (axis == 0) => self.wm,
            1 => n.wm,
            _ if self.wm != WM_HORIZONTAL_TB => WM_HORIZONTAL_TB,
            _ if self.from_right() => WM_VERTICAL_RL,
            _ => WM_VERTICAL_LR,
        }
    }
    // Whether the box lays its own content out from the RIGHT of its frame: its inline axis runs backwards (`direction:
    // rtl`) — in a vertical writing mode up from the bottom, which `place` turns the frame's right into.
    pub(crate) fn from_right(&self) -> bool {
        self.rtl != 0
    }
    // The CONTENT height when the box's height is definite — declared or imposed, not one measured for its content
    // (`item_auto_height`) — as the final box will be clamped.
    // …clamped by the min/max the RECORD carries, which for a TABLE CELL are none in its block axis: they do not
    // apply there at all (CSS 2.2 §17.5.3 leaves their effect undefined; Chrome and Firefox read both as `auto`),
    // and the walk sends none there. The box's `box_h` clamps by the same record, and the two have to
    // agree, because this figure is the basis the cell's own PERCENTAGE-height descendants resolve against on its
    // second pass: a `max-height: 20px` cell in a 200px table hands its `height: 50%` child a basis of 97, as
    // Chrome says, not 20. A cell in a VERTICAL writing mode is the other way round — its height is its inline
    // axis, and its min/max-height clamp it (80, not its 18px line). KNOWN GAP: Chrome ignores the max under a
    // declared height there.
    fn definite_content_h(&self) -> Option<f64> {
        if is_auto(self.height) || self.item_auto_height {
            return None;
        }
        let border_h = clamp_min_max(self.border_height(self.height), self.border_height(self.min_h), self.border_height(self.max_h));
        Some((border_h.max(0.0) - self.edges_y()).max(0.0))
    }
    // The most content height it may have, whatever is in it: its definite one, or its `max-height`'s; infinite for neither.
    fn most_content_h(&self) -> f64 {
        let most = if is_auto(self.max_h) || self.content_height_bound(1) { f64::INFINITY } else { (self.border_height(self.max_h) - self.edges_y()).max(0.0) };
        self.definite_content_h().filter(|_| !self.height_is_floor).unwrap_or(most)
    }
    // The content height percentages of this box's are of: its definite one, or the one its aspect ratio gives a single-line
    // flex column, a floor to its content (`with_ratio_height`, which leaves no other's height automatic) — NaN where it has
    // neither: a `min-height` makes no height definite.
    fn percentage_h(&self) -> f64 {
        let floored = self.aspect > 0.0 && is_auto(self.height);
        self.definite_content_h().unwrap_or(if floored { self.content_h_or_floor() } else { f64::NAN })
    }
    // The content height a flex COLUMN's free space is measured in: the definite content height, else a min-height FLOOR — a
    // positive one, or what its aspect ratio makes of its width, whatever that is — else NaN (nothing to measure against).
    fn content_h_or_floor(&self) -> f64 {
        if let Some(h) = self.definite_content_h() {
            return h;
        }
        if is_auto(self.min_h) || (self.min_h <= 0.0 && !(self.aspect > 0.0)) { f64::NAN } else { (self.border_height(self.min_h) - self.edges_y()).max(0.0) }
    }
    // This box with its percentage sizes resolved against a containing block of `cb_w` × `cb_h` (NaN = an
    // indefinite height: a percentage height is then `auto`, a percentage min / max-height no clamp).
    fn with_percent_sizes(mut self, cb_w: f64, cb_h: f64) -> Input {
        self.resolve_percent_sizes(cb_w, cb_h);
        self
    }
    // …in place, as each step of it is: every box with a percentage is told on every measure, and a record is a thousand
    // bytes to copy.
    fn resolve_percent_sizes(&mut self, cb_w: f64, cb_h: f64) {
        // (…an orthogonal flow root's width being its inline size, along its containing block's height — or, where that is
        // not definite, the fallback §7.3.1 puts in its place, the initial containing block's: Chrome's `height: 50%` in a
        // 625px viewport is 312.5 — and its height along that block's width; its edges are of the block's inline size all
        // the same, CSS Writing Modes 4 §7.1)
        let (size_w, size_h) = if self.orthogonal { (self.orthogonal_room(cb_h), cb_w) } else { (cb_w, cb_h) };
        self.resolve_percent_edges(cb_w);
        self.resolve_percent_lengths(size_w, size_h);
        self.stretch_to(cb_w, cb_h);
        // …and a percentage height that resolved to AUTO leaves the box's bottom margin adjoining its last child's,
        // as an auto height does (the walk cannot say which without the basis).
        if !self.pct_sizes[1].is_nan() {
            self.bottom_adjoins = is_auto(self.height);
        }
        self.basis_w = cb_w;
        self.orth_room = if self.orthogonal { self.orthogonal_room(cb_h) } else { f64::NAN };
        self.set_relative_insets(cb_w, cb_h);
    }
    // …its sizes alone, of a width `size_w` and a height `size_h` in its own frame.
    fn resolve_percent_lengths(&mut self, size_w: f64, size_h: f64) {
        self.resolve_percents([size_w, size_h, size_w, size_w, size_h, size_h], [true; 6]);
    }
    // …those `told` alone, each of its own of `bases`.
    fn resolve_percents(&mut self, bases: [f64; 6], told: [bool; 6]) {
        let (fracs, px, math) = (self.pct_sizes, self.pct_px, self.pct_math);
        let sizes = [&mut self.width, &mut self.height, &mut self.min_w, &mut self.max_w, &mut self.min_h, &mut self.max_h];
        for (i, (size, basis)) in sizes.into_iter().zip(bases).enumerate().filter(|&(i, _)| told[i]) {
            // `frac * basis + px`, the same pair the EDGES resolve (`edge_px + edge_frac * cb_w`):
            // `px` is 0 for a plain percentage and the constant term of a linear `calc()` otherwise.
            if !fracs[i].is_nan() {
                // …never below zero: a size is non-negative, and only a math function can produce a negative
                // one (`calc(10% - 100px)` in 300px is a zero content box, its padding still around it).
                *size = if is_auto(basis) { f64::NAN } else { bounded(fracs[i] * basis + px[i], math[i], basis).max(0.0) };
            }
        }
    }
    // This box with each of its `stretch` sizes the one that makes its margin box fill `room_w` × `room_h` — of the flow it
    // sits in, an auto margin counting as none — or, in an axis with no definite room, `auto` or no bound (CSS Sizing 3 §4.2).
    pub(crate) fn stretched_to(mut self, room_w: f64, room_h: f64) -> Input {
        self.stretch_to(room_w, room_h);
        self
    }
    fn stretch_to(&mut self, room_w: f64, room_h: f64) {
        self.stretch_past(room_w, room_h, Input::m(self.mt) + Input::m(self.mb));
    }
    // …`margin_y` of its block margins counted.
    fn stretch_past(&mut self, room_w: f64, room_h: f64, margin_y: f64) {
        if self.stretch_sizes == [false; 6] {
            return;
        }
        let [across, down] = [room_w - Input::m(self.ml) - Input::m(self.mr), room_h - margin_y];
        let (across, down) = if self.orthogonal { (down, across) } else { (across, down) };
        let content = self.content_w(across);
        let width = if is_auto(across) { f64::NAN } else if self.border_box { content + self.edges_x() } else { content };
        let height = if is_auto(down) { f64::NAN } else { self.declared_height(down.max(self.least_height())) };
        for (k, size, stretched) in [(0, &mut self.width, width), (1, &mut self.height, height), (4, &mut self.min_h, height), (5, &mut self.max_h, height)] {
            if self.stretch_sizes[k] {
                *size = stretched;
            }
        }
    }
    // …and its margins and padding, of `cb_w` all eight.
    fn with_percent_edges(mut self, cb_w: f64) -> Input {
        self.resolve_percent_edges(cb_w);
        self
    }
    fn resolve_percent_edges(&mut self, cb_w: f64) {
        if !self.has_percent_edges() {
            return;
        }
        let edge = |i: usize| bounded(self.edge_px[i] + self.edge_frac[i] * cb_w, self.edge_math[i], cb_w);
        [self.mt, self.mr, self.mb, self.ml, self.pt, self.pr, self.pb, self.pl] = [0, 1, 2, 3, 4, 5, 6, 7].map(edge);
    }
    // The record of a SUBGRID of its grid's columns or of its rows, or of both: "always stretched in its subgridded
    // dimension(s): the align-self/justify-self properties on it are ignored, as are any specified width/height constraints"
    // (CSS Grid 2 §9).
    pub(crate) fn subgridded(self, [columns, rows]: [bool; 2]) -> Input {
        let mut n = self;
        let unsized_ = |n: &mut Input, sizes: [usize; 3]| {
            for k in sizes {
                (n.pct_sizes[k], n.pct_px[k], n.pct_math[k]) = (f64::NAN, 0.0, NO_MATH);
            }
        };
        if columns {
            [n.width, n.min_w, n.max_w, n.decl_w, n.decl_min_w, n.decl_max_w] = [f64::NAN; 6];
            (n.width_kw, n.bound_kw) = (0, [0; 2]);
            unsized_(&mut n, [0, 2, 3]);
            n.grid_self[0] = GRID_STRETCH;
            n.auto_margins &= !3;
        }
        if rows {
            [n.height, n.min_h, n.max_h, n.decl_h, n.decl_min_h, n.decl_max_h] = [f64::NAN; 6];
            (n.height_kw, n.height_bound_kw) = (0, [0; 2]);
            unsized_(&mut n, [1, 4, 5]);
            n.grid_self[1] = GRID_STRETCH;
            n.auto_margins &= !12;
        }
        n
    }
    // An ORTHOGONAL FLOW ROOT's record the way the flow it sits in reads it: its sizes and edges turned out of its own frame
    // into its parent's — its width the parent's height, its inline padding and borders the parent's block ones (their sums
    // being what a parent reads of them) — and no longer orthogonal there, its margins and insets the parent's already.
    // Any other box's record as it is.
    pub(crate) fn outer(self) -> Input {
        if self.orthogonal { self.turned(false) } else { self }
    }
    // Whether it is an absolutely positioned root of a width its content decides, not its declaration nor its two insets.
    fn fitted_root(&self) -> bool {
        let outer = self.outer();
        let between = !is_auto(self.inset_left) && !is_auto(self.inset_right);
        self.fits_content == ROOT_POSITIONED && is_auto(outer.width) && (outer.width_kw != 0 || !between)
    }
    // This record with a border-box height imposed on it by the flow it sits in (`with_imposed_height`): an orthogonal flow
    // root's inline size, its own frame's width — an auto one (MEASURE_AUTO_HEIGHT) an auto inline size.
    fn with_outer_height(self, h: f64) -> Input {
        self.through_outer(|o| o.with_imposed_height(h))
    }
    // This record with `change` made to it as the flow it sits in reads it (`outer`), and held in its own frame again — a
    // height asked of it as its parent's (`item_auto_height`) never its own.
    fn through_outer(self, change: impl FnOnce(Input) -> Input) -> Input {
        if !self.orthogonal {
            return change(self);
        }
        Input { item_auto_height: self.item_auto_height, ..change(self.outer()).turned(true) }
    }
    fn turned(self, orthogonal: bool) -> Input {
        let Input {
            width, height, min_w, min_h, max_w, max_h, pt, pr, pb, pl, bt, br, bb, bl, intrinsic_w, intrinsic_h, rows_math, scrolls_x, scrolls_y,
            compressible, pct_sizes, stretch_sizes, pct_px, pct_math, edge_frac, edge_px, edge_math, decl_w, decl_min_w, decl_max_w, decl_h,
            decl_min_h, decl_max_h, decl_edges_x, decl_edges_y, width_kw, height_kw, bound_kw, height_bound_kw, aspect,
            contain_size, stretch, ..
        } = self;
        // (…the six sizes' percentages, width / height / min-width / max-width / min-height / max-height, likewise)
        fn across<T: Copy>([w, h, min_w, max_w, min_h, max_h]: [T; 6]) -> [T; 6] {
            [h, w, min_h, max_h, min_w, max_w]
        }
        // (…and the padding's parts, the last four of the edges' — the margins, the first four, being the parent's already —
        // top for left and right for bottom)
        fn padding<T: Copy>([mt, mr, mb, ml, pt, pr, pb, pl]: [T; 8]) -> [T; 8] {
            [mt, mr, mb, ml, pl, pb, pr, pt]
        }
        Input {
            pct_sizes: across(pct_sizes),
            stretch_sizes: across(stretch_sizes),
            pct_px: across(pct_px),
            pct_math: across(pct_math),
            edge_frac: padding(edge_frac),
            edge_px: padding(edge_px),
            edge_math: padding(edge_math),
            orthogonal,
            width: height,
            height: width,
            min_w: min_h,
            min_h: min_w,
            max_w: max_h,
            max_h: max_w,
            decl_w: decl_h,
            decl_h: decl_w,
            decl_min_w: decl_min_h,
            decl_min_h: decl_min_w,
            decl_max_w: decl_max_h,
            decl_max_h: decl_max_w,
            decl_edges_x: decl_edges_y,
            decl_edges_y: decl_edges_x,
            width_kw: height_kw,
            height_kw: width_kw,
            bound_kw: height_bound_kw,
            height_bound_kw: bound_kw,
            pt: pl,
            pl: pt,
            pb: pr,
            pr: pb,
            bt: bl,
            bl: bt,
            bb: br,
            br: bb,
            intrinsic_w: intrinsic_h,
            intrinsic_h: intrinsic_w,
            rows_math: [rows_math[1], rows_math[0]],
            scrolls_x: scrolls_y,
            scrolls_y: scrolls_x,
            compressible: [compressible[1], compressible[0]],
            contain_size: [contain_size[1], contain_size[0]],
            stretch: [stretch[1], stretch[0]],
            // (…a ratio of width to height the other way up)
            aspect: if aspect > 0.0 { 1.0 / aspect } else { aspect },
            // (…and a percentage height its turned sizes declare, its relative offsets being the parent's already)
            pct_h_decl: [1, 4, 5].iter().any(|&k| !across(pct_sizes)[k].is_nan() || across(pct_math)[k] != NO_MATH) || self.pct_offset_y,
            ..self
        }
    }
    // The space an orthogonal flow root in this box has along its height, `h` where that is definite: "the smallest of … the
    // containing block's inner max size (if that is fixed) floored by its inner min size (if that is fixed)" and "the
    // initial containing block's size" where it is not (§7.3.1) — NaN for the last alone, which the root knows
    // (`orthogonal_room`). A percentage is not fixed (Chrome and Firefox). (KNOWN GAP: "the nearest ancestor scrollport's
    // inner size" is not among them.)
    fn block_room(&self, h: f64) -> f64 {
        if h.is_finite() {
            return h;
        }
        if !self.bounded_room.is_nan() {
            return if self.bounded_room.is_finite() { self.bounded_room } else { f64::NAN };
        }
        let fixed = |v: f64, k: usize| (v.is_finite() && !self.pct_size(4 + k) && !self.content_height_bound(k)).then(|| (self.border_height(v) - self.edges_y()).max(0.0));
        let Some(most) = fixed(self.max_h, 1) else { return h };
        let icb = ICB.with(Cell::get)[usize::from(!crate::writing_modes::is_vertical(self.wm))];
        most.max(fixed(self.min_h, 0).unwrap_or(0.0)).min(icb)
    }
    // The available inline space of an orthogonal flow root whose containing block's size along it is `room` (§7.3.1):
    // that, where it is definite, else the initial containing block's.
    fn orthogonal_room(&self, room: f64) -> f64 {
        if room.is_finite() {
            return room;
        }
        let icb = ICB.with(Cell::get);
        if crate::writing_modes::is_vertical(self.wm) { icb[1] } else { icb[0] }
    }
    // …that its containing block has, less its margins along it.
    fn orthogonal_fill(&self) -> f64 {
        (self.orthogonal_room(self.orth_room) - Input::m(self.mt) - Input::m(self.mb)).max(0.0)
    }
    // The room a replaced box of a ratio alone has for its width in a parent that has `room` for it: that, or — an orthogonal one —
    // what its ratio makes of the room along its own lines.
    fn ratio_room(&self, room: f64) -> f64 {
        if !self.orthogonal {
            return room;
        }
        replaced_box(&Input { height: f64::NAN, min_h: f64::NAN, max_h: f64::NAN, ..*self }, self.orthogonal_fill()).1
    }
    // …with the heights of `other`.
    fn with_heights(self, Input { height, min_h, max_h, .. }: Input) -> Input {
        Input { height, min_h, max_h, ..self }
    }
    // …and its heights alone, of the size `cb_h` its containing block has along them (an orthogonal flow root's its width).
    // A `stretch` one is of `room_h`: none where a grid or a flex column asks for widths (Chrome).
    fn with_percent_heights(mut self, cb_h: f64, room_h: f64) -> Input {
        if !self.has_percent_lengths() && self.stretch_sizes == [false; 6] {
            return self;
        }
        let widths = (self.width, self.min_w, self.max_w);
        self.resolve_percent_lengths(cb_h, cb_h);
        self.stretch_to(room_h, room_h);
        (self.width, self.min_w, self.max_w) = widths;
        self
    }
    // Its in-flow child `k` told of its content box, as `set_basis` does — an orthogonal flow root of the room it has along a
    // height that is not definite too (`block_room`).
    fn tell_child(&self, k: &mut Input, content_w: f64, content_h: f64) {
        k.set_basis(content_w, content_h);
        self.look_past(k, content_w, content_h);
        k.height_is_own = self.height_is_own && (k.stretch_sizes[1] || !k.pct_sizes[1].is_nan());
        if k.orthogonal && content_h.is_nan() {
            *k = k.with_inline_room(self.block_room(content_h));
        }
        if k.stretch_sizes != [false; 6] {
            *k = self.stretched_child(*k, content_w, content_h);
        }
    }
    // …and, in quirks mode, of the height its percentage one is of where this one's is automatic (`Input::looked_past`): a
    // `height` of a percentage alone, as the text and Firefox have it, where Chrome has a `calc()` too, with the bounds beside
    // it (both; Chrome has a bound alone too) — and that told on, for what is in it. A height is a physical one: of a box whose
    // lines are vertical none is looked past to, and a horizontal one in it has those lines' length (Chrome, Firefox).
    fn look_past(&self, k: &mut Input, content_w: f64, content_h: f64) {
        let past = match self.looked_past {
            PAST_NONE_TO => f64::NAN,
            _ if content_h.is_nan() => self.past_h,
            _ => content_h,
        };
        let told_on = if crate::writing_modes::is_vertical(k.wm) { f64::NAN } else if k.orthogonal { content_w } else { past };
        k.past_h = match k.looked_past {
            PAST_NONE | PAST_NONE_TO | PAST_NONE_QUIRKY_TABLE => f64::NAN,
            PAST_LESS_EDGES => k.past_within(told_on),
            _ => told_on,
        };
        if content_h.is_nan() && !past.is_nan() && !k.orthogonal && k.pct_px[1] == 0.0 && k.pct_math[1] == NO_MATH && !k.pct_sizes[1].is_nan() && !k.stretch_sizes[1] {
            k.resolve_percents([past; 6], [false, true, false, false, true, true]);
            k.bottom_adjoins = false;
        }
    }
    // …the root's and the body's less their own margins, borders and padding, as they would fill the viewport.
    fn past_within(&self, h: f64) -> f64 {
        (h - Input::m(self.mt) - Input::m(self.mb) - self.edges_y()).max(0.0)
    }
    // …its `stretch` sizes as they are in this box: a block's margin that would collapse with this one's counted as none (CSS
    // Sizing 3 §4.2), and the cross size of a flex item that finds no definite one the line's, as an `auto` one is.
    fn stretched_child(&self, k: Input, content_w: f64, content_h: f64) -> Input {
        let mut k = k;
        let content_h = if self.height_is_own { f64::NAN } else { content_h };
        if self.display == DISPLAY_BLOCK && !self.starts_bfc && k.float_kind == 0 {
            let [top, bottom] = [(self.bt + self.pt, k.mt), (self.bb + self.pb, k.mb)].map(|(edge, margin)| if edge > 0.0 { Input::m(margin) } else { 0.0 });
            k.stretch_past(content_w, content_h, top + bottom);
        } else if self.height_is_own {
            k = k.with_heights(k.stretched_to(content_w, content_h));
        }
        // (…one that finds none an `auto` height, which its last child's margin goes through)
        if self.height_is_own && k.stretch_sizes[1] {
            k.bottom_adjoins = true;
        }
        if k.stretches_auto_cross {
            let o = k.outer();
            k.flex_stretch = is_auto(if self.flex_main_is_x { o.height } else { o.width });
        }
        k
    }
    // …and, for an orthogonal flow root, its inline sizes, along that height of its containing block's, and the room it has
    // there: what its contribution to an intrinsic width of that block is laid out in, as its layout will be (Chrome and
    // Firefox: a flex item 4px tall is as wide as the lines its vertical text breaks into in 4px).
    fn with_inline_room(self, cb_h: f64) -> Input {
        let Input { width, min_w, max_w, orth_room, .. } = self.with_percent_sizes(f64::NAN, cb_h);
        Input { width, min_w, max_w, orth_room, ..self }
    }
    // …or, for a box with no percentage to resolve, only the note of the basis it was laid out on (`basis_w`): a record
    // whose percentages the walk already resolved still reports the width a geometry read resolves them against. (In place:
    // every box is told on every measure, and a record is a thousand bytes to copy.)
    fn set_basis(&mut self, cb_w: f64, cb_h: f64) {
        if self.has_percent_sizes() {
            self.resolve_percent_sizes(cb_w, cb_h);
        } else {
            self.basis_w = cb_w;
            self.orth_room = if self.orthogonal { self.orthogonal_room(cb_h) } else { f64::NAN };
        }
    }
    // …and a `position: relative` box's percentage insets, onto the base the record carried — apart from the sizes
    // for the one box whose two bases differ: a table CAPTION, whose `%` height resolves against nothing while its
    // offset resolves against the table's height (`measure_table`).
    fn set_relative_insets(&mut self, cb_w: f64, cb_h: f64) {
        let [x_frac, top_frac, top_px, bottom_frac, bottom_px, base_x, base_y] = self.rel_pct;
        let [chain_xf, chain_yf, chain_yi] = self.chain_rel;
        let [chain_xm, chain_ym] = self.chain_math;
        let chained = chain_xf != 0.0 || chain_yf != 0.0 || chain_yi != 0.0 || chain_xm != NO_MATH || chain_ym != NO_MATH;
        if x_frac.is_nan() && !chained {
            return;
        }
        self.chain_shift = self.chain_px;
        // (…re-derived from the base every time, so a box measured again at another basis never adds a figure twice.)
        let (mut x, mut y) = (base_x, base_y);
        if !x_frac.is_nan() {
            // An inset at a basis — its program where it has one; a zero fraction is its length at any basis, NaN included.
            let clamped = |k: usize, px: f64, frac: f64, basis: f64| {
                bounded(if frac == 0.0 { px } else { px + frac * basis }, self.rel_math[k], basis)
            };
            // An inset resolves to nothing where it is `auto` (a NaN length), to its length where it has no
            // percentage (a NaN fraction), to the pair where the height is definite, and to nothing otherwise — a
            // `0%` included, which is why "no percentage" cannot be a zero fraction.
            let at = |k: usize, px: f64, frac: f64| {
                if px.is_nan() {
                    None
                } else if frac.is_nan() {
                    Some(px)
                } else if is_auto(cb_h) {
                    None
                } else {
                    Some(clamped(k, px, frac, cb_h))
                }
            };
            y += at(1, top_px, top_frac).or_else(|| at(2, bottom_px, bottom_frac).map(|b| -b)).unwrap_or(0.0);
            let own = clamped(0, self.rel_x_px, x_frac, cb_w);
            x += if self.rel_x_neg { -own } else { own };
        }
        // …and the chain of relative inline boxes around it, whose containing block is this box's too.
        if chained {
            let cx = chain_xf * cb_w + bounded(0.0, chain_xm, cb_w);
            let cy = if is_auto(cb_h) { chain_yi } else { chain_yf * cb_h + bounded(0.0, chain_ym, cb_h) };
            x += cx;
            y += cy;
            self.chain_shift = [self.chain_px[0] + cx, self.chain_px[1] + cy];
        }
        self.rel_x = x;
        self.rel_y = y;
    }
    fn has_percent_lengths(&self) -> bool {
        self.pct_sizes.iter().any(|f| !f.is_nan())
    }
    fn has_percent_sizes(&self) -> bool {
        self.has_percent_lengths()
            || self.has_percent_edges()
            || !self.rel_pct[0].is_nan()
            || self.chain_rel != [0.0; 3]
            || self.chain_math != [NO_MATH; 2]
    }
    // …an edge with a percentage in it, or with a BOUND that is one (`max(12px, 10%)` has no fraction of its own).
    fn has_percent_edges(&self) -> bool {
        self.edge_frac.iter().any(|&f| f != 0.0) || self.edge_math.iter().any(|&m| m != NO_MATH)
    }
    // A flex item's resolved basis in a container whose main size is `main`: its percentage of that plus the
    // constant beside it, or its program, never less than nothing (auto where the main size is indefinite), else the length
    // the walk resolved.
    fn flex_basis_at(&self, main: f64) -> f64 {
        if self.flex_basis_frac.is_nan() {
            self.flex_basis_cb
        } else if is_auto(main) {
            f64::NAN
        } else {
            bounded(self.flex_basis_frac * main + self.flex_basis_cb, self.flex_basis_math, main).max(0.0)
        }
    }
    // This record with no width declared, nor a bound on one, but the keyword `width_kw`.
    fn undeclared(self, width_kw: u8) -> Input {
        let none = f64::NAN;
        let mut n = Input { width: none, min_w: none, max_w: none, decl_w: none, decl_min_w: none, decl_max_w: none, width_kw, bound_kw: [0; 2], compressible: [false; 2], ..self };
        for k in [0, 2, 3] {
            (n.pct_sizes[k], n.pct_math[k]) = (f64::NAN, NO_MATH);
        }
        n
    }
    // Whether its `flex-basis` is `auto`: its preferred main size's.
    fn auto_basis(&self) -> bool {
        is_auto(self.flex_basis) && is_auto(self.flex_basis_frac) && self.flex_basis_math == NO_MATH && self.flex_basis_kw == 0
    }
    // Whether its `min-width` (`k` 0) or its `max-width` (1) is a keyword of its content's widths — `min-content`,
    // `max-content`, `fit-content` — not `stretch`, which is of the room it has and is a length once it has one.
    fn content_bound(&self, k: usize) -> bool {
        matches!(self.bound_kw[k], 1..=3)
    }
    // …and its `min-height` / `max-height` likewise — but of a box of a preferred aspect ratio, whose height of its content is
    // the one its ratio makes: no bound of the height its content comes to.
    fn content_height_bound(&self, k: usize) -> bool {
        matches!(self.height_bound_kw[k], 1..=3) && !(self.aspect > 0.0 && !self.replaced)
    }
    // The least and the most its border box may be across (NaN = no bound), a content keyword's being what its ratio makes
    // of its height (`content_bound`) — but on a replaced box, whose ratio may be its natural one.
    fn width_bounds(&self) -> (f64, f64) {
        let to_border = |v: f64| if is_auto(v) || self.border_box { v } else { v + self.edges_x() };
        let transferred = if (self.content_bound(0) || self.content_bound(1)) && !self.replaced { ratio_width(self) } else { None };
        let bound = |k: usize, v: f64| transferred.filter(|_| self.content_bound(k)).unwrap_or(to_border(v));
        (bound(0, self.min_w), bound(1, self.max_w))
    }
    // A flex container's gaps along its main axis and across it, their percentages of these — never below zero: a gap is
    // non-negative, and a math function that comes out negative is clamped to it, as Chrome does.
    fn flex_gaps(&self, main_basis: f64, cross_basis: f64) -> [f64; 2] {
        [
            bounded(self.flex_main_gap + self.flex_main_gap_frac * main_basis, self.flex_main_gap_math, main_basis).max(0.0),
            bounded(self.flex_cross_gap + self.flex_cross_gap_frac * cross_basis, self.flex_cross_gap_math, cross_basis).max(0.0)
        ]
    }
    // Whether it is laid out apart from its container's contents and after them — an absolutely positioned box, a
    // `<foreignObject>` — which a rendered legend, laid out with its fieldset's border (`lay_legend`), is not.
    pub(crate) fn placed_after(&self) -> bool {
        !matches!(self.out_of_flow, 0 | OOF_LEGEND)
    }
    fn in_flow(&self) -> bool {
        self.out_of_flow == 0 && self.float_kind == 0
    }
    // This record, a fieldset's, with its block-start border `spill` wider for its legend, or that much less again below 0.
    fn with_legend_spill(self, spill: f64) -> Input {
        Input { bt: self.bt + spill, legend_spill: self.legend_spill + spill, ..self }
    }
    fn edges_y(&self) -> f64 {
        self.pt + self.pb + self.bt + self.bb
    }
    // …those a height it declares leaves out, where its `box-sizing` is `content-box` (`legend_spill`),
    fn sized_edges_y(&self) -> f64 {
        self.edges_y() - self.legend_spill
    }
    // the least border-box height it has whatever it declares — its border and padding — a legend being one of the contents
    // size containment lays out as if there were none (CSS Contain 2 §3.1; Chrome's and Firefox's `contain: size` fieldset
    // with a 2px border and no padding is 4 tall, its legend over it as always) —
    fn least_height(&self) -> f64 {
        if is_auto(self.contain_size[1]) { self.edges_y() } else { self.sized_edges_y() }
    }
    // the border-box height a declared one, `v`, is — `auto` as it is —
    fn border_height(&self, v: f64) -> f64 {
        if is_auto(v) || self.border_box { v } else { v + self.sized_edges_y() }
    }
    // and the height it would declare to be `h` tall as a border box.
    fn declared_height(&self, h: f64) -> f64 {
        if self.border_box { h } else { (h - self.sized_edges_y()).max(0.0) }
    }
    // Its least and most border-box height, where `content` is what an `auto` one comes to — which a keyword is
    // (`height_bound_kw`): its lines, or a floor above them, a ratio's.
    pub(crate) fn height_bounds(&self, content: f64) -> [f64; 2] {
        [(0, self.min_h), (1, self.max_h)].map(|(k, v)| if self.content_height_bound(k) { content } else { self.border_height(v) })
    }
    // A used margin, `auto` counted as 0 for block flow's vertical stacking (horizontal auto margins
    // take the slack where the placement distributes it — `auto_margins`).
    pub(crate) fn m(v: f64) -> f64 {
        if is_auto(v) { 0.0 } else { v }
    }
}

// Where the margins at the end of a box's content go (CSS 2.1 §8.3.1): no further than the box — whose edges, height or
// formatting context keep them, whose lines come after them, or a clearance above them does — or out of its bottom, with the
// box's own; or, all there is in it being one run, on through it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum RunEnd {
    Held,
    Passed,
    Through,
}

// The border-box a pass writes per node, in document coordinates — what the geometry reads it at (geometry.rs).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Box {
    pub(crate) nid: f64,
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) w: f64,
    pub(crate) h: f64,
    // The box's FIRST and LAST baselines as offsets from its border-box top:
    // a text block's first / last line baseline (the line's top + its ascent — strut and runs); a block, grid
    // or flex container's from the first / last in-flow child that has one (flex items in flex order); None
    // when no line is there to give one (a flex item then synthesises its bottom margin edge).
    pub(crate) first_baseline: Option<f64>,
    pub(crate) last_baseline: Option<f64>,
    // The baseline an INLINE-BLOCK made of this box hangs by — its last baseline under one more rule Blink applies
    // down the tree (CSS2 §10.8.1: a box whose `overflow` is not visible hangs from its bottom margin edge): a
    // SCROLL-CONTAINER child gives its bottom MARGIN edge, not its lines.
    pub(crate) inline_block_baseline: Option<f64>,
    // An ORTHOGONAL FLOW ROOT's first and last baselines, from its own block-start side: they lie across its parent's inline
    // axis, along which a grid's column aligns them (`item_baseline`), and it has none along the block one.
    pub(crate) orthogonal_baselines: [Option<f64>; 2],
    // A TABLE CELL's natural flow height (`height_is_floor`): what its content alone came to, before its own
    // declared floor or min/max raised the box and before the row stretched it — the slack `vertical-align`
    // distributes against. None for every other box.
    pub(crate) natural_h: Option<f64>,
    // Whether an AUTO height's min/max clamp MOVED it — its content was laid out against the height it came to,
    // not the one it was cut to, so a definite question asking for that same number
    // is not answered by laying it out at auto again (`flex_column_sizes`).
    pub(crate) clamped_h: bool,
    // Where the run of margins its content ends with goes (`RunEnd`), which is what a container that trims it follows.
    pub(crate) run_end: RunEnd,
    // The basis its percentages resolved against (`Input::basis_w`), None where nothing resolved one.
    pub(crate) cb_w: Option<f64>,
    // The margins its placement USED (top / right / bottom / left) where they are not what the record declared —
    // an `auto` one given the slack, an over-constrained one the remainder — which `getComputedStyle` reports. None where every side is the
    // declared one, and for a grid item, whose `auto` one Chrome and Firefox report as 0.
    pub(crate) used_margins: Option<[f64; 4]>,
    // Its OWN relative shift (x, y), already in `x` / `y` — the whole less the relative inline chain's around it
    // (`Input::chain_shift`), which belongs to those inlines: what the scrollable overflow region reads (a shifted child
    // extends its scroller from where it SITS, the end padding from where it was laid out). (0, 0) for a box that did not move itself.
    pub(crate) rel: [f64; 2],
    // Its EDGES as the pass used them, the percentages resolved against `cb_w`: padding, border and margin, each top /
    // right / bottom / left, an `auto` margin as 0 — what the geometry reads (`clientWidth`,
    // the scrollable overflow's margin boxes, a used padding in `getComputedStyle`) take, rather than resolving them
    // again from the cascade. None for a table ROW or ROW GROUP, whose record carries none: margins and padding do not
    // apply to it (CSS 2.1 §17.5), and a border it declares is its cells' to draw, so what it declares is not what the
    // pass used, and it is what a read of it asks.
    pub(crate) edges: Option<[f64; 12]>,
    // …whether it is OUT OF FLOW (`Input::out_of_flow`, `OOF_FIXED` for `position: fixed`) — and where it is, what
    // placed it: its containing block (`Input::cb_index`: a record, `CB_RECT` the viewport, `CB_INLINE` the inline entry `cb_inline`
    // names, `CB_NONE` none) and the axes it takes its static position in
    // (`STATIC_BLOCK` / `STATIC_INLINE`: no inset on either side). `cb_inline` is −1 where there is none: no field of
    // a box may be NaN, which compares unequal to itself and makes every box of the pass a changed one.
    pub(crate) out_of_flow: u8,
    pub(crate) cb: i32,
    pub(crate) cb_inline: i32,
    pub(crate) static_axes: u8,
    // Its computed `position` (`POSITION_*`) and what else of its style the geometry asks of every box (`TRAIT_*`), as the
    // walk read them (walk.rs `Traits`); 0 where the pass that built it set none.
    pub(crate) position: u8,
    pub(crate) traits: u8,
    // …and how it clips its content (`Input::clip`), and whether it is under layout containment (`Input::contained`).
    pub(crate) clip: u8,
    pub(crate) contained: bool,
    // The rectangle its LINES' content covers, `[left, top, right, bottom]` from its border box's origin — what of it
    // overflows the box is scrollable overflow (geometry.rs `extent`) — or, of a scroll container of blocks, a line at its
    // start as far down as its flow comes: past each box in it, by the margin collapsed after it; none for any other box.
    pub(crate) line_rect: Option<[f64; 4]>,
    // A line-clamp container's CLAMP POINT, from its border box's top, where it has one (`LineClampPass`): its content
    // after it is visually suppressed — no hit (hit_test.rs `suppressed_at`). It is scrollable overflow all the same, where
    // CSS Overflow 4 §5.3 says it does not "extend the scrollable overflow area": Chrome and Firefox both scroll the whole
    // content, and a page's "Read more" asks `scrollHeight > clientHeight` of the clamped box (geometry.rs `extent`).
    pub(crate) clamp_point: Option<f64>,
    // Whether the box is VISUALLY SUPPRESSED (§5.3.1): one a line-clamp container's flow holds after its clamp point — an
    // in-flow child of a block from the box the point stands before on, or an atomic of a line after it — and so painted
    // and hit as nothing (hit_test.rs `suppressed_at`), its own content with it.
    pub(crate) suppressed: bool,
    // Whether it is a ruby annotation that is hidden (`ruby::PART_HIDDEN`): neither painted nor hit (`RealmArena::hides`).
    pub(crate) hidden: bool,
    // …and, an out-of-flow box in the area of a grid that is its containing block, that area — `[left, top, width, height]`
    // from the grid's padding box — which its insets are of (CSS Grid 2 §10.1).
    pub(crate) area: Option<[f64; 4]>,
    // …and where its static position has its margin box, `[left, top, right, bottom]` from its border box's corner.
    pub(crate) static_at: [f64; 4],
    // Which of its block's lines an atomic inline is on, or a flex item of its container's, the first 1: 0 for any other box,
    // which is on none.
    pub(crate) line: u32,
    // …and whether that is a first line a `::first-line` styles — or, of a float or an out-of-flow box, whether it is written
    // on one.
    pub(crate) on_first_line: bool,
    // Whether it is a fieldset's RENDERED LEGEND (HTML §15.3.12, `OOF_LEGEND`) — a box of the fieldset's border, which the
    // fieldset neither clips nor scrolls — and, of a fieldset, how much of its block-start border in `edges` is the room
    // its legend takes past the border it declares (`Input::legend_spill`).
    pub(crate) legend: bool,
    pub(crate) legend_spill: f64,
    // Of a table, the width and the height its columns of `visibility: collapse` have taken out of it, which the box it is
    // laid out in places it by all the same (Chrome and Firefox).
    pub(crate) taken_out: [f64; 2],
}
impl Box {
    // Its size as the box it is in places it.
    fn placed_size(&self) -> [f64; 2] {
        [self.w + self.taken_out[0], self.h + self.taken_out[1]]
    }
    // A box as a pass starts it for record `n`: nowhere yet, clipping as the record says.
    fn of(n: &Input) -> Box {
        Box { clip: n.clip, contained: n.contained, ..Box::at(n.nid, [0.0; 4]) }
    }
    // This box laid out as `laid` was, by a layout of it that stands for another: what the box it is in says of it — where it
    // is, on which line, and whether it shows there — it says still.
    fn laid_out_as(&self, laid: Box) -> Box {
        let Box { x, y, used_margins, suppressed, line, on_first_line, .. } = *self;
        Box { x, y, used_margins, suppressed, line, on_first_line, ..laid }
    }
    // An orthogonal flow root's box, laid out in its own frame, as its parent has it: the other way round.
    fn turn(&mut self) {
        (self.w, self.h) = (self.h, self.w);
        self.taken_out.reverse();
        self.orthogonal_baselines = [self.first_baseline, self.last_baseline];
        (self.first_baseline, self.last_baseline, self.inline_block_baseline, self.natural_h) = (None, None, None, None);
    }
    // …and the box of node `nid` at `[x, y, w, h]`, and nothing else about it.
    pub(crate) fn at(nid: f64, [x, y, w, h]: [f64; 4]) -> Box {
        Box { nid, x, y, w, h, first_baseline: None, last_baseline: None, inline_block_baseline: None, orthogonal_baselines: [None; 2], natural_h: None, clamped_h: false, run_end: RunEnd::Held, cb_w: None, used_margins: None, rel: [0.0; 2], edges: None, out_of_flow: 0, cb: CB_NONE, cb_inline: -1, static_axes: 0, position: 0, traits: 0, clip: 0, contained: false, line_rect: None, clamp_point: None, suppressed: false, hidden: false, area: None, static_at: [0.0; 4], line: 0, on_first_line: false, legend: false, legend_spill: 0.0, taken_out: [0.0; 2] }
    }
}
// A box's style declares a transform, or its element is drawn under one of its own (a `<foreignObject>`); it has no margin
// box; it skips its contents; it may paint its children in an order of their own (`order`: a flex, grid or legacy box);
// a scroll may snap in it, or to it.
pub(crate) const TRAIT_TRANSFORMS: u8 = 1;
pub(crate) const TRAIT_NO_MARGINS: u8 = 2;
pub(crate) const TRAIT_SKIPS: u8 = 4;
pub(crate) const TRAIT_ORDERS: u8 = 8;
pub(crate) const TRAIT_SNAPS: u8 = 16;
pub(crate) const TRAIT_LEFT_OUT: u8 = 32;
pub(crate) const CLIP_X: u8 = 1;
pub(crate) const CLIP_Y: u8 = 2;
pub(crate) const CLIP_SCROLLS: u8 = 4;
pub(crate) const ROOT_FLOAT_LEFT: u8 = 1;
pub(crate) const ROOT_FLOAT_RIGHT: u8 = 2;
pub(crate) const ROOT_POSITIONED: u8 = 3;
pub(crate) const POSITION_STATIC: u8 = 1;
pub(crate) const POSITION_RELATIVE: u8 = 2;
pub(crate) const POSITION_ABSOLUTE: u8 = 3;
pub(crate) const POSITION_FIXED: u8 = 4;
pub(crate) const POSITION_STICKY: u8 = 5;

// Clamp a resolved main size by min/max (min wins over max, per CSS). `none` (NaN) bounds are skipped.
fn clamp_min_max(v: f64, min: f64, max: f64) -> f64 {
    let mut r = v;
    if !is_auto(max) && r > max {
        r = max;
    }
    if !is_auto(min) && r < min {
        r = min;
    }
    r
}

// The outcome of a pass: laid-out boxes (one per record, document coords), or Unsupported when the subtree
// uses a construct the layout does not model — the WHOLE pass is then declined (never a per-node mix): the
// page lays out its root box alone and the reason is counted.
pub(crate) enum Outcome {
    LaidOut(Laid),
    Unsupported,
}
impl Outcome {
    // What a pass laid out otherwise than `o`, the same records laid out again: None where it did not.
    pub(crate) fn differs_from(&self, o: &Outcome) -> Option<String> {
        let (Outcome::LaidOut(a), Outcome::LaidOut(b)) = (self, o) else {
            return matches!((self, o), (Outcome::LaidOut(_), _) | (_, Outcome::LaidOut(_))).then(|| "declined, or laid out, one time alone".to_owned());
        };
        if let Some(k) = (0..a.boxes.len()).find(|&k| a.boxes[k] != b.boxes[k]) {
            return Some(format!("record {k} box {:?}, laid out afresh {:?}", a.boxes[k], b.boxes[k]));
        }
        if a.frags != b.frags {
            return Some("fragments laid out otherwise afresh".to_owned());
        }
        if a.columns != b.columns {
            return Some("columns laid out otherwise afresh".to_owned());
        }
        (a.tracks != b.tracks).then(|| "grid tracks laid out otherwise afresh".to_owned())
    }
}
pub(crate) struct Laid {
    pub(crate) boxes: Vec<Box>,
    pub(crate) frags: Vec<FragRow>,
    // …and the text pieces, where the pass was asked for them (`TextRow`), and the rows of white space with no text of its
    // run beside it (`WHITE_ALONE`), each with how many pieces come before it, and those of the first lines themselves
    // (`LINE_ITSELF`).
    pub(crate) texts: Vec<TextRow>,
    pub(crate) whites: Vec<(usize, TextRow)>,
    pub(crate) first_lines: Vec<TextRow>,
    pub(crate) cut_lines: Vec<CutLine>,
    // …and the tracks each grid container was laid out with, by its record (`grid::UsedTracks`).
    pub(crate) tracks: Vec<(usize, grid::UsedTracks)>,
    // …and what the columns of its multi-column containers leave (columns.rs).
    pub(crate) columns: LaidColumns,
}

// An inline box the run stream opens — its entry in the walk's inline table, which the OPEN / CLOSE / WBR runs
// name by index in their `font` slot: the box's own figures, which its FRAGMENTS are laid out from.
#[derive(Clone, Copy, Debug)]
pub(crate) struct InlineBox {
    // The horizontal edges the line meets that the OPEN run's sum does not split: the opening margin (the fragment
    // starts past it) and the two closing halves, border + padding and margin (the fragment holds only the first).
    pub(crate) ml: f64,
    pub(crate) right: f64,
    pub(crate) mr: f64,
    // …and the vertical ones, which grow every fragment past the box's own font box without touching the line.
    pub(crate) top: f64,
    pub(crate) bottom: f64,
    // The box's own font CONTENT height and its ascent above the line's baseline.
    pub(crate) own_h: f64,
    pub(crate) own_asc: f64,
    // …and both on a first line a `::first-line` gives another font size, where one does.
    pub(crate) own_first: Option<[f64; 2]>,
    // …and its STRUT: the layout box its font and `line-height` make it, as its ascent above the line's baseline
    // (`vertical-align` included) and its height — what every line it has a fragment on grows to hold, whether
    // anything is in that fragment or not (CSS 2.1 §10.8: "empty inline elements … still have a line height").
    // Both 0 for a box with none: a `<br>`'s or a `<wbr>`'s, and one the quirks-mode line height calculation quirk
    // gives a line-height of zero (`Walk::quirky_lines`).
    pub(crate) strut_asc: f64,
    pub(crate) strut_lh: f64,
    // …and whether the quirk would give it none but for text of its own: a line it is open across with nothing of its
    // own on it — only a box inside it ending the line with a `<br>` — takes no strut from it (Chrome and Firefox:
    // `<span style="line-height:40px">a<span style="line-height:10px"><br><br>b</span></span>` is 40 + 10 + 10).
    pub(crate) quirky: bool,
    // How it hangs on its line where that is from an edge of the line box (`Run::line_mode`): with all that is in it on the
    // line, on a baseline of its own.
    pub(crate) line_mode: u8,
    // The `position: relative` offset accumulated down the inline chain, which moves the fragments at paint time.
    pub(crate) rel_x: f64,
    pub(crate) rel_y: f64,
    // Its borders, which its padding box — an out-of-flow descendant's containing block — lies inside.
    pub(crate) bt: f64,
    pub(crate) br: f64,
    pub(crate) bb: f64,
    pub(crate) bl: f64,
    // The edges' PERCENTAGES, as fractions of the content width of the block laying the line out (§8.3/8.4: an inline
    // box's margins and padding resolve against its containing block's width) beside the length parts above and on
    // the OPEN run: margin-left, the opening border + padding, then the closing halves and the vertical edges.
    pub(crate) f_ml: f64,
    pub(crate) f_left: f64,
    pub(crate) f_right: f64,
    pub(crate) f_mr: f64,
    pub(crate) f_top: f64,
    pub(crate) f_bottom: f64,
    // …the opening edge's own length (border + padding), which the OPEN run carries only summed with `ml`, and each
    // edge's PROGRAM where it is a comparison function over affine operands — ml, left, right, mr, top, bottom, each
    // with its border — which is why the two opening halves are kept apart: each resolves on its own (`bounded`).
    pub(crate) left: f64,
    pub(crate) math: [u32; 6],
    // …and the relative offset's percentages (the walk's `chain_rel`): its fraction of the block's width, of its
    // height where that is definite, and the vertical figure to take where it is not (`rel_y` being the definite
    // one's length).
    pub(crate) rel_xf: f64,
    pub(crate) rel_yf: f64,
    pub(crate) rel_yi: f64,
    // …and its comparison functions' share, a PROGRAM per axis: across, and down where the height is
    // definite.
    pub(crate) rel_math: [u32; 2],
    // Its `unicode-bidi` (bidi.rs `BIDI_*`) and whether its `direction` is rtl: the explicit embedding it opens around its
    // content, and that embedding's direction.
    pub(crate) unicode_bidi: u8,
    pub(crate) rtl: bool,
    // Whether each line it is on has all its edges (CSS Break 3 §5.4.1, `box-decoration-break: clone`), and not its start edges on
    // the first alone and its end edges on the last.
    pub(crate) clone: bool,
}
impl InlineBox {
    // Its edges resolved in a block `content_w` wide: the fractions folded into the lengths, between their bounds —
    // and its relative offset, against that width and the block's height `pct_h` (NaN where indefinite).
    fn resolved(mut self, content_w: f64, pct_h: f64) -> InlineBox {
        self.rel_x += self.rel_xf * content_w + bounded(0.0, self.rel_math[0], content_w);
        self.rel_y = if is_auto(pct_h) { self.rel_yi } else { self.rel_y + self.rel_yf * pct_h + bounded(0.0, self.rel_math[1], pct_h) };
        let at = |k: usize, px: f64, frac: f64| {
            bounded(if frac == 0.0 { px } else { px + frac * content_w }, self.math[k], content_w)
        };
        self.ml = at(0, self.ml, self.f_ml);
        self.left = at(1, self.left, self.f_left);
        self.right = at(2, self.right, self.f_right);
        self.mr = at(3, self.mr, self.f_mr);
        self.top = at(4, self.top, self.f_top);
        self.bottom = at(5, self.bottom, self.f_bottom);
        self
    }
    // …and with its OPEN run's edges its physical RIGHT ones and its CLOSE run's its left ones, where its direction is rtl
    // on a line that reorders — its START edge, which goes down on the first line it is on (CSS 2.1 §8.6): what the line
    // has to fit before its content, and what after. (Where on its line each goes is the reordering's: bidi.rs
    // `LineOrder`, which puts its left edge on its content's left.)
    fn oriented(mut self, reorders: bool) -> InlineBox {
        if reorders && self.rtl {
            std::mem::swap(&mut self.ml, &mut self.mr);
            std::mem::swap(&mut self.left, &mut self.right);
        }
        self
    }
    // …its left and its right edge, each `[border and padding, margin]`, whichever of them it opens with.
    fn sides(&self) -> [[f64; 2]; 2] {
        let (start, end) = ([self.left, self.ml], [self.right, self.mr]);
        if self.rtl { [end, start] } else { [start, end] }
    }
}
// …and what the pass answers for one: [inline index, x, y, w, h, hang, first] per fragment, in document coordinates — `hang` how
// much of it, along its line, is preserved white space that hangs at an end of that: its right end, or below 0 its left one —
// and `first` 1 where it is on a first line a `::first-line` styles, and `BLOCK_RUN` where it is on no line but around the
// blocks its box is broken around (`block_part_frags`).
pub(crate) type FragRow = [f64; 7];
pub(crate) const BLOCK_RUN: f64 = -1.0;
// One TEXT PIECE a line placed, for a painter: [run, start, end, x, y, baseline, width, justify, pen, height, beside] — the
// run's index in the pass's stream and the UTF-16 range of its text the piece draws (an EMPTY range is the HYPHEN a soft
// hyphen shows where the line breaks at it, which is in no text — at the end of the piece the soft hyphen ends), where
// its advance starts, the top and the baseline of its LINE (the run's own `vertical-align` shift is the painter's to
// apply), the advance the line reserved for it, what a justified line added to each no-break space inside it, the pen it
// was measured from — its distance from the content edge before the line was aligned, which a tab's stop is counted
// from — its line's height, the band a point on the line falls in, and what the line holds beside it (its hanging white
// space aside: `BESIDE_BEFORE`, `BESIDE_AFTER`), which says whether a space on that side is on the line; then how many
// pieces of its line come before it — a line's pieces are consecutive rows, so one line is the rows from a 0 to the
// next 0 — and 1 where a soft wrap ended its line (not a `<br>`, a preserved newline, or its block's end), the white
// space it hangs a wrap's; and its bidi level (bidi.rs), its characters running from its right edge where that is odd —
// it reads right to left — and the levels of the characters just before and after it, which the white space there is
// drawn at (`Levels::around`). In the block's border-box frame until `place` moves it into the document's, as a
// fragment is. Only glyph-bearing pieces: white space draws nothing.
pub(crate) type TextRow = [f64; TEXT_ROW_LEN];
// …the length of one: the sixteen fields above, then the FRAME its line is in where that is a vertical writing mode's
// (writing_modes.rs) — its writing mode, its physical origin and its size, `[inline, block]` — and the piece's other
// figures left in that frame: its x along its line and its y across it, as a horizontal line's are, which `text_row_rect`
// and `text_row_point` turn into the page's and back. A horizontal piece's writing mode is 0 and its figures the page's.
// Last, what its line was justified by: how much wider each space beside the piece is, where the line holds that; and where the
// white space before it and after it starts, from where the piece does — after it on a line that reorders alone
// (`LineOrder::spaces`), and before it, elsewhere, as the pen went, a justified line's share not in it.
// Then the room a ruby's alignment leaves before the piece and after it, which is its text's (`ruby::spread`), and how far the
// annotations over a base and under it have its emphasis marks from it (`ruby::settle`).
pub(crate) const TEXT_ROW_LEN: usize = 28;
pub(crate) const TEXT_ROW_WM: usize = 16;
pub(crate) const TEXT_ROW_SPREAD: usize = 21;
pub(crate) const TEXT_ROW_SPACES: usize = 22;
pub(crate) const TEXT_ROW_ROOM: usize = 24;
pub(crate) const TEXT_ROW_MARKS: usize = 26;
// …and the sides of a piece its line holds something on: content before it — no edge of an inline box is any, after which
// a space still starts the line — and anything after it, to where the line's content ends.
pub(crate) const BESIDE_BEFORE: u8 = 1;
pub(crate) const BESIDE_AFTER: u8 = 2;
// …one no justification widens: it hangs past that end where a wrap ends the line, or is the last thing on it.
pub(crate) const BESIDE_PLAIN: u8 = 4;
// …and with them, that the piece is on a first line a `::first-line` styles the font of, and its run as that has it
// (`Run::on_first_line`).
pub(crate) const ON_FIRST_LINE: u8 = 8;
// …and that it is no piece, but white space with no other text of its run on its line (`line_layout`'s `note_white!`): up to the
// newline that ends the line, where one does, and a collapsible run of it as wide as its one space.
pub(crate) const WHITE_ALONE: u8 = 16;
// …and that it is the box of a first line a `::first-line` styles, from where its content starts to where that ends and as tall
// as its font's content box: its run any of its block's.
pub(crate) const LINE_ITSELF: u8 = 32;
// …and that it is the room a line has, between the floats beside it, of a block whose lines are cut where they go past that
// (`Input::cuts_lines`) or are clamped: how far into it the line's content starts and ends for its characters, and 1 for its
// `justify` on the last line a clamped one shows (`CutLine`).
const LINE_ROOM: u8 = 64;
// …and that it is a box on such a line: an atomic inline, by its margin box, or an inline box, 1 for its `justify` — its run's.
const LINE_BOX: u8 = 128;
// A row that is no piece of text.
const NO_PIECE: u8 = WHITE_ALONE | LINE_ITSELF | LINE_ROOM | LINE_BOX;
// A line that may be cut: its block's record, which of the pass's pieces and of its rows of white space are on it, its boxes'
// rows (`LINE_BOX`), and that of its room (`LINE_ROOM`).
pub(crate) struct CutLine {
    pub(crate) record: usize,
    pub(crate) texts: std::ops::Range<usize>,
    pub(crate) whites: std::ops::Range<usize>,
    pub(crate) boxes: Vec<TextRow>,
    pub(crate) room: TextRow,
}
impl CutLine {
    pub(crate) fn is_clamped(&self) -> bool {
        self.room[7] != 0.0
    }
}
// What the lines of a pass leave: its inline fragments, and `Laid`'s `texts`, `whites`, `first_lines` and `cut_lines`.
#[derive(Default)]
struct LaidLines {
    frags: Vec<FragRow>,
    texts: Vec<TextRow>,
    whites: Vec<(usize, TextRow)>,
    first_lines: Vec<TextRow>,
    cut_lines: Vec<CutLine>,
}
// A rectangle `[x, y, w, h]` in the frame of text piece `r`, as the page's.
pub(crate) fn text_row_rect(r: &TextRow, rect: [f64; 4]) -> [f64; 4] {
    if r[TEXT_ROW_WM] == 0.0 {
        return rect;
    }
    Frame { origin: [r[17], r[18]], wm: r[TEXT_ROW_WM] as u8, size: [r[19], r[20]] }.to_page(rect)
}
// …where in it a font's content box `h` tall starts across the line, its glyphs' baseline `ascent` below its over edge: a
// `vertical-lr` line's figures are mirrored across its middle, as `text_row_matrix` draws them.
pub(crate) fn text_row_top(r: &TextRow, ascent: f64, h: f64) -> f64 {
    let top = r[5] - ascent;
    if r[TEXT_ROW_WM] as u8 == crate::writing_modes::WM_VERTICAL_LR { 2.0 * r[4] + r[9] - top - h } else { top }
}
// …and the matrix `[a, b, c, d, e, f]` that draws text piece `r`, laid out along its line in its frame, on the page: the
// identity for a horizontal one; a vertical one's TURNED a quarter clockwise, its glyphs' tops toward the line's
// over side — the right in `vertical-rl` and `vertical-lr` alike, which in `vertical-lr` is its block-END side, so its
// line's figures are mirrored across the line's middle as it is drawn (CSS Writing Modes 4 §6.4: "line-over" is the
// right in both vertical typographic modes) — and a `sideways-lr` one's a quarter anticlockwise, its tops to the left.
pub(crate) fn text_row_matrix(r: &TextRow) -> [f64; 6] {
    use crate::writing_modes::{WM_SIDEWAYS_LR, WM_VERTICAL_LR};
    let ([ox, oy], [lw, lh]) = ([r[17], r[18]], [r[19], r[20]]);
    match r[TEXT_ROW_WM] as u8 {
        0 => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        WM_VERTICAL_LR => [0.0, 1.0, -1.0, 0.0, ox + 2.0 * r[4] + r[9], oy],
        WM_SIDEWAYS_LR => [0.0, -1.0, 1.0, 0.0, ox, oy + lw],
        _ => [0.0, 1.0, -1.0, 0.0, ox + lh, oy],
    }
}
// …and a point of the page, `[x, y]`, as the frame of text piece `r` has it.
pub(crate) fn text_row_point(r: &TextRow, [x, y]: [f64; 2]) -> [f64; 2] {
    if r[TEXT_ROW_WM] == 0.0 {
        return [x, y];
    }
    let [lw, lh] = [r[19], r[20]];
    let [dx, dy] = [x - r[17], y - r[18]];
    match r[TEXT_ROW_WM] as u8 {
        crate::writing_modes::WM_VERTICAL_RL | crate::writing_modes::WM_SIDEWAYS_RL => [dy, lh - dx],
        crate::writing_modes::WM_SIDEWAYS_LR => [lw - dy, dx],
        _ => [dy, dx],
    }
}

// A line layout's text pieces in its box's frame — moved `dx` across and `dy` down — their runs numbered in the pass's
// stream from `rs`.
fn pieces_in(rows: &[TextRow], rs: usize, dx: f64, dy: f64) -> Vec<TextRow> {
    rows.iter()
        .map(|&r| {
            let mut r = r;
            r[0] += rs as f64;
            r[3] += dx;
            r[4] += dy;
            r[5] += dy;
            r
        })
        .collect()
}

// One line an inline box's content landed on: the leftmost extent it reached there (`min_x`, which starts past the
// box's own opening margin), the right edge of what it placed, and of what HANGS at the line's end (a collapsible
// space a break may still eat). `top` / `base` are the line's own, where it starts and how far its baseline is from
// there, stamped when it closes, which is what puts the fragment on the line's baseline.
#[derive(Clone)]
struct FragLine {
    line_no: usize,
    top: f64,
    min_x: f64,
    max_right: f64,
    hang_right: f64,
    hang_pending: bool,
    // …and which of the line's hangs `min_x` and `max_right` were reached after, 0 none (`hang_no`).
    past: [u32; 2],
    base: f64,
    // …and, on a line that reorders (bidi.rs `LineOrder`), the pieces the box's stretch of it lies in once it has, each a
    // fragment of its own: one for each run of one bidi level it holds, in logical order (`LineOrder::interval`).
    pieces: Vec<[f64; 2]>,
    // …and where its line's preserved white space hangs, if any does.
    hangs: Option<LineHang>,
}
// Where a line's preserved white space hangs: past the `[left, right]` its content reaches, and no more than there is of it.
#[derive(Clone, Copy)]
struct LineHang {
    past: [f64; 2],
    most: f64,
}
impl LineHang {
    // How much of what is on the line from `left` to `right` hangs (`FragRow`).
    fn of(&self, left: f64, right: f64) -> f64 {
        let most = self.most.min(right - left).max(0.0);
        let [before, after] = [(self.past[0] - left).clamp(0.0, most), (right - self.past[1]).clamp(0.0, most)];
        if after > 0.0 { after } else { -before }
    }
}
// …and the box itself as the line layout sees it: where it OPENED (`open_x` / `open_top` / `open_line`, which an
// EMPTY box's fragment is read off), and — where the line it opened on became a line — how far that line's baseline is
// from its start (`on_line`), which hangs it from the baseline like any fragment.
#[derive(Clone)]
struct Frag {
    idx: usize,
    ib: InlineBox,
    lines: Vec<FragLine>,
    open_x: f64,
    // (…past which of its line's hangs, 0 none: `hang_no`)
    open_past: u32,
    open_top: f64,
    open_line: usize,
    on_line: Option<f64>,
    // What it hangs from the line in, if anything (`Extent::hung`).
    hung: usize,
    // The run that opened it.
    run: usize,
    // The last line (as `line_no + 1`, 0 none) text of its OWN went down on, or a `<br>` in it ended — what decides the
    // strut of a box the quirk spares only for its own text (`InlineBox::quirky`), line by line.
    direct_line: usize,
    // …and, on a line that reorders, the items it holds of what the line noted for its reordering (`bidi::LineOrder`):
    // from the first it noted on the line, to past the last — `usize::MAX` while it is still open.
    segs: [usize; 2],
}
// One box still OPEN on the line layout's stack: its opening edge (margin + border + padding), whether that has gone
// down on a line yet — on the line the flow is on, for a box that takes its edges on every line (`InlineBox::clone`) — its
// `Frag`, its own `white-space` mode (`Run::ws_mode`), and such a box's closing edge.
#[derive(Clone)]
struct OpenBox {
    w: f64,
    placed: bool,
    frag: usize,
    ws: u8,
    cloned_end: Option<f64>,
}
// The edges the boxes that take theirs on every line (`cloned_end`) take of each, `[starts, ends]`: a closing one its border and
// padding, and not its margin, positive or negative, which counts on the line the box closes on alone (Chrome and Firefox).
fn cloned_edges(open: &[OpenBox]) -> [f64; 2] {
    open.iter().filter_map(|o| Some((o.w, o.cloned_end?))).fold([0.0; 2], |[starts, ends], (start, end)| [starts + start, ends + end])
}
// How wide the opening edges still to go down are.
fn unplaced(open: &[OpenBox]) -> f64 {
    open.iter().filter(|o| !o.placed).map(|o| o.w).sum()
}
// A soft hyphen's piece placed WITHOUT its hyphen: the hyphen's width, in the piece's own font, and the boxes that were
// open at the piece — the ones that hold the hyphen where a break shows it, though they may have closed since and
// others opened.
#[derive(Clone)]
struct PendingHyphen {
    w: f64,
    frags: Vec<usize>,
    // (…and where it is — the run, whose font a painter draws it in, and the end of the piece the soft hyphen ends.)
    run: usize,
    at: usize,
}
// The pass's inline table, and each record's inline fragments as its text block laid them out — [inline index,
// x, y, w, h] in the block's border-box frame until `place` moves them into the document's. Pass-local
// (installed by `layout_block`, like `IW_MEMO`) because a text block is measured from deep inside the recursion,
// which would otherwise carry the table through every call, and because only a block's LAST measure is its layout,
// exactly as with `boxes`.
struct FragPass {
    table: Vec<InlineBox>,
    rows: Vec<Vec<FragRow>>,
    // …and which record's rows hold each inline box's fragments (`usize::MAX`: none laid out yet).
    owner: Vec<usize>,
    // …and, while a PAINT asks for them, each record's TEXT PIECES as its lines placed them (`TextRow`), kept and moved
    // exactly as its fragments are. None for every other pass (rule 3): a line layout then records nothing.
    texts: Option<Vec<Vec<TextRow>>>,
}
// …and the pass's MATH TABLE, the programs the records, the inline table and the grids name by offset (`bounded`) —
// pass-local for the same reason.
pub(crate) const NO_MATH: u32 = u32::MAX;
// …a slot's offset, NaN where it names none.
pub(crate) fn math_ref(v: f64) -> u32 {
    if v.is_nan() { NO_MATH } else { v as u32 }
}
struct MathStore(Vec<f64>);
impl MathStore {
    fn install(table: &[f64]) -> Self {
        MathStore(MATH.with(|m| std::mem::replace(&mut *m.borrow_mut(), table.to_vec())))
    }
}
impl Drop for MathStore {
    fn drop(&mut self) {
        MATH.with(|m| *m.borrow_mut() = std::mem::take(&mut self.0));
    }
}
thread_local! {
    static MATH: std::cell::RefCell<Vec<f64>> = const { std::cell::RefCell::new(Vec::new()) };
    static FRAG_PASS: std::cell::RefCell<Option<FragPass>> = const { std::cell::RefCell::new(None) };
    // How many percentage heights (and vertical relative offsets, bases and gaps, and widths a ratio makes of a height) have
    // met an INDEFINITE basis so far: a running count, so a measure can tell whether its own subtree read one.
    static INDEF_PCT_H_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
struct FragStore(Option<FragPass>);
impl FragStore {
    fn install(table: &[InlineBox], records: usize, texts: bool) -> Self {
        FragStore(FRAG_PASS.with(|m| {
            m.borrow_mut().replace(FragPass {
                table: table.to_vec(),
                rows: vec![Vec::new(); records],
                owner: vec![usize::MAX; table.len()],
                texts: texts.then(|| vec![Vec::new(); records]),
            })
        }))
    }
    // What the pass laid out, in record order, once `place` has put every fragment and text piece in the document's
    // frame.
    fn take() -> LaidLines {
        FRAG_PASS.with(|m| {
            let mut pass = m.borrow_mut();
            let Some(p) = pass.as_mut() else { return Default::default() };
            let pieces = p.texts.iter().flatten().map(Vec::len).sum();
            let mut out = LaidLines { frags: p.rows.iter_mut().flat_map(std::mem::take).collect(), texts: Vec::with_capacity(pieces), ..LaidLines::default() };
            for (record, rows) in p.texts.iter_mut().flatten().enumerate() {
                let mut from = [out.texts.len(), out.whites.len()];
                let mut on_line = Vec::new();
                for row in std::mem::take(rows) {
                    match row[10] as u8 {
                        is if is & LINE_ITSELF != 0 => out.first_lines.push(row),
                        is if is & WHITE_ALONE != 0 => out.whites.push((out.texts.len(), row)),
                        is if is & LINE_BOX != 0 => on_line.push(row),
                        is if is & LINE_ROOM != 0 => {
                            let to = [out.texts.len(), out.whites.len()];
                            out.cut_lines.push(CutLine { record, texts: from[0]..to[0], whites: from[1]..to[1], boxes: std::mem::take(&mut on_line), room: row });
                            from = to;
                        }
                        _ => out.texts.push(row),
                    }
                }
            }
            out
        })
    }
}
impl Drop for FragStore {
    fn drop(&mut self) {
        FRAG_PASS.with(|m| *m.borrow_mut() = self.0.take());
    }
}
// An inline box's entry — the default where no pass installed a table (a unit test's bare `line_layout`).
fn inline_box(idx: usize) -> InlineBox {
    FRAG_PASS.with(|m| m.borrow().as_ref().and_then(|p| p.table.get(idx).copied())).unwrap_or(InlineBox {
        ml: 0.0, right: 0.0, mr: 0.0, top: 0.0, bottom: 0.0, own_h: 0.0, own_asc: 0.0, own_first: None, strut_asc: 0.0, strut_lh: 0.0, quirky: false, line_mode: 0,
        rel_x: 0.0, rel_y: 0.0, bt: 0.0, br: 0.0, bb: 0.0, bl: 0.0,
        f_ml: 0.0, f_left: 0.0, f_right: 0.0, f_mr: 0.0, f_top: 0.0, f_bottom: 0.0,
        left: 0.0, math: [NO_MATH; 6],
        rel_xf: 0.0, rel_yf: 0.0, rel_yi: 0.0, rel_math: [NO_MATH; 2], unicode_bidi: crate::bidi::BIDI_NORMAL, rtl: false, clone: false,
    })
}
// …and only its `unicode-bidi` and whether its direction is rtl (`bidi::needed`, which asks it of every box of a block).
fn inline_bidi(idx: usize) -> (u8, bool) {
    FRAG_PASS.with(|m| m.borrow().as_ref().and_then(|p| p.table.get(idx).map(|b| (b.unicode_bidi, b.rtl)))).unwrap_or((crate::bidi::BIDI_NORMAL, false))
}
// …and whether it takes its edges on every line (`text_intrinsic`).
fn inline_clones(idx: usize) -> bool {
    FRAG_PASS.with(|m| m.borrow().as_ref().and_then(|p| p.table.get(idx).map(|b| b.clone))).unwrap_or(false)
}
fn store_frags(i: usize, rows: Vec<FragRow>) {
    FRAG_PASS.with(|m| {
        if let Some(p) = m.borrow_mut().as_mut() {
            if i < p.rows.len() {
                for r in &rows {
                    if let Some(o) = p.owner.get_mut(r[0] as usize) {
                        *o = i;
                    }
                }
                p.rows[i] = rows;
            }
        }
    });
}
// The PADDING box of an inline box as a containing block (CSS 2.1 §10.1): from its FIRST fragment's top-left to
// its LAST one's bottom-right — not their union — less its borders (an rtl one's from the first's top-right to the
// last's bottom-left); the first fragment of its entry `first` and the last
// of `last`, which are two where it is broken around a block-level box, each of the anonymous block its piece is on.
// Asked by `place_out_of_flow` for out-of-flow box `c`, after `place` has moved the fragments of a record that is an
// ancestor of `c` or before it into the document's frame; a later one, the anonymous block of a last piece after a
// box `c` is in, is still at its place in the block holding both, which is.
fn inline_padding_box(first: usize, last: usize, c: usize, inputs: &[Cell<Input>], boxes: &[Box]) -> Option<(f64, f64, f64, f64)> {
    FRAG_PASS.with(|m| {
        let pass = m.borrow();
        let p = pass.as_ref()?;
        let frag = |k: usize, end: bool| -> Option<FragRow> {
            let owner = *p.owner.get(k)?;
            let mut own = p.rows.get(owner)?.iter().filter(|r| r[0] as usize == k);
            let mut r = if end { *own.last()? } else { *own.next()? };
            if owner > c {
                let o = inputs[owner].get();
                let holder = &boxes[o.parent as usize];
                r[1] += holder.x + boxes[owner].x + o.rel_x;
                r[2] += holder.y + boxes[owner].y + o.rel_y;
            }
            Some(r)
        };
        let (first, last, ib) = (frag(first, false)?, frag(last, true)?, p.table.get(first)?);
        // (…an rtl one's from its first fragment's top-RIGHT to its last one's bottom-LEFT: its fragments run from the right)
        let (l, r) = if ib.rtl { (last[1], first[1] + first[3]) } else { (first[1], last[1] + last[3]) };
        Some((l + ib.bl, first[2] + ib.bt, (r - l - ib.bl - ib.br).max(0.0), (last[2] + last[4] - first[2] - ib.bt - ib.bb).max(0.0)))
    })
}
// …and moved with the box that holds them: by `place` into the document's frame, by a table cell's
// `vertical-align` shift, which moves a cell's CONTENT and not its box.
fn shift_frags(i: usize, dx: f64, dy: f64) {
    FRAG_PASS.with(|m| {
        let mut pass = m.borrow_mut();
        let Some(p) = pass.as_mut() else { return };
        if let Some(rows) = p.rows.get_mut(i) {
            for r in rows.iter_mut() {
                r[1] += dx;
                r[2] += dy;
            }
        }
        if let Some(rows) = p.texts.as_mut().and_then(|t| t.get_mut(i)) {
            for r in rows.iter_mut() {
                r[3] += dx;
                r[4] += dy;
                r[5] += dy;
            }
        }
    });
}
// …or put on the page with the box that holds them, from the frame it lays them out in: moved, or — a vertical writing
// mode's — each fragment turned into the page's, and each text piece told the frame it is in (`TEXT_ROW_LEN`).
fn place_frags(i: usize, own: Frame) {
    if !own.turns() {
        return shift_frags(i, own.origin[0], own.origin[1]);
    }
    FRAG_PASS.with(|m| {
        let mut pass = m.borrow_mut();
        let Some(p) = pass.as_mut() else { return };
        if let Some(rows) = p.rows.get_mut(i) {
            for r in rows.iter_mut() {
                [r[1], r[2], r[3], r[4]] = own.to_page([r[1], r[2], r[3], r[4]]);
                if own.wm == crate::writing_modes::WM_SIDEWAYS_LR {
                    r[5] = -r[5]; // (…whose lines run up the page)
                }
            }
        }
        if let Some(rows) = p.texts.as_mut().and_then(|t| t.get_mut(i)) {
            for r in rows.iter_mut() {
                r[TEXT_ROW_WM..TEXT_ROW_SPREAD].copy_from_slice(&[f64::from(own.wm), own.origin[0], own.origin[1], own.size[0], own.size[1]]);
            }
        }
    });
}
// Whether this pass records TEXT PIECES — asked once per line layout, never per piece.
fn records_texts() -> bool {
    FRAG_PASS.with(|m| m.borrow().as_ref().is_some_and(|p| p.texts.is_some()))
}
fn store_texts(i: usize, rows: Vec<TextRow>) {
    FRAG_PASS.with(|m| {
        if let Some(slot) = m.borrow_mut().as_mut().and_then(|p| p.texts.as_mut()).and_then(|t| t.get_mut(i)) {
            *slot = rows;
        }
    });
}

// The line `line` of record `i` the last its clamped block shows.
fn clamp_after(i: usize, line: usize) {
    FRAG_PASS.with(|m| {
        if let Some(rows) = m.borrow_mut().as_mut().and_then(|p| p.texts.as_mut()).and_then(|t| t.get_mut(i)) {
            rows.iter_mut().filter(|r| r[10] as u8 & LINE_ROOM != 0).nth(line).into_iter().for_each(|r| r[7] = 1.0);
        }
    });
}

// The texts of record `i` on a first line a `::first-line` styles.
fn put_on_first_line(i: usize) {
    FRAG_PASS.with(|m| {
        if let Some(rows) = m.borrow_mut().as_mut().and_then(|p| p.texts.as_mut()).and_then(|t| t.get_mut(i)) {
            rows.iter_mut().for_each(|r| r[10] = f64::from(r[10] as u8 | ON_FIRST_LINE));
        }
    });
}

// The emphasis marks of the texts of record `i` moved `away` from them, over and under (`TEXT_ROW_MARKS`).
fn move_marks(i: usize, away: [f64; 2]) {
    FRAG_PASS.with(|m| {
        if let Some(rows) = m.borrow_mut().as_mut().and_then(|p| p.texts.as_mut()).and_then(|t| t.get_mut(i)) {
            rows.iter_mut().for_each(|r| r[TEXT_ROW_MARKS..].copy_from_slice(&away));
        }
    });
}

// The text a control SHOWS (walk.rs `control_text`) laid out as lines in its content box, which its size never reads: a
// textarea's from the top of the box, as a block's lines are, and any other control's on the chrome's baseline — its
// line centred in the content box, as the control's inner editor is (`control_baseline` 1). Its text pieces and the
// rectangle its lines cover are the box's, as a text block's are: what of them overflows is the control's scrollable
// overflow (geometry.rs `extent`).
#[allow(clippy::too_many_arguments)]
fn control_lines(i: usize, n: &Input, w: f64, chrome: Option<f64>, runs: &[Run], run_texts: &[RunText], boxes: &mut [Box], failed: &Cell<bool>) {
    let (rs, re) = (n.run_start.max(0) as usize, (n.run_start + n.run_count).max(0) as usize);
    let content_w = (n.content_w(w) - n.beside).max(0.0);
    let indent = (bounded(n.indent_px + n.indent_frac * content_w, n.indent_math, content_w), n.indent_hanging, n.indent_each_line, n.indent_spent);
    let style = LineStyle { ws_mode: n.ws_mode, align: n.text_align, rtl: n.from_right(), unicode_bidi: n.unicode_bidi, indent, pct_h: f64::NAN, over_is_end: n.over_is_end(), first: &[], first_rubies: &[], marker: n.marker_line, ignores_strut: n.ignores_strut, cuts: n.cuts_lines };
    let Some(mut ll) = line_layout(&runs[rs..re], &run_texts[rs..re], n.strut_lh, n.strut_asc, content_w, &mut Vec::new(), &[], 0.0, content_w, 0.0, style) else {
        failed.set(true);
        return;
    };
    if n.keeps_line != KEEPS_NO_LINE {
        ll.add_line(n);
    }
    let top = match (n.control_baseline, chrome, ll.first) {
        (1, Some(baseline), Some((line_top, base))) => baseline - line_top - base,
        _ => n.bt + n.pt,
    };
    // (…that room past the text's end, however far that is)
    let [before, after] = if n.from_right() { [n.beside, 0.0] } else { [0.0, n.beside] };
    let left = n.bl + n.pl + before;
    store_texts(i, pieces_in(&ll.texts, rs, left, top));
    if n.text_overflows {
        boxes[i].line_rect = ll.reach.map(|[l, r]| [left + l - before, top, left + r + after, top + ll.height]);
    }
}

// Lay out `inputs` (the pass's records, parent-indexed, the root at index 0) starting from the root's
// border-box origin + width the caller fixes (from the viewport / initial containing block). Returns a
// box per node in input order. Block flow: each block fills its containing block's content width (auto)
// or takes its declared width; in-flow block children stack vertically at the content origin; auto
// height is the children's stacked height (plus this box's own vertical edges).
// A NaN origin is a pass root the layout places ITSELF — the document's body against the initial containing block
// `root_cb_w` wide, from its right edge where that is where the block starts (`root_from_right`: an rtl or a vertical-rl
// principal writing mode) — where anything else is handed its origin. Nothing of it is kept, for a later pass or within
// this one.
#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_block(inputs: &[Input], runs: &[Run], run_texts: &[RunText], grids: &[f64], inlines: &[InlineBox], maths: &[f64], root_x: f64, root_y: f64, root_cb_w: f64, root_cb_h: f64, icb_wm: u8, root_from_right: bool) -> Outcome {
    layout_block_in_place(&mut inputs.to_vec(), runs, run_texts, grids, inlines, maths, root_x, root_y, root_cb_w, root_cb_h, icb_wm, root_from_right, None, false)
}
// …laying the records out IN PLACE: a parent resolves its children's percentages against the box it lays them out in
// and writes the resolved record back, so the records are the pass's to change — every one is written afresh for the
// next (`walk_ops::layout_build` assembles them), and a copy into cells first was a second copy of the page's records every pass.
#[allow(clippy::too_many_arguments)]
// …and with the chunks the pass placed, where each root is, and the measures kept of them (`MeasureCache`); `texts` asks
// for the TEXT PIECES as well (`TextRow`), which every pass of the walk's does (walk_ops.rs `lay_out`) and a measure it
// keeps holds.
pub(crate) fn layout_block_in_place(inputs: &mut [Input], runs: &[Run], run_texts: &[RunText], grids: &[f64], inlines: &[InlineBox], maths: &[f64], root_x: f64, root_y: f64, root_cb_w: f64, root_cb_h: f64, icb_wm: u8, root_from_right: bool, kept: Option<(&mut MeasureCache, Vec<Option<ChunkRoot>>, bool)>, texts: bool) -> Outcome {
    let _measure_guard = kept.map(|(cache, roots, check)| MeasureCacheGuard::install(cache, roots, check, inputs.len()));
    if inputs.is_empty() {
        return Outcome::LaidOut(Laid { boxes: Vec::new(), frags: Vec::new(), texts: Vec::new(), whites: Vec::new(), first_lines: Vec::new(), cut_lines: Vec::new(), tracks: Vec::new(), columns: LaidColumns::default() });
    }
    // Precompute each node's in-flow child boxes (input indices), in document order. A text block has no
    // child records (its text is in `texts`); a block-container's children are block-level boxes.
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); inputs.len()];
    for (i, n) in inputs.iter().enumerate() {
        if n.parent >= 0 {
            let p = n.parent as usize;
            if p < inputs.len()
                && matches!(
                    n.display,
                    DISPLAY_BLOCK
                        | DISPLAY_TEXT_BLOCK
                        | DISPLAY_FLEX
                        | DISPLAY_TABLE
                        | DISPLAY_TABLE_ROW_GROUP
                        | DISPLAY_TABLE_ROW
                        | DISPLAY_TABLE_COLUMN
                        | DISPLAY_GRID
                        | DISPLAY_RUBY
                )
            {
                children[p].push(i);
            }
        }
    }
    let mut boxes: Vec<Box> = inputs.iter().map(Box::of).collect();
    // Two phases: MEASURE lays the subtree out relative to each node's own border-box origin (so
    // collapse-through margins can propagate UP through returns without knowing final positions), then
    // PLACE walks once top-down adding absolute offsets. `failed` is set when a box meets a construct the
    // measure declines (a bad font handle, say) — the whole pass is then declined (`Outcome::Unsupported`).
    // Bound to a name, never `let _`: the guard has to LIVE to the end of the pass — dropped at the semicolon
    // it would clear the memo again immediately, silently, with nothing measuring the loss.
    let _math_guard = MathStore::install(maths);
    let _iw_guard = IwMemo::install(inputs.len());
    let _grid_guard = GridMemo::install();
    let _track_guard = TrackStore::install();
    let _column_guard = ColumnStore::install();
    let _frag_guard = FragStore::install(inlines, inputs.len(), texts);
    let _icb_guard = IcbGuard::install([root_cb_w, root_cb_h]);
    // Each record in a CELL: a parent resolves its children's percentages against the box it lays them out in
    // (`Input::with_percent_sizes`) and writes the resolved copy back before they are measured.
    let inputs: &[Cell<Input>] = Cell::from_mut(inputs).as_slice_of_cells();
    let failed = std::cell::Cell::new(false);
    // The root is laid out in the initial containing block's frame — the PRINCIPAL writing mode's (CSS Writing Modes 4 §8),
    // `icb_wm` — whose inline size is the viewport's height where that mode is vertical, and sized as any block-level box
    // is in the room it is handed: a root in the principal writing mode fills its inline size. A root ORTHOGONAL to it (a
    // vertical `html` around a horizontal body) fills it too, along the initial containing block's inline axis — its block
    // size, as wide as the viewport (Chrome: the html 1024, a horizontal body in it 1008) — and takes its inline size from
    // its content (`orthogonal_inline_size`).
    let [root_cb_w, root_cb_h] = if crate::writing_modes::is_vertical(icb_wm) { [root_cb_h, root_cb_w] } else { [root_cb_w, root_cb_h] };
    let icb = Frame { origin: [0.0; 2], wm: icb_wm, size: [root_cb_w, root_cb_h] };
    if inputs[0].get().fits_content == ROOT_POSITIONED {
        place_out_of_flow(0, 0, icb, inputs, runs, run_texts, grids, &children, &mut boxes, &failed);
    } else {
        resolve_keyword_bounds(0, root_cb_w, inputs, runs, run_texts, grids, &children, &failed);
        let root = inputs[0].get();
        if root.looked_past != PAST_NONE && !crate::writing_modes::is_vertical(root.wm) {
            inputs[0].set(Input { past_h: root.past_within(root_cb_h), ..root });
        }
        let (ml, mr) = (Input::m(root.ml), Input::m(root.mr));
        let root_w = if root.orthogonal {
            used_width(&root, (root_cb_w - ml - mr).max(0.0))
        } else if root.fits_content != 0 && root.width.is_nan() {
            // (…a float's auto width, or its intrinsic keyword's, shrunk to fit)
            let Some(w) = content_sized_width(0, root_cb_w - ml - mr, inputs, runs, run_texts, grids, &children) else {
                return Outcome::Unsupported;
            };
            used_width(&root, w)
        } else {
            block_child_width(0, root_cb_w, inputs, runs, run_texts, grids, &children, &failed)
        };
        let root_margins = measure(0, root_w, f64::NAN, inputs, runs, run_texts, grids, &children, &mut boxes, &failed, &mut FloatCtx::new(), 0.0, 0.0);
        if failed.get() {
            return Outcome::Unsupported;
        }
        // …a root placed by the pass itself (a NaN origin): at its leading margin — an `auto` pair splitting
        // what its width leaves of the initial containing block — and at its top margin collapsed with its first child's; a
        // float at the side it floats to, its margins its own.
        let w = boxes[0].w;
        (boxes[0].x, boxes[0].y) = if !root_x.is_nan() {
            (root_x, root_y)
        } else if root.fits_content != 0 {
            (if root.fits_content == ROOT_FLOAT_RIGHT { root_cb_w - mr - w } else { ml }, Input::m(root.mt))
        } else {
            let (lm, tm) = if root_from_right { (mr, ml) } else { (ml, mr) };
            let (left_auto, right_auto) = (root.auto_margins & 1 != 0, root.auto_margins & 2 != 0);
            let (lead_auto, trail_auto) = if root_from_right { (right_auto, left_auto) } else { (left_auto, right_auto) };
            // (…an `auto` pair splits the room only on the root's INLINE axis: on its block axis, a vertical root's, it is 0)
            let lead = if !lead_auto && !trail_auto {
                lm
            } else if root.orthogonal {
                if lead_auto { 0.0 } else { lm }
            } else {
                auto_margin_split(lead_auto, trail_auto, lm, tm, root_cb_w, w).0
            };
            (if root_from_right { root_cb_w - w - lead } else { lead }, root_margins.top_only.value())
        };
        place(0, icb, inputs, runs, run_texts, grids, &children, &mut boxes, &failed);
    }
    if failed.get() {
        return Outcome::Unsupported; // an out-of-flow box sized in `place` met a construct the measure declines
    }
    let columns = place_columns(inputs, &children, &mut boxes);
    // …and the basis each box's percentages resolved against, the pass root's being the one it was handed, and the edges
    // they resolved to (each record holds the copy its parent resolved last, on that same basis).
    // (…the edges the page's sides, from the frames they are of: its padding and borders its own, its margins the one it is
    // laid out in, writing_modes.rs)
    use crate::writing_modes::physical_sides;
    for (b, n) in boxes.iter_mut().zip(inputs) {
        let n = n.get();
        let outer = if n.parent < 0 { icb_wm } else { inputs[n.parent as usize].get().wm };
        b.cb_w = if n.basis_w.is_nan() { None } else { Some(n.basis_w) };
        b.edges = (!matches!(n.display, DISPLAY_TABLE_ROW | DISPLAY_TABLE_ROW_GROUP | DISPLAY_TABLE_COLUMN)).then(|| {
            let ([pt, pr, pb, pl], [bt, br, bb, bl]) = (physical_sides(n.wm, [n.pt, n.pr, n.pb, n.pl]), physical_sides(n.wm, [n.bt, n.br, n.bb, n.bl]));
            let [mt, mr, mb, ml] = physical_sides(outer, [n.mt, n.mr, n.mb, n.ml].map(Input::m));
            [pt, pr, pb, pl, bt, br, bb, bl, mt, mr, mb, ml]
        });
        b.used_margins = b.used_margins.map(|m| physical_sides(outer, m));
        // (…and the axes it clips the page's, where the walk read them off a vertical box's logical view)
        if crate::writing_modes::is_vertical(n.wm) {
            b.clip = b.clip & !(CLIP_X | CLIP_Y) | if b.clip & CLIP_X != 0 { CLIP_Y } else { 0 } | if b.clip & CLIP_Y != 0 { CLIP_X } else { 0 };
        }
        b.legend = n.out_of_flow == OOF_LEGEND;
        b.out_of_flow = if b.legend { 0 } else { n.out_of_flow };
        if b.out_of_flow != 0 {
            b.cb = n.cb_index;
            b.cb_inline = if n.cb_index == CB_INLINE { n.cb_rect[0] as i32 } else { -1 };
            b.static_axes = if is_auto(n.inset_top) && is_auto(n.inset_bottom) { STATIC_BLOCK } else { 0 }
                | if is_auto(n.inset_left) && is_auto(n.inset_right) { STATIC_INLINE } else { 0 };
        }
    }
    boxes[0].cb_w = Some(root_cb_w);
    // The inline boxes' fragments, each laid out by the text block its runs belong to and placed with it. A box no
    // text block answered for is left out: every tabled box belongs to a committed stream, so an absent one is a
    // bug to see, not a box to guess at.
    let LaidLines { frags, texts, whites, first_lines, cut_lines } = FragStore::take();
    MEASURE_PASS.with(|m| m.borrow_mut().as_mut().map(|p| p.cache.pass_pieces = frags.len() + texts.len() + whites.len()));
    Outcome::LaidOut(Laid { boxes, frags, texts, whites, first_lines, cut_lines, tracks: TrackStore::take(), columns })
}

// Measure text in a run's font (px), at a pen standing `from` px from the BLOCK's content edge. Only a TAB
// reads the pen, and it reads it because its advance is the gap to the next stop rather than a width of its
// own (`Run::tab_px`). None on a bad font handle.
fn measure_at(run: &Run, text: &[u16], from: f64) -> Option<f64> {
    crate::font::with_font(run.font, |fm| fm.measure_run(text, run.size, run.ls, run.ws, from, run.tab_px, run.tab_min))
}
// How wide a run's space is. (`line_layout` asks it once a run, and where its first line ends.)
fn space_width(run: &Run) -> Option<f64> {
    crate::font::probing(|| measure_word(run, &[0x20]))
}
// …and the same for text that CANNOT hold a tab, which needs no pen. The tokenizer splits on white space and
// a tab is white space, so every WORD is tab-free by construction; a literal space is one character that is
// not a tab. Two names rather than one `from` argument every caller has to reason about: measuring at the
// wrong pen is silent (a tab simply lands on a different stop), and a word site has no cheap pen to pass —
// `band_l` scans the floats, per word of every line.
fn measure_word(run: &Run, word: &[u16]) -> Option<f64> {
    measure_at(run, word, 0.0)
}

// How tall a line that reaches `[above, below]` its baseline comes to with what of `runs`, from the character `at` of the first on,
// may be in the `room` left on it — or taller, their spaces and their boxes' edges left out: None for a font there is none of.
fn height_with((runs, texts, at): (&[Run], &[RunText], usize), mut room: f64, [mut above, mut below]: [f64; 2]) -> Option<f64> {
    let mut hung = 0.0f64;
    'line: for (k, (run, text)) in runs.iter().zip(texts).enumerate() {
        let mut grow = || {
            if run.line_mode == 0 {
                above = above.max(run.asc);
                below = below.max(run.line_height - run.asc);
            } else {
                hung = hung.max(run.line_height);
            }
        };
        match run.kind {
            RUN_BR => break,
            RUN_ATOMIC => {
                room -= run.metric;
                if overflows(0.0, room) {
                    break;
                }
                grow();
            }
            RUN_TEXT => {
                let rest = text.as_deref().map_or(&[][..], |text| &text[if k == 0 { at } else { 0 }..]);
                for word in rest.split(|&u| is_ws_u16(u)).filter(|word| !word.is_empty()) {
                    room -= measure_word(run, word)?;
                    if overflows(0.0, room) {
                        break 'line;
                    }
                    // (…a text in several faces as tall as any of them)
                    if run.other_faces.is_some() {
                        return Some(f64::INFINITY);
                    }
                    grow();
                }
            }
            _ => {}
        }
    }
    Some(hung.max(above + below))
}

// The direction of the bidi paragraph starting at character `at` of run `ri` (UAX #9 P2–P3): right-to-left where its
// first strong character is R or AL, left-to-right where it is L — the characters an isolate holds skipped, whether an
// isolating inline box's (`Run::isolated`) or one its text opens itself, an atomic inline a neutral — up to the forced
// break that ends it: a `<br>`, or a newline its run's `white-space` keeps. None where it has none.
fn paragraph_rtl(runs: &[Run], run_texts: &[RunText], ri: usize, at: usize) -> Option<bool> {
    use unicode_bidi::BidiClass::{FSI, L, LRI, PDI, R, RLI, AL};
    let mut depth = 0usize;
    for (k, run) in runs.iter().enumerate().skip(ri) {
        match run.kind {
            RUN_BR => return None,
            RUN_TEXT if !run.isolated => {
                let Some(text) = &run_texts[k] else { continue };
                let from = if k == ri { at.min(text.len()) } else { 0 };
                let keeps_newlines = matches!(run.ws_mode, 2..=5);
                for c in char::decode_utf16(text[from..].iter().copied()).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)) {
                    if c == '\n' && keeps_newlines {
                        return None;
                    }
                    match crate::bidi::bidi_class(c) {
                        LRI | RLI | FSI => depth += 1,
                        PDI => depth = depth.saturating_sub(1),
                        L if depth == 0 => return Some(false),
                        R | AL if depth == 0 => return Some(true),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn is_ws_u16(u: u16) -> bool {
    matches!(u, 0x20 | 0x09 | 0x0A | 0x0D | 0x0C)
}

// How far something placed on a line reaches above and below its baseline: the line's own, or, where it is in an inline box
// hung from an edge of the line box (`hung`, one past the box's index among the line layout's `Frag`s; 0 in none), that
// box's.
#[derive(Clone, Copy)]
struct Extent {
    hung: usize,
    asc: f64,
    desc: f64,
}
const NO_EXTENT: Extent = Extent { hung: 0, asc: f64::NEG_INFINITY, desc: f64::NEG_INFINITY };
// Those of the boxes hung from a line, in the order something in each first went down on it — and by the box, where among
// them its own is, or was on a line before.
#[derive(Clone, Default)]
struct Hanging {
    extents: Vec<Extent>,
    at: Vec<usize>,
}
impl Hanging {
    fn of(&self, hung: usize) -> Option<&Extent> {
        self.extents.get(*self.at.get(hung)?).filter(|h| h.hung == hung)
    }
    fn grow(&mut self, extent: Extent) {
        let hung = extent.hung;
        if self.of(hung).is_none() {
            self.at.resize(self.at.len().max(hung + 1), 0);
            self.at[hung] = self.extents.len();
            self.extents.push(extent);
        }
        let h = &mut self.extents[self.at[hung]];
        (h.asc, h.desc) = (h.asc.max(extent.asc), h.desc.max(extent.desc));
    }
}

// A collapsed space waiting for the next word. Its `sep` is the question every reader below is really
// asking — IS THIS A WORD SEPARATOR — and not one to ask of the WIDTH, which conflates two different
// things: a zero-advance pending space is normally the break OPPORTUNITY a
// `pre` run (or a `nowrap` run's collapsed leading space) leaves behind, and no separator; but a REAL space
// whose advance cancels to zero (`word-spacing: -9.6px` on a 9.6px space) is one: a collapsible space that was
// PLACED is a gap and ends the line in a space, whatever it measured. A width test would drop every gap on such a
// line (its atomic at 19.2 against Chrome's 25.27), break the line in two where Chrome has one, and keep a
// preserved run alive past the space that ends it.
//
// A STRUCT, not a tuple, for the reason `LineStyle` below gives: `breaks` and `sep`
// are adjacent `bool`s read through positional wildcards at a dozen sites, and transposing them compiles
// clean while quietly rejustifying every page.
#[derive(Clone, Copy)]
struct PendingSpace {
    w: f64,
    extent: Extent,
    // Whether a soft wrap may fall here — the QUEUING run's to say, not the consuming one's: a non-wrapping
    // run's trailing space is no break opportunity, so
    // `aaa <span style="white-space:normal">bbbbbbbb</span>` in a `nowrap` block does not break before the
    // span however the span itself wraps.
    breaks: bool,
    // Whether it is a word separator at all, as against a zero-width break opportunity.
    sep: bool,
    // Already ON the line: its advance and its gap went down where an edge was placed after it (a closing or an
    // opening edge put down after the space that was placed where it met it), and what still waits
    // is only what the space IS for the next word — its break opportunity, its metrics, and that a line
    // ending in it starts the next run's white space collapsed. `w` is 0 once placed.
    placed: bool,
    // …and whether a justified line widens it: its run's.
    justify: Justify,
}

// What the BLOCK decides about its lines — everything the runs do not carry themselves. They travel as one
// value because they would otherwise be a row of interchangeable scalars at a 13-argument call: two `bool`s,
// transposed, compile clean.
#[derive(Clone, Copy)]
struct LineStyle<'a> {
    // The BLOCK's own `white-space`, which is the only thing it still decides: whether the line may break at
    // all. A non-wrapping RUN forbids breaks inside itself; the opportunity BEFORE it is the block's to give.
    ws_mode: u8,
    align:   LineAlign,
    rtl:     bool,
    // (…its `unicode-bidi`: `Input::unicode_bidi`)
    unicode_bidi: u8,
    indent:  (f64, bool, bool, bool), // `text-indent`: px, hanging, each-line, first-line-spent (Input::indent_px)
    // The block's content height where definite (NaN where not): what a relative inline box's — or an out-of-flow
    // marker's — vertical percentage offset resolves against.
    pct_h:   f64,
    // Whether the line's OVER side is its block-END one (`Input::over_is_end`): the line is laid out from its over side down,
    // as every line is, and what it leaves — its baseline, the boxes on it — is counted from its other side.
    over_is_end: bool,
    // What a `::first-line` makes of the first line (`Input::first_line`): empty where none styles it.
    first:   &'a [f64],
    // (…its rubies there, each by its run)
    first_rubies: &'a [(usize, Run)],
    // …and the least it reaches over and under its baseline: `Input::marker_line`.
    marker:  [f64; 2],
    // (…which the strut is no part of: `Input::ignores_strut`)
    ignores_strut: bool,
    // Whether the painter is told of each line (`CutLine`).
    cuts:    bool,
}

// Greedy line layout for a text block's run/marker STREAM (`runs` / `run_texts` parallel, this block's slice). TEXT
// runs tokenize into words (maximal non-`[ \t\n\r\f]+` — NBSP is NOT a break), each measured in its own font; a
// collapsible space (the first ws at a boundary, that run's `space_w`) is the break opportunity. OPEN/CLOSE are an
// inline element's horizontal edges: OPEN reserves its opening edge (its `InlineBox`'s margin and border + padding,
// resolved in this block) in the fit test and flushes onto the first line content lands on; CLOSE adds the box's
// closing halves (from its `InlineBox`) on the current line. BR forces a line break. A line's box is
// max(ascent)+max(descent) over the STRUT (`strut_lh` / `strut_asc`) and the runs on it (each run's descent =
// line_height - asc), §10.8 — so a taller-metric run grows the box even under a fixed line-height; an empty line (a
// lone/leading `<br>`) is the bare strut (asc + desc == strut_lh). Returns a `LineLayout`: the content height (Σ line
// heights), the first / last line's (top, baseline from there), and where every atomic, out-of-flow marker, inline float, inline
// fragment and text piece landed. None when a construct isn't modelled — a `\r` / `\f` in preserved white space, an
// unknown run kind or `white-space` code, a bad font handle — so the caller declines the pass.
//
// FLOATS (§9.5): when `floats` is non-empty the block's lines route around them. Each line's usable width
// is the band at its flow position `top + total` (owner frame; `cl`/`cr` are the block's content edges
// there), queried at `strut_lh` tall (the block's own line-height) — or as tall as the line came to, where the band
// is narrower beside all of it (`TakenTall`); an empty line whose first word won't fit the band DROPS to where it does, below
// a float or further down a shape (line_fit_y). When
// `floats` is empty the width is `content_w` exactly, so the no-float path does no band arithmetic at all.
// A FLOAT in the stream itself (RUN_FLOAT, its box already measured in `inline_floats`, in stream order) is
// placed into `floats` where the flow reaches it, so every band asked for after it sees it.
#[allow(clippy::too_many_arguments)]
fn line_layout(
    runs: &[Run],
    run_texts: &[RunText],
    strut_lh: f64,
    strut_asc: f64,
    content_w: f64,
    floats: &mut Vec<FloatItem>,
    inline_floats: &[FloatBox],
    cl: f64,
    cr: f64,
    top: f64,
    style: LineStyle,
) -> Option<LineLayout> {
    // How tall the lines from the first on are taken to be, where that is not the strut.
    let mut tall: Vec<TakenTall> = Vec::new();
    let before = floats.len();
    let (mut opened, mut kept) = (0, None);
    loop {
        match lay_lines(runs, run_texts, strut_lh, strut_asc, content_w, floats, inline_floats, cl, cr, top, style, &tall, opened, &mut kept)? {
            Lines::Laid(laid) => return Some(*laid),
            Lines::Again(line) => {
                floats.truncate(kept.as_ref().map_or(before, |kept| kept.floats));
                tall.resize(line.no, TakenTall::guessed(if style.ignores_strut { 0.0 } else { strut_lh }));
                tall.push(line.taken);
                opened = line.opened;
            }
        }
    }
}
// What laying the lines out comes to: a line that is not as tall as it was taken to be, and beside other floats for that, is laid
// out again, taken to be so tall, and what comes after it with it.
enum Lines {
    Laid(std::boxed::Box<LineLayout>),
    Again(LineAgain),
}
// …that line: which it is, how tall it is, and the run the line before it closed in, which it is laid out again from.
struct LineAgain {
    no: usize,
    taken: TakenTall,
    opened: usize,
}
// How tall a line is taken to be beside the floats: the strut at first, then as tall as it came to. Where that left its tall
// content to the next line it is as tall as what is left (Chrome) — if the wider band that has does not bring the content back:
// then it is as tall as that makes it, and no taller than it was (`before`), whatever is left on it (Chrome and Firefox).
#[derive(Clone, Copy)]
struct TakenTall {
    // Whether it is as yet the strut, or what the line has come to since: as nothing laid out says otherwise.
    guessed: bool,
    h: f64,
    before: Option<f64>,
    settled: bool,
    // How far below the line before it starts, having had no room higher up; and how much was on it as it came to `h`.
    down: f64,
    held: f64,
}
impl TakenTall {
    fn of(h: f64) -> TakenTall {
        TakenTall { guessed: false, h, before: None, settled: false, down: 0.0, held: f64::INFINITY }
    }
    fn guessed(h: f64) -> TakenTall {
        TakenTall { guessed: true, ..TakenTall::of(h) }
    }
    // …next, the line having come to `h`: None where it stands as it is.
    fn next(self, h: f64, strut: f64) -> Option<TakenTall> {
        let next = TakenTall { guessed: false, before: None, settled: false, ..self };
        match self.before {
            Some(before) if h > self.h => Some(TakenTall { h: h.min(before), settled: true, ..next }),
            Some(_) if h < self.h => Some(TakenTall { h, ..self }),
            None if h > self.h => Some(TakenTall { h, ..next }),
            None if h < self.h && self.h > strut && !self.settled => Some(TakenTall { h, before: Some(self.h), ..next }),
            _ => None,
        }
    }
}
// All that `lay_lines` has come to as it goes on to run `run`, with `floats` floats placed: each part is explained where it
// declares it.
struct KeptLines<'a> {
    run: usize,
    floats: usize,
    line_rtl: bool,
    indent_now: f64,
    taken_tall: TakenTall,
    cloned: [f64; 2],
    line_lead: f64,
    broken_wide: bool,
    line_segs: Vec<crate::bidi::Placed>,
    line_x: f64,
    hang: f64,
    hang_at: f64,
    hang_no: u32,
    hang_segs: usize,
    hang_pre: f64,
    wide_hang: bool,
    hang_gap: Option<usize>,
    pre_gap: Option<usize>,
    total: f64,
    dropped: f64,
    lines: Vec<CountedLine>,
    line_no: usize,
    line_asc: f64,
    line_desc: f64,
    line_outer_min: f64,
    line_hung: Hanging,
    hung: usize,
    line_placed: bool,
    line_has_content: bool,
    line_has_wbr: bool,
    next_float: usize,
    line_floats: usize,
    floats_before: usize,
    frags: Vec<Frag>,
    open: Vec<OpenBox>,
    line_frags: Vec<usize>,
    line_empties: Vec<usize>,
    line_hangs: Vec<usize>,
    line_gaps: LineGaps,
    line_pieces: Vec<LinePiece>,
    last_piece: Option<(usize, bool)>,
    texts: Vec<TextRow>,
    pending_space: Option<PendingSpace>,
    space_segs: usize,
    after: After,
    boundary_depth: usize,
    unit_fits: bool,
    last_oof: usize,
    shy_pending: Option<PendingHyphen>,
    first_line: Option<(f64, f64)>,
    last_line: Option<(f64, f64)>,
    reach: [f64; 2],
    line_atomics: Vec<LineAtomic>,
    atomics: Vec<PlacedAtomic>,
    line_oofs: Vec<(usize, f64, f64, f64, u8, usize, bool)>,
    under_line: Vec<(usize, f64, f64)>,
    oofs: Vec<(usize, f64, f64, f64, bool)>,
    over_line: Vec<usize>,
    pending_oofs: Vec<PendingMarker>,
    placed_floats: Vec<(usize, f64, f64)>,
    on_first: Vec<usize>,
    after_space: Vec<(usize, f64)>,
    floats_under_line: Vec<(usize, &'a FloatBox)>,
    forced_break: Option<(usize, u8)>,
}
// Lays the lines out from what is `kept` on, keeping what it comes to at run `keep`.
#[allow(clippy::too_many_arguments)]
fn lay_lines<'a>(
    runs: &[Run],
    run_texts: &[RunText],
    strut_lh: f64,
    strut_asc: f64,
    content_w: f64,
    floats: &mut Vec<FloatItem>,
    inline_floats: &'a [FloatBox],
    cl: f64,
    cr: f64,
    top: f64,
    style: LineStyle,
    tall: &[TakenTall],
    keep: usize,
    kept: &mut Option<KeptLines<'a>>,
) -> Option<Lines> {
    let LineStyle {ws_mode, align, rtl, unicode_bidi, indent, pct_h, over_is_end, first, first_rubies, marker, ignores_strut, cuts} = style;
    let plaintext = crate::bidi::is_plaintext(unicode_bidi);
    // The direction of the bidi paragraph the line is in: the block's — or, where its paragraphs find their own
    // (`plaintext`), the first strong character's of each, left-to-right where it has none (UAX #9 P3, whatever the
    // block's `direction`: Chrome and Firefox), set again at every forced break (`break_line!`). Its lines start, align
    // and indent from that side, and an out-of-flow marker on one takes its static position there — the box laid out
    // in the containing block's direction from that pen, so an rtl block's box ENDS at an ltr paragraph's (Firefox;
    // Chrome starts it there); a Cell for the reason `indent_now` is one.
    let paragraph_dir = |ri: usize, at: usize| if plaintext { paragraph_rtl(runs, run_texts, ri, at).unwrap_or(false) } else { rtl };
    let line_rtl = std::cell::Cell::new(paragraph_dir(0, 0));
    // The bidi levels of the stream (bidi.rs `Levels`), where its lines need reordering — none where every level is 0 and
    // the lines are in visual order as they are placed, which is every block of a page with no right-to-left text in
    // it (`bidi::needed`). Each line is then broken in LOGICAL order, as ever, and put in visual order as it closes.
    let bidi = crate::bidi::needed(runs, run_texts, rtl, unicode_bidi, &inline_bidi).then(|| crate::bidi::Levels::new(runs, run_texts, rtl, unicode_bidi, &inline_bidi));
    // …what the current line placed, at its level, in the order it placed it — its text's stretches, its atomics, its
    // inline boxes' edges — which its close reorders (`bidi::LineOrder`). Nothing is noted where the lines do not reorder.
    let mut line_segs: Vec<crate::bidi::Placed> = Vec::new();
    // (A Cell for the same reason `indent_now` is one: the band closures read the context the float arm writes.)
    let floats = std::cell::RefCell::new(floats);
    // The three orthogonal `white-space` behaviours (see Input::ws_mode), as ONE closed table rather than
    // three predicates spelling out their own code lists. `no_wrap` is what the soft-wrap gates below ask,
    // and it is what a space writes into its own break OPPORTUNITY, because the opportunity belongs to
    // the run that queued the space, not to whatever meets it. `preserve` keeps every space as a real advance
    // rather than collapsing runs of whitespace to one break-opportunity; `break_nl` makes a literal newline
    // force a break in a COLLAPSING run (the preserving branch breaks on its own newlines regardless, so 2 / 3
    // / 5 never ask it — it is `pre-line`'s question).
    // …asked of the RUN that the behaviour is about, because an inline may declare its own `white-space`
    // (`Run::ws_mode`), and every run in the stream carries its owner's — the `<br>` and edge runs included.
    //
    // A table, and an `Option`, for the same reason `text_intrinsic`'s `modes` is one: the walk's white-space
    // codes are the only producer of these, and the day they grow one this has to REFUSE rather than guess — an
    // inequality (`m >= 2`) would hand a new code `pre-line`'s newline rule without anyone re-reading it.
    // `break-spaces` (5) is 3's triple exactly, and the rest of it `spaces_break`; the pair that has to move together is this
    // table and `text_intrinsic`'s.
    let ws_modes = |m: u8| match m {
        0 => Some((false, false, false)),   // normal      — collapse, wrap
        1 => Some((true, false, false)),    // nowrap      — collapse, never wrap
        2 => Some((true, true, true)),      // pre         — preserve, never wrap, newline breaks
        3 => Some((false, true, true)),     // pre-wrap    — preserve, wrap, newline breaks
        4 => Some((false, false, true)),    // pre-line    — collapse, wrap, newline breaks
        5 => Some((false, true, true)),     // break-spaces— as pre-wrap, but its spaces wrap and take room (`spaces_break`)
        _ => None,
    };
    // The block's own mode decides whether the LINE may break at all; a non-wrapping RUN forbids breaks inside
    // itself, but the opportunity before it is the block's to give.
    let outer_wraps = !ws_modes(ws_mode)?.0;
    // What each line grows from, as its ascent and its descent: none that says how far apart the two are where it is not the strut.
    let least = if ignores_strut { [f64::NEG_INFINITY; 2] } else { [strut_asc, strut_lh - strut_asc] };
    // …and how tall it is taken to be before anything is on it.
    let guess = (least[0] + least[1]).max(0.0);
    // `text-indent` NARROWS the line from its start edge (the left edge moves in ltr, the right one in rtl)
    // rather than moving a cursor inside it, so an indented empty line is still empty. `indent_first` is true
    // for the FIRST line, and set again after a forced break under `each-line` (`next_line_indent`); the indent
    // applies when it DISAGREES with `hanging`, which is what makes `hanging` indent every line BUT the first.
    let (indent_px, indent_hanging, indent_each_line, indent_spent) = indent;
    // A Cell because the band closures below read it while the line loop writes it (one owner thread, no
    // borrow to keep): `indent_now` is what THIS line gives up, 0 on every line that takes no indent. The seed
    // is "this is the first line" — unless this block's first line is not the BLOCK's first, where the flag
    // starts false and a `hanging` indent is the one that applies.
    let indent_first = !indent_spent;
    let indent_now = std::cell::Cell::new(if indent_first != indent_hanging { indent_px } else { 0.0 });
    // How tall the line the flow is on is taken to be beside the floats.
    let taken_tall = std::cell::Cell::new(tall.first().copied().unwrap_or(TakenTall::guessed(guess)));
    let line_tall = || taken_tall.get().h;
    // The usable width of the line whose top is at `top + t` — the float band there, or the full content
    // width when there are no floats (kept exact, not `cr - cl`, so the no-float path never drifts) — less
    // whatever the indent takes off this line.
    let raw_band_w = |t: f64| -> f64 {
        if floats.borrow().is_empty() {
            content_w
        } else {
            let (bl, br) = line_band(&floats.borrow(), top + t, line_tall(), cl, cr);
            br - bl
        }
    };
    // …and where that band starts, from the content edge (0 with no floats). The indent moves the START edge,
    // which in rtl is the RIGHT one: the origin is the band's left either way, so in rtl the narrowing shows up
    // only in the width — which `close_line`'s `free` already carries into the alignment shift — and adding it
    // to the origin too would move the line twice.
    let raw_band_l = |t: f64| -> f64 {
        if floats.borrow().is_empty() {
            0.0
        } else {
            line_left(&floats.borrow(), top + t, line_tall(), cl, cr, line_rtl.get()) - cl
        }
    };
    // …less, for what is to go on it, the closing edges each open box that takes its edges on every line puts at the line's end
    // (`InlineBox::clone`), and beside those the opening edges it starts the next with: `[starts, ends]`, 0 with none.
    let cloned = std::cell::Cell::new([0.0f64; 2]);
    let line_w = |t: f64| raw_band_w(t) - indent_now.get();
    // …for the line being filled. (No closure: each word asks, most of them on a page with no float, and a closure asked in as
    // many places is a call the compiler doesn't inline.)
    macro_rules! band_w {
        ($t:expr) => {
            (if floats.borrow().is_empty() { content_w - indent_now.get() } else { line_w($t) }) - cloned.get()[1]
        };
    }
    // A left float placed beside the content already on the line moves that content past it (§9.5: the line box is
    // shortened, and its content starts after the float) — `line_lead`, how far. What the line places is read in
    // the frame the line STARTED in, the band's left edge before those floats, and the close moves all of it by the
    // lead at once, as it moves it by the alignment: what the line holds stays where it was put, relative to itself.
    let line_lead = std::cell::Cell::new(0.0f64);
    // (…a macro, as `band_w!` is)
    macro_rules! band_l {
        ($t:expr) => {
            (if floats.borrow().is_empty() { 0.0 } else { raw_band_l($t) }) - line_lead.get() + if line_rtl.get() { 0.0 } else { indent_now.get() }
        };
    }
    // A line has closed: the next one takes the indent only under `each-line`, and only after a FORCED break.
    let next_line_indent = |forced: bool| {
        let takes = if indent_each_line && forced { !indent_hanging } else { indent_hanging };
        indent_now.set(if takes { indent_px } else { 0.0 });
    };
    // The start edge of the block's content, where a block box in it starts.
    let start_edge = if rtl { content_w } else { 0.0 };
    let mut line_x = 0.0f64;
    // The trailing white space on `line_x` since the last content — a collapsed space placed ahead of the word
    // that may then wrap away from it, or preserved spaces — which HANGS at a soft wrap: the line ends before it
    // for alignment.
    let mut hang = 0.0f64;
    // …and where on the line it began, which what stands after it closes up to where the line ends (`closed_up`).
    let mut hang_at = 0.0f64;
    // …which hang it is, and how many items the line had before it: what tells what stands after it, a negative margin having
    // taken the pen back over it (`hang_segs` where the line's items are kept).
    let (mut hang_no, mut hang_segs) = (0u32, 0usize);
    // …and the same for PRESERVED trailing spaces, kept in a counter of their own. The two are MUTUALLY
    // EXCLUSIVE — every placement zeroes the other — and only a line that WRAPPED hangs the preserved ones
    // (`close_line!`).
    let mut hang_pre = 0.0f64;
    // (…whether the last of that is ideographic spaces)
    let mut wide_hang = false;
    // …and WHICH of this line's gaps the collapsible hang began at, for the justify cut: the gaps from there on
    // hang, the ones before are between words. By ORDER, not by coordinate: an edge after the hang (a closing
    // margin) moves the pen without ending it, and a negative one moves it back past a real gap, so no
    // coordinate says where the hang began.
    let mut hang_gap: Option<usize> = None;
    // …and which the preserved one (`hang_pre`) did.
    let mut pre_gap: Option<usize> = None;
    let mut total = 0.0f64;
    // How far the line being filled has gone down below floats it has no room beside (`drop_below_floats!`).
    let mut dropped = 0.0f64;
    // …and each line box, from the content top — a line only where something made one (`on_line`) — kept only where a
    // line-clamp container counts them or columns break between them.
    let counts_lines = line_clamping() || on_strip();
    let mut lines: Vec<CountedLine> = Vec::new();
    // How many lines have CLOSED. A marker waiting on an opening edge recorded the cursor it stood at; that
    // cursor still means something only while its line is still open — a wrap since then starts it over.
    let mut line_no = 0usize;
    // …and the run the flow is in, and the one it was in as the last of them closed.
    let (mut at_run, mut opened) = (0usize, 0usize);
    // The runs and their texts as the line the flow is on has them: on a first line a `::first-line` styles, in its fonts and
    // its case (`on_first_line`).
    let (mut styled, styled_texts) = on_first_line(runs, run_texts, first);
    for &(at, ruby) in first_rubies {
        styled[at] = ruby;
    }
    let styles_line = |no: usize| no == 0 && !styled.is_empty();
    let (mut now, mut now_texts): (&[Run], &[RunText]) = if styled.is_empty() { (runs, run_texts) } else { (&styled, &styled_texts) };
    // The current line's box, seeded to the strut and grown by each placed run's ascent / descent.
    let first_strut = if let [lh, asc, ..] = *first { [asc, lh - asc] } else { [strut_asc, strut_lh - strut_asc] };
    let [mut line_asc, mut line_desc] = if ignores_strut { least } else { first_strut };
    (line_asc, line_desc) = (line_asc.max(marker[0]), line_desc.max(marker[1]));
    // What a LINE-RELATIVE atomic (`vertical-align: top` / `bottom`) asks of the line: not an ascent or a
    // descent — it hangs from an edge the line does not have yet — but a HEIGHT the line must reach.
    let mut line_outer_min = 0.0f64;
    // …and what an inline BOX so hung (`Extent::hung`) holds on the line: the extent of its content about its baseline, a
    // height the line must reach too (CSS 2.1 §10.8.1, the aligned subtree) — and the box the flow is in, one inside
    // another hung from the edge it names itself.
    let mut line_hung = Hanging::default();
    let mut hung = 0usize;
    macro_rules! grow {
        ($extent:expr) => {{
            let extent: Extent = $extent;
            if extent.hung == 0 {
                line_asc = line_asc.max(extent.asc);
                line_desc = line_desc.max(extent.desc);
            } else {
                line_hung.grow(extent);
            }
        }};
    }
    // Two questions about the line, kept apart: whether the line EXISTS (anything at all went down on it, an
    // inline's opening or closing edge included) and whether it holds something a break may leave BEHIND. An
    // edge answers only the first — it is not content, so a line holding nothing but one is no line a
    // break-before test may end: `<span style="padding-left:6px"></span><b inline-block>` on a 6px line keeps
    // the atomic beside the edge and overflows, where asking the one flag broke before it.
    // Every break-before test, and whether a unit may DROP below the floats, asks `line_has_content`;
    // everything else — the line's close, its alignment, where the pen stands on an edge-only line, a leading
    // space's collapse — asks `line_placed`.
    // …and a `<wbr>` that wraps is something a break may leave behind too, on a line that is still at its start (Chrome and
    // Firefox: `<wbr>aaa` in 6px is two lines).
    let mut line_placed = false;
    let mut line_has_content = false;
    let mut line_has_wbr = false;
    // The line comes to be as tall as `h`, and its band as narrow as beside all of that: with room for what is on it, it goes on from
    // there, as it would be laid out again to — `line_lead` moving what it holds, but tabs, which stop where they stood, and where no
    // float of its own has gone by the band it had.
    let (mut next_float, mut line_floats) = (0usize, 0usize);
    // (…and how many floats there were before those with something ahead of them on the line)
    let mut floats_before = floats.borrow().len();
    let tabbed = std::cell::OnceCell::new();
    let taller = |h: f64, t: f64, on_it: f64| {
        let taken = taken_tall.get();
        let has_tab = || run_texts.iter().flatten().any(|text| text.contains(&0x09));
        if h <= taken.h || !taken.guessed || *tabbed.get_or_init(has_tab) {
            return;
        }
        let before = raw_band_l(t);
        taken_tall.set(TakenTall { h, ..taken });
        if overflows(on_it, line_w(t) - cloned.get()[1]) {
            taken_tall.set(taken);
        } else {
            line_lead.set(line_lead.get() + raw_band_l(t) - before);
        }
    };
    macro_rules! taller {
        ($h:expr) => {
            if line_placed && line_floats == next_float && !floats.borrow().is_empty() {
                taller($h, total, line_x - hang - hang_pre);
            }
        };
    }
    // …which does not stand where something taller has room beside the line's first pixel, though none beside all of it: a line is
    // broken there first, and then beside as much as that comes to, whatever is left on it (Chrome and Firefox).
    let broken_wide = std::cell::Cell::new(false);
    let refused = |from: (&[Run], &[RunText], usize), pen: f64, t: f64, line: [f64; 2]| -> Option<()> {
        let taken = taken_tall.get();
        if !taken.guessed || broken_wide.get() || floats.borrow().is_empty() {
            return Some(());
        }
        taken_tall.set(TakenTall { h: 0.0, ..taken });
        let room = line_w(t) - cloned.get()[1] - pen;
        taken_tall.set(taken);
        // (…nor is it another line where it has as much room beside all of that)
        let h = height_with(from, room, line)?;
        let band = |h: f64| line_band(&floats.borrow(), top + t, h, cl, cr);
        broken_wide.set(h > line[0] + line[1] && band(h) != band(taken.h));
        Some(())
    };
    // Whether what ends at `$end` is past the line's `$band`, it and what comes after it from `$at` on in the run at hand.
    macro_rules! no_room {
        ($end:expr, $band:expr, $ri:expr, $at:expr) => {{
            let over = overflows($end, $band);
            if over {
                refused((&now[$ri..], &now_texts[$ri..], $at), line_x, total, [line_asc, line_desc])?;
            }
            over
        }};
    }
    macro_rules! may_end {
        () => {
            line_has_content || line_has_wbr
        };
    }
    // The INLINE BOXES this stream opens, laid out as FRAGMENTS — one piece per line box the inline spans (CSS 2
    // §9.4.2): every box in open order, and the boxes this line holds pieces of (`line_frags`), left empty
    // (`line_empties`) or has a hanging space in (`line_hangs`), for the close to shift and settle.
    let mut frags: Vec<Frag> = Vec::new();
    // (…an edge of the inline box `$fi`, its opening one or its closing one, whichever physical side that is: its margin, or
    // its border and padding, each where it is non-zero)
    macro_rules! note_edge {
        ($at:expr, $to:expr, $fi:expr, $opening:expr, $margin:expr) => {{
            let (at, to): (f64, f64) = ($at, $to);
            if bidi.is_some() && to != at {
                let (frag, opening, margin): (usize, bool, bool) = ($fi, $opening, $margin);
                let left = opening != frags[frag].ib.rtl;
                let kind = crate::bidi::Kind::Edge { frag, opening, left, margin };
                line_segs.push(crate::bidi::Placed { at, to, level: 0, kind, before: 0, after: 0 });
            }
        }};
    }
    // …and the ones still OPEN, innermost last, each with its opening edge and whether that has gone down yet —
    // the unplaced ones' sum is reserved in the fit test until the first content flushes it onto the line.
    let mut open: Vec<OpenBox> = Vec::new();
    let mut line_frags: Vec<usize> = Vec::new();
    let mut line_empties: Vec<usize> = Vec::new();
    let mut line_hangs: Vec<usize> = Vec::new();
    // One placement held by box `$f`: a fresh line record where the box has none on
    // this line yet, which starts there — past `$inset`, the box's own opening margin — and the right edge of what it
    // placed last or of what HANGS (a collapsible space a break may still eat). The box is as long as the pen has gone
    // from where it opened, whatever a negative margin in it hangs out either way (Chrome and Firefox).
    macro_rules! note {
        ($f:expr, $from:expr, $to:expr, $hangs:expr, $inset:expr) => {{
            let fi: usize = $f;
            let (from, to): (f64, f64) = ($from + $inset, $to);
            let past = if hang > 0.0 && (!$hangs || from > hang_at + HANG_CUT_EPS) { hang_no } else { 0 };
            let f = &mut frags[fi];
            if f.lines.last().map_or(true, |l| l.line_no != line_no) {
                f.lines.push(FragLine {
                    line_no,
                    top: total,
                    min_x: from,
                    max_right: f64::NEG_INFINITY,
                    hang_right: f64::NEG_INFINITY,
                    hang_pending: false,
                    past: [past, 0],
                    base: 0.0,
                    pieces: Vec::new(),
                    hangs: None,
                });
                line_frags.push(fi);
            }
            let l = f.lines.last_mut().expect("a line record was just made");
            if $hangs {
                if !l.hang_pending {
                    l.hang_pending = true;
                    line_hangs.push(fi);
                }
                l.hang_right = to;
            } else {
                l.max_right = to;
                l.past[1] = past;
                if !l.hang_pending {
                    l.hang_right = f64::NEG_INFINITY;
                }
            }
        }};
    }
    // …and a placement every OPEN box holds.
    macro_rules! note_open {
        ($from:expr, $to:expr, $hangs:expr) => {{
            if !open.is_empty() {
                let (from, to): (f64, f64) = ($from, $to);
                for a in 0..open.len() {
                    note!(open[a].frag, from, to, $hangs, 0.0);
                }
            }
        }};
    }
    // Where each JUSTIFICATION gap sits on the current line — the origin of every space the line placed (a
    // preserved run contributes one per character, as Chrome widens a double space twice). A wrapped line shares
    // its free space out over the gaps BEFORE its content ends, and everything on the line moves by the gaps that
    // precede it. Only boxes are written back, so only their offsets are settled here; the glyphs between them
    // are the painter's business.
    let mut line_gaps = LineGaps::new(align.justifies());
    // The TEXT PIECES on the current line, where the pass asks for them (`TextRow`), settled at close against the line's
    // alignment and baseline, and the pieces every closed line settled. Nothing is recorded otherwise.
    let recording = records_texts();
    let mut line_pieces: Vec<LinePiece> = Vec::new();
    // …and the run of the last of them, and whether that is white space alone (`note_white!`): recorded or not, as what goes
    // down on a line that reorders is up to it.
    let mut last_piece: Option<(usize, bool)> = None;
    let mut texts: Vec<TextRow> = Vec::new();
    // A piece of text that DRAWS went down at `$at`, `$w` wide: text `$start..$end` of run `$ri` (empty for a soft
    // hyphen's hyphen), inside the inline box `$inner` — whose `position: relative` offset moves its glyphs. That offset
    // is the whole CHAIN's — every relative inline around the run — where a fragment takes only its own. On a line that
    // reorders, a piece is as many pieces as it has stretches of one bidi level, each measured where it starts (a hyphen
    // at the level of the soft hyphen it shows for).
    macro_rules! note_text {
        ($ri:expr, $start:expr, $end:expr, $at:expr, $w:expr, $inner:expr) => {{
            let (ri, start, end, at, w): (usize, usize, usize, f64, f64) = ($ri, $start, $end, $at, $w);
            let inner: Option<usize> = $inner;
            if let Some(fi) = inner {
                frags[fi].direct_line = line_no + 1;
            }
            let (rx, ry) = inner.map_or((0.0, 0.0), |fi| (frags[fi].ib.rel_x, frags[fi].ib.rel_y));
            // (…a hyphen after every gap the line has)
            let gaps = if start == end { [line_gaps.len(); 2] } else { line_gaps.piece };
            // (…the white space before it is beside it)
            let last = last_piece.replace((ri, false));
            let after = line_pieces.last().filter(|p| recording && p.run == ri).map_or(at, |p| if p.white { p.x } else { p.x + p.w });
            if last == Some((ri, true)) {
                line_pieces.pop();
            }
            match &bidi {
                None => {
                    if recording {
                        line_pieces.push(LinePiece { run: ri, start, end, x: at, after, w, rel: [rx, ry], levels: [0; 3], item: 0, follows: line_has_content, hung, gaps, white: false });
                    }
                }
                Some(levels) => {
                    let stretches = if start == end { vec![(start, end, levels.of(ri, start.saturating_sub(1)))] } else { levels.stretches(ri, start, end) };
                    let mut x = at;
                    for (k, &(s, e, level)) in stretches.iter().enumerate() {
                        let sw = if k + 1 == stretches.len() { at + w - x } else { measure_at(&now[ri], &now_texts[ri].as_deref()?[s..e], x)? };
                        let (before, after) = levels.around(ri, s, e.max(s + 1));
                        if recording {
                            line_pieces.push(LinePiece { run: ri, start: s, end: e, x, after: x, w: sw, rel: [rx, ry], levels: [level, before, after], item: line_segs.len(), follows: line_has_content || k > 0, hung, gaps, white: false });
                        }
                        line_segs.push(crate::bidi::Placed { at: x, to: x + sw, level, kind: crate::bidi::Kind::Text, before, after });
                        x += sw;
                    }
                }
            }
        }};
    }
    // White space `$start..$end` of run `$ri` is on the line, from `$at` to `$to` — a newline of no width among it: a row of its
    // own (`WHITE_ALONE`) while nothing else of the run is on the line, and an item of a line that reorders.
    macro_rules! note_white {
        ($ri:expr, $start:expr, $end:expr, $at:expr, $to:expr) => {{
            let (ri, start, end, at, to): (usize, usize, usize, f64, f64) = ($ri, $start, $end, $at, $to);
            if last_piece != Some((ri, false)) {
                let goes_on = last_piece.replace((ri, true)) == Some((ri, true));
                if bidi.is_some() {
                    match line_segs.last_mut().filter(|_| goes_on) {
                        Some(last) => last.to = to,
                        None => line_segs.push(crate::bidi::Placed { at, to, level: 0, kind: crate::bidi::Kind::Space, before: 0, after: 0 }),
                    }
                }
                if recording {
                    match line_pieces.last_mut().filter(|_| goes_on) {
                        Some(last) => (last.end, last.w) = (end, to - last.x),
                        None => {
                            let rel = open.last().map_or([0.0; 2], |o| [frags[o.frag].ib.rel_x, frags[o.frag].ib.rel_y]);
                            line_pieces.push(LinePiece { run: ri, start, end, x: at, after: at, w: to - at, rel, levels: [0; 3], item: line_segs.len().saturating_sub(1), follows: line_has_content, hung, gaps: [0, usize::MAX], white: true });
                        }
                    }
                }
            }
        }};
    }
    // …the newline at `$at`, which gives each box around it a fragment there too (Chrome and Firefox).
    macro_rules! note_newline {
        ($ri:expr, $at:expr) => {{
            let (at, pen) = ($at, band_l!(total) + line_x);
            note_open!(pen, pen, false);
            note_white!($ri, at, at, pen, pen);
        }};
    }
    // Move the pen past a placement `$w` wide, and say where it began and ended — the end read as the pen's new
    // `band_l + line_x`, the very sum every justification gap is read as, never as `at + $w`: the two differ in the
    // last bit, and a piece ending exactly where the next gap begins then counted that gap as one BEFORE its end
    // and moved by a whole extra share of the spread (46.4 where Chrome says 28).
    macro_rules! advance {
        ($w:expr) => {{
            let at = band_l!(total) + line_x;
            line_x += $w;
            (at, band_l!(total) + line_x)
        }};
    }
    // Settle the boxes' hanging spaces: content after a hanging space keeps it on the line (`false`); a line that
    // closes eats it (`true`).
    macro_rules! drop_hangs {
        ($eaten:expr) => {{
            for fi in line_hangs.drain(..) {
                if let Some(l) = frags[fi].lines.last_mut() {
                    if $eaten {
                        l.hang_right = f64::NEG_INFINITY;
                    }
                    l.hang_pending = false;
                }
            }
        }};
    }
    // …and the floats that did not fit beside what their line holds, which go down under it once it closes (§9.5.1
    // rules 5 and 6), by record index and box — every float after one of them too, as none may be placed higher.
    let mut floats_under_line: Vec<(usize, &FloatBox)> = Vec::new();
    // What follows the word ending run `$ri`, or the atomic it is, with no break opportunity between (`glued_width`) — past
    // the space `gap` a run that does not wrap ends in: what has to fit beside it, the line being taken up to `$used` with it.
    macro_rules! glued {
        ($ri:expr, $after:expr, $gap:expr, $used:expr) => { glued!($ri, $after, $gap, $used, false) };
        ($ri:expr, $after:expr, $gap:expr, $used:expr, $emergency:expr) => {{
            // (…a float among it placed as the flow will place it, on floats of its own: RUN_FLOAT)
            let mut waiting = inline_floats.get(next_float..).filter(|_| floats_under_line.is_empty()).unwrap_or_default().iter();
            let mut beside: Option<Vec<FloatItem>> = None;
            let mut narrows = |on: f64| {
                let Some(f) = waiting.next() else { return 0.0 };
                let items = beside.get_or_insert_with(|| floats.borrow().clone());
                let band = |items: &[FloatItem]| line_band(items, top + total, line_tall(), cl, cr);
                if exceeds(units_up($used + on) + outer_units(f.w, f.ml, f.mr), band_w!(total)) {
                    waiting = [].iter();
                    return 0.0;
                }
                let (l, r) = band(items);
                place_float(items, f, top + total, cl, cr);
                let (left, right) = band(items);
                (r - l) - (right - left)
            };
            let wraps_at = |d: usize| -> Option<bool> { Some(if d == 0 { outer_wraps } else { !ws_modes(open[d - 1].ws)?.0 }) };
            glued_width(&now[$ri + 1..], &now_texts[$ri + 1..], &ws_modes, content_w, pct_h, Glue { wraps_at: &wraps_at, depth: open.len(), after: $after, gap: $gap, emergency: $emergency, reorders: bidi.is_some(), narrows: &mut narrows })?
        }};
    }
    // (…asked again of a fresh line, which a float among it may go beside where the last had no room for it)
    macro_rules! float_waits {
        () => {
            next_float < inline_floats.len()
        };
    }
    let mut pending_space: Option<PendingSpace> = None;
    // …and how many of a reordering line's items were down before it.
    let mut space_segs = 0usize;
    // Where the line ends before a collapsed space pending on it, and that space's advance, `$none` with none: it hangs, and
    // takes room only once content follows it (`Glue::gap`).
    macro_rules! before_space {
        ($none:expr) => {
            match pending_space {
                Some(p) if p.placed => (line_x - hang, hang),
                Some(p) if p.sep => (line_x, p.w),
                _ => (line_x, $none),
            }
        };
    }
    // (…an isolating box's isolate initiator or PDI, by the box's OPEN or CLOSE run: nothing on the line, but a neutral
    // character at the level it resolved to — never above the level around the box, so it ends every run of a higher
    // level there and what the box holds reorders apart from what is beside it. Past a collapsible space still pending,
    // which comes before it in the text: inside the box that closes, outside the one that opens.)
    macro_rules! note_isolate {
        ($ri:expr) => {{
            if let Some(level) = bidi.as_ref().and_then(|b| b.of_isolate($ri)) {
                let at = band_l!(total) + line_x + pending_space.filter(|p| !p.placed).map_or(0.0, |p| p.w);
                line_segs.push(crate::bidi::Placed { at, to: at, level, kind: crate::bidi::Kind::Isolate, before: level, after: level });
            }
        }};
    }
    // An inline box OPENING where the flow stands — past a collapsed space still pending, which counts as placed
    // where the flow met it, and past the opening edges still to go down of the boxes around it: that is where an EMPTY
    // one sits.
    macro_rules! frag_here {
        ($idx:expr, $run:expr) => {{
            let idx: usize = $idx;
            Frag {
                idx,
                ib: inline_box(idx).resolved(content_w, pct_h).oriented(bidi.is_some()),
                lines: Vec::new(),
                open_x: band_l!(total) + line_x + pending_space.map_or(0.0, |p| p.w) + unplaced(&open),
                open_past: if hang > 0.0 { hang_no } else { 0 },
                open_top: total,
                open_line: line_no,
                on_line: None,
                hung,
                run: $run,
                direct_line: 0,
                segs: [line_segs.len(), usize::MAX],
            }
        }};
    }
    // What the line ends in where the last run did — a text, an atomic, a `<wbr>`, or nothing the next may break the line at —
    // reset at a line break and at white space, whose own opportunity is `pending_space`'s. Carried across runs because
    // that is where it matters: `abcdefghij<b>日本語</b>klmnopqrst` is three, and the walk merges only same-font ones.
    let mut after = After::Nothing;
    // Whether a soft wrap may fall at an atomic's side is up to the NEAREST COMMON ANCESTOR of the atomic and what
    // stands beside it — its `white-space` (CSS Text 3 §5.1: "the white-space property on the nearest common ancestor
    // of the two characters controls breaking"), not the atomic's own nor the block's alone. `boundary_depth` is how
    // deep in the open boxes that ancestor is: the depth of the last content, and no deeper than any box closed since
    // (0, the block itself). Firefox agrees for `<span style="white-space:normal">text</span><img>` in a `nowrap` block
    // (no break), where Chrome asks the text's mode and breaks.
    let mut boundary_depth = 0usize;
    macro_rules! boundary_wraps {
        () => {{
            let d = boundary_depth.min(open.len());
            if d == 0 { outer_wraps } else { !ws_modes(open[d - 1].ws)?.0 }
        }};
    }
    // …and whether what follows the space pending, to the next opportunity, was asked for and fits, with nothing placed since:
    // a row of empty boxes, or of spaces that do not wrap, asks once.
    let mut unit_fits = false;
    // …and the last out-of-flow box's run.
    let mut last_oof = 0usize;
    // …and a SOFT hyphen's piece placed without its hyphen, which is an opportunity too (`After`) and
    // whose hyphen still shows where the line breaks at it (`take_break!`). Carried across runs like the
    // rest — `aa&shy;<b>bb</b>` breaks after `aa-` — and cleared wherever a later break opportunity supersedes it:
    // at a space, a word, an atomic, a `<wbr>`, a line's close.
    let mut shy_pending: Option<PendingHyphen> = None;
    // Close the current line and start a fresh one. `soft_break!` is the geometry alone (a mid-word wrap, a
    // between-words wrap, a break before an atomic — where no pending space or after-atomic break carries over);
    // `break_line!` adds the resets a HARD break needs (a <br>, a preserved/pre-line newline, an empty line's
    // bare strut) so a queued space / atomic opportunity does not survive it. Capture the surrounding line state.
    // The first / last line CLOSED, as (top, baseline from there) — a line a `<br>` left empty is a line too (its bare strut).
    let mut first_line: Option<(f64, f64)> = None;
    let mut last_line: Option<(f64, f64)> = None;
    // How far the lines' content reaches across, `[left, right]` from the content box's left edge: what of it overflows
    // the box is scrollable overflow (css-overflow-3 §2.2 — the line boxes), which a `nowrap` line or an unbreakable
    // word past the box's edge makes, and an rtl line overflowing the start side does to the LEFT.
    let mut reach = [f64::INFINITY, f64::NEG_INFINITY];
    // The atomic runs placed on the current line (run index, x from the content edge), settled against the
    // line's top + ascent — and moved by the line's alignment — at close.
    // A collapsible space goes down on the line and HANGS there until content follows it: its advance, and — a
    // real separator, not a zero-width opportunity — its justification gap and the index the hang began at. The preserved
    // spaces before it hang with it.
    macro_rules! hang_space {
        ($sep:expr, $w:expr, $justify:expr) => {{
            if $sep {
                if hang_gap.is_none() {
                    hang_gap = Some(line_gaps.len());
                }
                line_gaps.space(band_l!(total) + line_x, $justify);
            }
            if hang == 0.0 {
                hang_at = band_l!(total) + line_x;
                hang_no += 1;
                hang_segs = space_segs;
            }
            line_x += $w;
            hang += $w;
        }};
    }
    // A collapsed space still pending goes down now, as a HANG, before the edge or break that comes next — it
    // counts as placed where the flow met it (dropped with a break instead, it would move every edge the break
    // puts down back by its width). The space, for a site that keeps it pending as the zero-width opportunity it leaves.
    macro_rules! place_pending_space {
        () => {{
            let p = pending_space.filter(|p| p.sep && !p.placed);
            if let Some(p) = p {
                hang_space!(true, p.w, p.justify);
            }
            p
        }};
    }
    let mut line_atomics: Vec<LineAtomic> = Vec::new();
    let mut atomics: Vec<PlacedAtomic> = Vec::new();
    // …and the same for the OUT-OF-FLOW markers on the line (record index, x from the content edge, the relative
    // offset of the inlines around it, y): an inline-level box's static position is the inline offset the flow had
    // reached and the line's TOP, both settled at close so the line's alignment moves them exactly as it moves the
    // atomics — by the gaps before the FLOW's x, which the relative offset is no part of (it moves the content at paint
    // time, after the line is laid out): counted with it, a `left: 3px` inline gave a marker glued to a word the
    // justification gap right after that word (64.2 where Chrome says 57.6).
    let mut line_oofs: Vec<(usize, f64, f64, f64, u8, usize, bool)> = Vec::new();
    // …a BLOCK-LEVEL box's written after something on the line (record index, the relative offset across and down): the
    // line ends before a block, so its static position is the content's start edge UNDER the line, which its close knows.
    let mut under_line: Vec<(usize, f64, f64)> = Vec::new();
    let mut oofs: Vec<(usize, f64, f64, f64, bool)> = Vec::new();
    // …and one written before anything is on it (its place in `oofs`), at the top of the line that opens there, if one does.
    let mut over_line: Vec<usize> = Vec::new();
    // …and the markers that cannot know that yet, because an inline box around them still holds an UNPLACED
    // opening edge. Where the flow has reached is then wherever that edge turns out to be placed — which may be a
    // later line — settled from the inline's first fragment.
    let mut pending_oofs: Vec<PendingMarker> = Vec::new();
    // Where each inline FLOAT landed: (record index, border-box x, border-box y), in the float context's frame.
    let mut placed_floats: Vec<(usize, f64, f64)> = Vec::new();
    // The floats and the out-of-flow boxes written on a first line a `::first-line` styles, by record index — an out-of-flow one
    // after a space not before something else is on the line, how far across that goes until then: where the line wraps at the
    // space, the box is with what the next one starts with (Firefox).
    let mut on_first: Vec<usize> = Vec::new();
    let mut after_space: Vec<(usize, f64)> = Vec::new();
    // Close the current line: `$wrap` says a soft wrap closed it (its hanging white space is not part of the
    // line's extent; a hard break keeps preserved spaces before it), and `$forced` that a `<br>` or a preserved
    // newline did. The line's atomics move by the alignment: `right` takes the free width, `center` half —
    // clamped at zero in ltr, where an
    // overflowing line stays at the start edge; in rtl the overflow hangs off the LEFT, so the shift goes negative.
    macro_rules! close_line {
        ($wrap:expr, $forced:expr) => {{
            // The closing edges of the boxes that take theirs on every line, innermost first, as a close puts them down.
            for k in (0..open.len()).rev() {
                if open[k].cloned_end.is_none() || !open[k].placed {
                    continue;
                }
                let own = open[k].frag;
                let (right, mr) = (frags[own].ib.right, frags[own].ib.mr);
                for (w, margin, holds) in [(right, false, k + 1), (mr, true, k)] {
                    if w != 0.0 {
                        let (at, to) = advance!(w);
                        note_edge!(at, to, own, false, margin);
                        for a in 0..holds {
                            note!(open[a].frag, at, to, false, 0.0);
                        }
                    }
                }
                frags[own].segs[1] = line_segs.len();
            }
            // The inline boxes' pieces then: a space still hanging at the end is eaten. Whether the line is one — which
            // a forced break makes it even with nothing on it (Chrome) — a box left EMPTY that OPENED on it, closed or
            // not, learns below (`on_line`), with the line's ascent.
            drop_hangs!(true);
            // …and what stands after it on the line — the edges of the inline boxes that close or open past it, an empty
            // box, a `<br>`, an out-of-flow box's static position — closes up to where it began: the white space is REMOVED
            // (CSS Text 3 §4.1.2), so `<b style="padding: 0 3px">hello </b>` ends 3px after its last letter.
            let closed_up = |x: f64| if hang > 0.0 && x > hang_at + HANG_CUT_EPS { x - hang } else { x };
            if hang > 0.0 {
                for &fi in &line_frags {
                    if let Some(l) = frags[fi].lines.last_mut().filter(|l| l.line_no == line_no) {
                        for (x, past) in [(&mut l.min_x, l.past[0]), (&mut l.max_right, l.past[1])] {
                            if past == hang_no {
                                *x -= hang;
                            }
                        }
                    }
                }
                for p in line_segs.iter_mut().skip(hang_segs) {
                    let after = !matches!(p.kind, crate::bidi::Kind::Text | crate::bidi::Kind::Space);
                    (p.at, p.to) = if after { (p.at - hang, p.to - hang) } else { (closed_up(p.at), closed_up(p.to)) };
                }
            }
            let on_line = line_placed || $forced;
            // Every inline box with a fragment on the line grows it to its STRUT (§10.8) — what it placed on the line,
            // a space a wrap then ate included, an empty one, and every one still open across a line a forced break
            // ends (Chrome and Firefox: `<span style="font-size:40px">a<br><br>b</span>` has three 40px lines) — but
            // one the quirk spares only for its own text only on a line it has text of its own on (`InlineBox::quirky`).
            // Not a box whose first content a WRAP carried to the next line: it has no fragment on this one (Chrome
            // and Firefox: `aaaa <span style="font-size:40px">bbbbbbbbbb</span>` wrapped keeps the first line 18 tall).
            if on_line {
                let forced_open = open.iter().map(|o| o.frag).filter(|_| $forced);
                for fi in line_frags.iter().chain(&line_empties).copied().chain(forced_open) {
                    let ib = &frags[fi].ib;
                    // (…one of no height too where it hangs from the line: what is in it is so far from its baseline)
                    if (ib.strut_lh != 0.0 || ib.strut_asc != 0.0 || frags[fi].hung != 0) && (!ib.quirky || frags[fi].direct_line == line_no + 1) {
                        let own = &now[frags[fi].run];
                        let styled = line_no == 0 && !styled.is_empty() && own.kind == RUN_OPEN && !own.line_height.is_nan();
                        let (lh, asc) = if styled { (own.line_height, own.asc) } else { (ib.strut_lh, ib.strut_asc) };
                        grow!(Extent { hung: frags[fi].hung, asc, desc: lh - asc });
                    }
                }
            }
            if line_asc == f64::NEG_INFINITY {
                [line_asc, line_desc] = [0.0; 2];
            }
            // The line-relative boxes are settled FIRST, because they can move the line's own ascent — which
            // everything below reads: the baselines this block hands its container, and where every
            // baseline-aligned box on the line lands.
            //
            // The line grows AWAY from whichever edge asked for the most room (Chrome): a 40px `top` box
            // beside a 30px `bottom` one takes the line to 40 with its baseline where it already was, where
            // letting the `bottom` box decide dropped every word on the line by 22px. Only the LARGER of the
            // two families moves anything, and it moves the edge it is NOT anchored to.
            if line_placed && line_outer_min > line_asc + line_desc || !line_hung.extents.is_empty() {
                let (mut max_top, mut max_bottom) = (0.0f64, 0.0f64);
                let atomics = line_atomics.iter().map(|a| (runs[a.run].line_mode, runs[a.run].line_height));
                for (mode, h) in atomics.chain(line_hung.extents.iter().map(|h| (frags[h.hung - 1].ib.line_mode, h.asc + h.desc))) {
                    match mode {
                        1 => max_top = max_top.max(h),
                        2 => max_bottom = max_bottom.max(h),
                        _ => {}
                    }
                }
                let need = max_top.max(max_bottom);
                if need > line_asc + line_desc {
                    if max_bottom > max_top {
                        line_asc = need - line_desc;
                    } else {
                        line_desc = need - line_asc;
                    }
                }
            }
            let line_h = line_asc + line_desc;
            taller!(line_h);
            // (…and one that what came after goes past, for want of a place to break since it narrowed, is no such line either)
            let outgrown = || taken_tall.get().guessed && line_tall() != guess && overflows(line_x - hang - hang_pre, line_w(total));
            if on_line && (broken_wide.get() || outgrown()) {
                return Some(Lines::Again(LineAgain { no: line_no, taken: TakenTall { down: dropped, ..TakenTall::of(0.0) }, opened }));
            }
            broken_wide.set(false);
            // (…how far its baseline is from the side it starts at)
            let line_base = if over_is_end { line_desc } else { line_asc };
            // …and those of what hangs from the line in an inline box: how far its baseline is below the line's over
            // side, and from the side the line starts at.
            for h in line_hung.extents.iter_mut().filter(|h| frags[h.hung - 1].ib.line_mode == 2) {
                h.asc = line_h - h.desc;
            }
            let over_of = |hung: usize| line_hung.of(hung).map_or(line_asc, |h| h.asc);
            let base_of = |hung: usize| if over_is_end { line_h - over_of(hung) } else { over_of(hung) };
            for &fi in &line_empties {
                frags[fi].on_line = on_line.then_some(base_of(frags[fi].hung));
            }
            for o in &open {
                let f = &mut frags[o.frag];
                if f.lines.is_empty() && f.open_line == line_no {
                    f.on_line = on_line.then_some(base_of(f.hung));
                }
            }
            if first_line.is_none() {
                first_line = Some((total, line_base));
            }
            last_line = Some((total, line_base));
            // The collapsible hang comes off EVERY line's end, the preserved one only a wrapped line's. (A forced
            // close has a collapsible hang to take off only where a space pending at an edge went down BEFORE the
            // edge.)
            // (…and with a collapsible one after it, not where the line has room for it: Chrome and Firefox)
            if $wrap && hang > 0.0 && hang_pre > 0.0 && !overflows(line_x - hang, line_w(total)) {
                hang_pre = 0.0;
            }
            let end = line_x - hang - if $wrap { hang_pre } else { 0.0 };
            on_first.extend(after_space.drain(..).filter(|&(_, at)| !$wrap || end > at + 0.01).map(|(ci, _)| ci));
            // (…and what a box that takes its edges on every fragment has where the line's reordering parts it)
            let boxes: Vec<(usize, usize, usize)> = if bidi.is_some() {
                let mut boxes: Vec<_> = line_frags.iter().map(|&fi| (fi, frags[fi].segs[0].min(line_segs.len()), frags[fi].segs[1].min(line_segs.len()))).collect();
                boxes.sort_unstable_by_key(|b| b.0);
                boxes
            } else {
                Vec::new()
            };
            let clones: Vec<crate::bidi::CloneEdges> = boxes.iter().filter(|(fi, ..)| frags[*fi].ib.clone).map(|&(fi, ..)| (fi, frags[fi].ib.sides())).collect();
            let parted = if clones.is_empty() { 0.0 } else {
                let origin = band_l!(total);
                crate::bidi::LineOrder::new(&line_segs, boxes.clone(), &clones, origin, origin + end, line_rtl.get()).cloned_width()
            };
            let free = line_w(total) - end - parted;
            let align = align.of($wrap);
            // `justify` spreads the free space over this line's gaps, where it has room to give and a gap that is not the
            // hanging one at its end (CSS Text 3 §7.1). A line it leaves alone is START-aligned.
            // The hanging gaps are the ones the line ENDS with, which is a question about ORDER —
            // `line_gaps` is pushed in flow order — not about x: a negative horizontal margin can carry a
            // later gap to a smaller coordinate, and a coordinate cut then keeps it and drops one before it.
            let gaps: Vec<LineGap> = if align == ALIGN_JUSTIFY && free > 0.0 && line_placed {
                let hangs = pre_gap.filter(|_| hang_pre > 0.0).or(hang_gap).unwrap_or(line_gaps.len());
                line_gaps.first(hangs)
            } else {
                Vec::new()
            };
            let extra = if gaps.is_empty() { 0.0 } else { free / gaps.len() as f64 };
            // (…and every placement moves by the lead its left floats gave the line, the alignment's or the justification's
            // shift on top)
            let lead = line_lead.get();
            let dx = lead + if extra > 0.0 { 0.0 } else { align_shift(align, line_rtl.get(), free) };
            // What moves an item on a justified line is how many gaps lie BEFORE it, each widened by `extra` —
            // counted when it was placed, because nothing later can recover it from a coordinate: the box's own
            // horizontal margin and its `position: relative` offset both carry its x across gap boundaries
            // while leaving the gaps before it exactly as they were. (Chrome puts a `margin-left: -12px`
            // atomic that OPENS a justified line at −12; counting by x gave it a gap it comes before.)
            let (mut shown, mut hangs) = ([0.0; 2], None);
            if on_line {
                let left = band_l!(total) + dx;
                // (…without the preserved spaces the band has no room for at the end of a line none wraps, which hang there: CSS
                // Text 3 §4.1.2, "conditionally")
                let over = if $wrap { 0.0 } else { hang_pre.min(-free).max(0.0) };
                let (before, past) = if line_rtl.get() { (over, 0.0) } else { (0.0, over) };
                shown = [left + before, left + end + parted + gaps.len() as f64 * extra - past];
                reach = [reach[0].min(shown[0]), reach[1].max(shown[1])];
                hangs = (over > 0.0 || $wrap && hang_pre > 0.0).then_some(LineHang { past: shown, most: hang_pre });
            }
            let shift_box = |before: usize| if extra > 0.0 { lead + before.min(gaps.len()) as f64 * extra } else { dx };
            // An out-of-flow MARKER is not a box on the line — it records a static position, which may sit
            // after a space the line has not placed yet (`pending_w`), so its gap count is not the one taken
            // when it was recorded. It keeps the coordinate rule: the gaps before its x. (KNOWN GAP: where that
            // rule is wrong — a marker whose x a margin or offset carried across a gap — see the campaign note.)
            let spread_at = |x: f64| gaps.iter().filter(|g| g.is_before(x)).count() as f64 * extra;
            // (…and before where something ends)
            let spread_in = |x: f64| gaps.iter().filter(|g| g.is_within(x)).count() as f64 * extra;
            let shift_at = |x: f64| if extra > 0.0 { lead + spread_at(x) } else { dx };
            let shift_to = |x: f64| if extra > 0.0 { lead + spread_in(x) } else { dx };
            // On a line that reorders, every position goes through its VISUAL order first (bidi.rs `LineOrder`) — read in the
            // line's justified extent, as the spread is a question about logical order — and then moves by the lead, and by the
            // alignment where nothing was justified. In an rtl paragraph that turns the whole line round: the pen ran from its
            // left end, and its first piece is at its right.
            let justified = |x: f64| if extra > 0.0 { x + spread_at(x) } else { x };
            let n_items = line_segs.len();
            let order = bidi.as_ref().map(|_| {
                let items: Vec<crate::bidi::Placed> = line_segs.drain(..).map(|p| crate::bidi::Placed { at: justified(p.at), to: p.to + spread_in(p.to), ..p }).collect();
                let origin = band_l!(total);
                crate::bidi::LineOrder::new(&items, boxes, &clones, origin, origin + end + gaps.len() as f64 * extra, line_rtl.get())
            });
            let base = if extra > 0.0 { lead } else { dx };
            for LineAtomic { run, x: at, gaps: [before, inside], item, hung, lead, turned } in line_atomics.drain(..) {
                let mut x = lead + match &order {
                    Some(o) => o.place(item) + base,
                    None => at + shift_box(before),
                };
                // (…right to left, past the room after a ruby's last character)
                if turned && gaps.get(before + inside).is_some_and(|gap| matches!(gap.kind, GapKind::After(_)) && gap.x < band_l!(total) + at + now[run].metric) {
                    x += extra;
                }
                let asc = now[run].asc;
                if cuts && recording {
                    let mut row = [0.0; TEXT_ROW_LEN];
                    [row[0], row[3], row[6], row[10]] = [run as f64, x, now[run].metric, f64::from(LINE_BOX)];
                    texts.push(row);
                }
                atomics.push(PlacedAtomic { run, x, asc, line_top: total, line_base: base_of(hung), line_h, on_first_line: styles_line(line_no), room: inside.min(gaps.len() - before.min(gaps.len())) as f64 * extra });
            }
            // A marker's Y was frozen where it was recorded (its static position is read as one corner, and only
            // its x is ever shifted afterwards): a line that later DROPS below a float moves `total`, and the box
            // does not go with it. Only the alignment reaches it here — and the reordering, which in an rtl paragraph puts
            // the corner it names as far from the line's right end as the pen was from its left.
            match &order {
                Some(o) => {
                    let at = o.markers(&line_oofs.iter().map(|&(_, x, _, _, level, item, waited)| (item, waited, justified(closed_up(x)), level)).collect::<Vec<_>>());
                    oofs.extend(line_oofs.drain(..).zip(at).map(|((ci, _, rx, y, level, ..), at)| (ci, at + base + rx, y, line_h, (level % 2 == 1) != rtl)));
                }
                None => oofs.extend(line_oofs.drain(..).map(|(ci, x, rx, y, ..)| {
                    let x = closed_up(x);
                    (ci, x + shift_at(x) + rx, y, line_h, line_rtl.get() != rtl)
                })),
            }
            for at in over_line.drain(..) {
                oofs[at].3 = line_h;
            }
            for (ci, rx, ry) in under_line.drain(..) {
                oofs.push((ci, start_edge + rx, total + line_h + ry, line_h, false));
            }
            // …and the text pieces, by the gaps before each, as the atomics: a piece with a gap INSIDE it —
            // a no-break space — widens by that gap's share, which the painter spreads over it; every piece sits on the
            // line's baseline.
            // (…a piece that goes on from the last across one plain space of its run and its level, on a line no justification spreads,
            // one piece with it: the pen over the run's text puts each character where the line did, and a painter draws
            // the space as the line laid it — a row a word otherwise, which every pass that records copies)
            let line_rows = texts.len();
            let line_end = if hang > 0.0 { hang_at } else { band_l!(total) + end };
            let hang_end = if hang > 0.0 { hang_at } else { band_l!(total) + line_x };
            // (…at the last line's expansion, which none comes after)
            #[allow(unused_assignments)]
            {
                last_piece = None;
            }
            // (…none of white space that hangs at the line's end, removed, but of the newline that ends the line there: where the
            // white space went)
            if let Some(last) = line_pieces.pop_if(|p| hang > 0.0 && p.white) {
                if run_texts.get(last.run).and_then(|t| t.as_deref()).and_then(|t| t.get(last.end)) == Some(&0x0A) {
                    line_pieces.push(LinePiece { start: last.end, w: 0.0, ..last });
                }
            }
            for LinePiece { run: ri, start, end, x, after: white_from, w, rel: [rx, ry], levels: [mut level, mut before, mut after], item, follows, hung, gaps: among, white } in line_pieces.drain(..) {
                let inside = if extra > 0.0 { justify::gaps_of(&gaps, among, start, end, x, w) } else { &[] };
                let this_line = texts.len() > line_rows;
                let wrapped = if $wrap { 1.0 } else { 0.0 };
                // (…white space alone may stand after what hangs, where a word never does, wherever a negative margin took it)
                let left = match &order {
                    Some(o) if white => {
                        let (left, at) = o.white(item);
                        (level, before, after) = (at, at, at);
                        left + base
                    }
                    Some(o) => o.place(item) + base,
                    None if white => closed_up(x) + shift_at(closed_up(x)),
                    None => x + shift_box(among[0]),
                };
                let space_after = x + w < hang_end - 0.01;
                let spreads = x + w < line_end - 0.01 && (extra == 0.0 || gaps.iter().any(|g| g.kind == GapKind::Space && g.x >= x + w - 0.01));
                let beside = if follows { BESIDE_BEFORE } else { 0 } | if space_after { BESIDE_AFTER } else { 0 } | if space_after && !spreads { BESIDE_PLAIN } else { 0 };
                let beside = beside | if styles_line(line_no) { ON_FIRST_LINE } else { 0 } | if white { WHITE_ALONE } else { 0 };
                let spaces = match &order {
                    Some(o) => o.spaces(item),
                    None => [white_from - x, 0.0],
                };
                // A word goes on in the row of the one before it where nothing parts the two but a space of their own run — of one
                // level, and never a right-to-left one, whose next piece is on its left; where no room is spread over the line.
                if extra == 0.0 && !white && this_line && level % 2 == 0 {
                    // (…a `break-spaces` run's spaces are text on the line, as its words are)
                    let unspaced = usize::from(!breaks_spaces(runs[ri].ws_mode));
                    let spaced = |at: usize| unspaced == 0 || run_texts.get(ri).and_then(|t| t.as_deref()).and_then(|t| t.get(at)) == Some(&0x20);
                    let (y, level) = (total + over_of(hung) + ry, f64::from(level));
                    if let Some(last) = texts.last_mut().filter(|l| l[2] as usize + unspaced == start && l[0] == ri as f64 && l[5] == y && l[13] == level && l[15] == level && spaced(l[2] as usize)) {
                        last[2] = end as f64;
                        last[6] = left + rx + w - last[3];
                        last[10] = f64::from(last[10] as u8 & (BESIDE_BEFORE | ON_FIRST_LINE) | beside & (BESIDE_AFTER | BESIDE_PLAIN));
                        last[15] = f64::from(after);
                        last[TEXT_ROW_SPACES + 1] = left + rx + spaces[1] - last[3];
                        continue;
                    }
                }
                // …else in one of its own, the white space on either side of it beside it.
                let on_line = texts.len() - line_rows;
                let mut row = [0.0; TEXT_ROW_LEN];
                row[..16].copy_from_slice(&[ri as f64, start as f64, end as f64, left + rx, total + ry, total + over_of(hung) + ry, w + inside.len() as f64 * extra, if inside.is_empty() { 0.0 } else { extra }, x, line_h, f64::from(beside), on_line as f64, wrapped, f64::from(level), f64::from(before), f64::from(after)]);
                row[TEXT_ROW_SPREAD] = if runs[ri].justify == Justify::Never { 0.0 } else { extra };
                row[TEXT_ROW_SPACES..TEXT_ROW_ROOM].copy_from_slice(&spaces);
                if inside.iter().all(|g| g.kind == GapKind::Space) {
                    texts.push(row);
                    continue;
                }
                // (…or in one for each stretch no room goes in within but at its spaces)
                let stretches = justify::stretches(start, end, x, w, inside, extra, level % 2 == 1, line_rtl.get());
                let last = stretches.len() - 1;
                for (k, stretch) in stretches.iter().enumerate() {
                    let mut row = row;
                    [row[1], row[2]] = [stretch.start as f64, stretch.end as f64];
                    row[3] += stretch.left;
                    row[6] = stretch.width + stretch.room[1];
                    row[7] = if stretch.spaces > 0 { extra } else { 0.0 };
                    row[8] += stretch.pen;
                    row[11] = (on_line + k) as f64;
                    row[TEXT_ROW_SPACES] = if k == 0 { spaces[0] - stretch.left } else { 0.0 };
                    row[TEXT_ROW_SPACES + 1] = if k == last { spaces[1] - if order.is_some() { stretch.left } else { 0.0 } } else { 0.0 };
                    row[TEXT_ROW_ROOM..TEXT_ROW_MARKS].copy_from_slice(&stretch.room);
                    let mut beside = beside;
                    if k > 0 {
                        beside |= BESIDE_BEFORE;
                        row[14] = row[13];
                    }
                    if k < last {
                        beside = beside & !BESIDE_PLAIN | BESIDE_AFTER;
                        row[15] = row[13];
                    }
                    row[10] = f64::from(beside);
                    texts.push(row);
                }
            }
            // …and the room it has, where what is past that is cut, after the inline boxes on it.
            if cuts && on_line && recording {
                for &fi in &line_frags {
                    let mut row = [0.0; TEXT_ROW_LEN];
                    [row[0], row[7], row[10]] = [frags[fi].run as f64, 1.0, f64::from(LINE_BOX)];
                    texts.push(row);
                }
                let mut row = [0.0; TEXT_ROW_LEN];
                // (…its indent with it, which moves what is on the line and not its edge)
                let indent = indent_now.get();
                let left = band_l!(total) + lead - if line_rtl.get() { 0.0 } else { indent };
                row[1..7].copy_from_slice(&[shown[0] - left, shown[1] - left, left, total, total + line_asc, line_w(total) + indent]);
                (row[9], row[10]) = (line_h, f64::from(LINE_ROOM));
                texts.push(row);
            }
            // …and the box a `::first-line` makes of the line, as an inline one around all that is on it.
            if let (0, true, true, &[_, _, h, asc, ..]) = (line_no, on_line, recording, first) {
                let mut row = [0.0; TEXT_ROW_LEN];
                row[3..7].copy_from_slice(&[shown[0], total + line_base - if over_is_end { h - asc } else { asc }, total + line_asc, shown[1] - shown[0]]);
                (row[9], row[10]) = (h, f64::from(LINE_ITSELF));
                texts.push(row);
            }
            // …and the inline boxes' pieces on it, by the same COORDINATE rule the markers use (`shift_at` of a
            // piece's `min_x` and right edges, not how many gaps precede it), then stamped with the line's ascent —
            // which is what puts each piece on the line's baseline. A box with no piece yet that opened here (this
            // line, this top) moves with it too.
            // On a line that reorders, the box's stretch of the line is the pieces it lies in once reordered (`FragLine::pieces`).
            if on_line {
                for &fi in &line_frags {
                    let [from, to] = frags[fi].segs;
                    if let Some(l) = frags[fi].lines.last_mut().filter(|l| l.line_no == line_no) {
                        match &order {
                            Some(o) => {
                                let right = l.max_right.max(l.hang_right);
                                if right.is_finite() {
                                    let reach = [justified(l.min_x), right + spread_in(right)];
                                    l.pieces = o.interval(fi, from.min(n_items), to.min(n_items), reach).into_iter().map(|[a, b]| [a + base, b + base]).collect();
                                }
                                l.min_x = l.pieces.first().map_or_else(|| o.point(justified(l.min_x)) + base, |p| p[0]);
                                if right.is_finite() {
                                    l.max_right = l.pieces.last().map_or(l.min_x, |p| p[1]);
                                }
                                l.hang_right = f64::NEG_INFINITY;
                            }
                            None => {
                                l.min_x += shift_at(l.min_x);
                                if l.max_right.is_finite() {
                                    l.max_right += shift_to(l.max_right);
                                }
                                if l.hang_right.is_finite() {
                                    l.hang_right += shift_to(l.hang_right);
                                }
                            }
                        }
                    }
                }
            }
            // …and an EMPTY box that opened here, on a line that is one — a `<br>`'s included, which a forced break
            // makes a line of with nothing placed (Chrome and Firefox centre `<span></span><br>`).
            if on_line {
                for fi in line_empties.iter().copied().chain(open.iter().map(|o| o.frag)) {
                    let f = &mut frags[fi];
                    if f.lines.is_empty() && f.open_line == line_no && f.open_top == total {
                        let open_x = if hang > 0.0 && f.open_past == hang_no { f.open_x - hang } else { closed_up(f.open_x) };
                        f.open_x = match &order {
                            Some(o) => o.point(justified(open_x)) + base,
                            None => open_x + shift_at(open_x),
                        };
                    }
                }
            }
            for &fi in &line_frags {
                let base = base_of(frags[fi].hung);
                if let Some(l) = frags[fi].lines.last_mut().filter(|l| l.line_no == line_no) {
                    l.base = base;
                    l.hangs = hangs;
                }
            }
            line_frags.clear();
            // (…and a box still open holds the next line's items from its first)
            // (…and one that takes its edges on every line has its opening ones to come again)
            for o in &mut open {
                frags[o.frag].segs = [0, usize::MAX];
                o.placed &= o.cloned_end.is_none();
            }
            line_empties.clear();
            line_gaps.clear();
            if on_line && counts_lines {
                lines.push(CountedLine { top: total, baseline: total + line_base, bottom: total + line_h });
            }
            if on_line && line_h != line_tall() && !floats.borrow().is_empty() {
                // (…beside one of its own or not, which goes under it where it is laid out again with less room)
                let beside = |floats: &[FloatItem], next: f64| [next, line_tall()].map(|h| line_band(floats, top + total, h, cl, cr));
                let narrows = |next: &TakenTall| {
                    let floats = floats.borrow();
                    [&floats[..floats_before], &floats[..]].iter().any(|floats| matches!(beside(floats, next.h), [then, now] if then != now))
                };
                if let Some(next) = taken_tall.get().next(line_h, guess).filter(narrows) {
                    let held = line_x - hang - hang_pre + indent_now.get() + cloned.get()[1];
                    return Some(Lines::Again(LineAgain { no: line_no, taken: TakenTall { down: dropped, held, ..next }, opened }));
                }
            }
            total += line_h;
            line_no += 1;
            taken_tall.set(tall.get(line_no).copied().unwrap_or(TakenTall::guessed(guess)));
            // (…where the macro closes the last line, nothing reads it after: the reset is for the line to come)
            #[allow(unused_assignments)]
            {
                (hang_gap, now, now_texts, line_floats, dropped, opened) = (None, runs, run_texts, next_float, 0.0, at_run);
            }
            next_line_indent(!$wrap); // a soft wrap is not a forced break
            line_lead.set(0.0);
            for (ci, f) in floats_under_line.drain(..) {
                let (x, y) = place_float(&mut floats.borrow_mut(), f, top + total, cl, cr);
                placed_floats.push((ci, x, y));
            }
            #[allow(unused_assignments)] // (as above)
            {
                floats_before = floats.borrow().len();
            }
        }};
    }
    // An inline's opening edge is PLACED: it goes onto the line at the cursor and makes the line a placed one
    // (`line_placed`, which an alignment then reads). Every pending edge goes down, one fragment at a time, each
    // asked of its own width (a zero one places nothing). A pair that cancels still places BOTH: the pen ends
    // where it began, and the boxes start where their own edges put them (Chrome and Firefox: `<b style="margin-left:
    // -6px"><i style="padding-left: 6px">aa` has both boxes at -6). Each edge that goes down is a placement: the box it
    // opens and every box around it hold it, the box itself from past its own opening margin.
    macro_rules! flush_open_edges {
        () => {{
            for k in 0..open.len() {
                if open[k].placed {
                    continue;
                }
                // (…its items from its own edge, past those of the boxes around it that go down with it — where it holds
                // nothing on the line yet: a box whose edge is nothing may have, as no sum of edges flushed it)
                let from = frags[open[k].frag].segs[0];
                if line_segs.get(from..).is_some_and(|after| after.iter().all(|p| !matches!(p.kind, crate::bidi::Kind::Text | crate::bidi::Kind::Space))) {
                    frags[open[k].frag].segs[0] = line_segs.len();
                }
                let (w, ml) = (open[k].w, frags[open[k].frag].ib.ml);
                if w != 0.0 || ml != 0.0 {
                    let (at, to) = advance!(w);
                    note_edge!(at, at + ml, open[k].frag, true, true);
                    note_edge!(at + ml, to, open[k].frag, true, false);
                    // (…at the expansions whose caller sets it again before any read — a wrap or a placement of its own)
                    #[allow(unused_assignments)]
                    {
                        line_placed = true;
                    }
                    for a in 0..=k {
                        note!(open[a].frag, at, to, false, if a == k { ml } else { 0.0 });
                    }
                }
                open[k].placed = true;
            }
        }};
    }
    macro_rules! settle_pending_oofs {
        () => {{
            // Asked once per placed word and atomic, and there is almost never one waiting: the length test
            // keeps that to a load and a branch rather than building a `Drain` guard per placement.
            if !pending_oofs.is_empty() {
                // A waiting marker settles to the content-left of its OWN inline fragment. That is the cursor the
                // marker STOOD at (recorded when it was queued, the pending collapsed space counted in: such a space
                // counts as placed where the flow met it, exactly as for a marker that does not wait) plus that
                // inline's own opening edge, and not one px more. Not the whole open stack: an inline that opened AFTER
                // the marker has its edge past the marker, not before it, so only the first `depth` entries count. A
                // wrap since then throws the recorded cursor away — the fragment starts the new line.
                for m in pending_oofs.drain(..) {
                    if m.block_level {
                        under_line.push((m.ci, m.rx, m.ry));
                        continue;
                    }
                    // …measured from the BAND, not from the content edge: a line too narrow for its first word
                    // DROPS below the float (`total` moves with no line closing), and the fragment then starts
                    // in the wider band it landed in. Only the offset along the line survives the drop.
                    let base = band_l!(total) + if m.line_no == line_no { m.pen } else { 0.0 };
                    let edges = unplaced(&open[..m.depth.min(open.len())]);
                    line_oofs.push((m.ci, base + edges, m.rx, total + m.ry, m.level, line_segs.len(), edges != 0.0));
                }
            }
        }};
    }
    // …and start a fresh one.
    macro_rules! soft_break {
        () => {{
            close_line!(true, false);
            line_x = 0.0;
            [line_asc, line_desc] = least;
            line_outer_min = 0.0;
            line_hung.extents.clear();
            // (…at the expansions whose caller sets these again before any read — a float drop that places, a hyphen taken —
            // the reset is for the line to come)
            #[allow(unused_assignments)]
            {
                line_has_content = false;
                line_has_wbr = false;
                line_placed = false;
                shy_pending = None;
                (hang, hang_gap, hang_pre) = (0.0, None, 0.0);
            }
        }};
    }
    // …a wrap taken where a SOFT hyphen's piece still waits for its hyphen shows it first, on the line it ends
    // ("aa\u00ADbb\u00ADcc" in 39px is "aa-" / "bbcc") — inside the boxes that were open at the piece, and only
    // those (Chrome: `<b>aaaa&shy;</b><i>bbbb</i>` gives the `<b>` the hyphen and the `<i>` nothing on that
    // line). The hyphen is placed as an EDGE, which is not content: the edges still pending
    // stay pending, to open on the fresh line, and the separators a run ended in stay held — an NBSP before the
    // hyphen is no gap the line widens, and an out-of-flow box after it counts none.
    macro_rules! take_break {
        () => {{
            if let Some(hy) = shy_pending.take() {
                let (at, to) = advance!(hy.w);
                for &fi in &hy.frags {
                    note!(fi, at, to, false, 0.0);
                }
                note_text!(hy.run, hy.at, hy.at, at, hy.w, hy.frags.last().copied());
            }
            soft_break!();
        }};
    }
    // An EMPTY line — no CONTENT on it — too narrow for what is about to go on it drops below the float squeezing
    // it (§9.5), growing the block by the gap. A line holding only an inline box's EDGES is such a line too, and
    // Chrome leaves the edge on it and sends the content below the float at its left, so that line closes first
    // (a wrap) and the fresh one drops (x 0, where overflowing in place gave 35).
    // `$w` is what has to fit, open edges included; the indent is added here, as the band leaves it out. One laid out again goes on
    // from where it had got to, and one that has no room there for being as tall as it came to is broken anew further down (Chrome
    // and Firefox).
    macro_rules! go_down {
        ($by:expr) => {{
            let by: f64 = $by;
            if by > 0.0 {
                // (…and what the line noted for its reordering — its isolates and edges, none of them content —
                // with the band it moves to)
                let was = band_l!(total);
                total += by;
                dropped += by;
                let shift = band_l!(total) - was;
                for p in &mut line_segs {
                    p.at += shift;
                    p.to += shift;
                }
            }
        }};
    }
    macro_rules! drop_below_floats {
        ($w:expr) => {{
            let (mut w, waiting) = ($w, unplaced(&open));
            // (…from where the pen stands on an edge-only line: a negative edge moves it back, and a word behind
            // one fits a band its width alone does not.)
            let used = if line_placed { line_x } else { 0.0 };
            if !floats.borrow().is_empty() && !line_has_content {
                go_down!(taken_tall.get().down - dropped);
                if overflows(used + w, band_w!(total)) {
                    let fits_at = |fy: f64, w: f64| line_fit_y(&floats.borrow(), fy, w + indent_now.get() + cloned.get()[1], [cl, cr], taken_tall.get(), guess);
                    if fits_at(top + total, w) > top + total {
                        if line_placed {
                            soft_break!();
                            w += unplaced(&open) - waiting; // (…the edges the fresh line has again)
                            go_down!(taken_tall.get().down - dropped);
                        }
                        let at = fits_at(top + total, w);
                        if at > top + total {
                            go_down!(at - top - total);
                            taken_tall.set(TakenTall { down: dropped, ..TakenTall::guessed(guess) });
                        }
                    }
                }
            }
        }};
    }
    // …a forced one, the next paragraph starting at character `$at` of run `$ri`.
    macro_rules! break_line {
        ($ri:expr, $at:expr) => {{
            close_line!(false, true);
            line_rtl.set(paragraph_dir($ri, $at));
            line_x = 0.0;
            hang = 0.0;
            hang_pre = 0.0;
            [line_asc, line_desc] = least;
            line_outer_min = 0.0;
            line_hung.extents.clear();
            line_has_content = false;
            line_has_wbr = false;
            line_placed = false;
            pending_space = None;
            after = After::Nothing;
            shy_pending = None;
        }};
    }

    // A block that ignores the strut of its lines still gives it to the line a `<br>` or a newline right in it ends with nothing on
    // it.
    macro_rules! hold_empty_line {
        () => {
            if ignores_strut && !line_placed && open.is_empty() {
                let [asc, desc] = if line_no == 0 { first_strut } else { [strut_asc, strut_lh - strut_asc] };
                grow!(Extent { hung: 0, asc, desc });
            }
        };
    }
    // A `<br>`, or a preserved newline its text ends in, ends the line past the inline boxes that close right after it: their
    // closing edges go on that line, and they have no fragment on the next (Chrome and Firefox: `<b style="padding: 0
    // 3px">a<br></b>c` has `c` at 0). So the break waits here for the next run that is no CLOSE — the run it is in, and what
    // a `<br>` clears.
    let mut forced_break: Option<(usize, u8)> = None;
    macro_rules! end_forced_line {
        () => {{
            if let Some((ri, clear)) = forced_break.take() {
                break_line!(ri + 1, 0); // an empty line's box is the bare strut
                // …and a `<br clear>` moves the flow past the floats it names before the next line opens
                // (HTML's pre-CSS float break, `clearance_y`). The side arrives resolved on the run — 1 left,
                // 2 right, 3 both — because `clear: inline-start` is a question about the containing block's
                // direction, which the walk has and this does not. Moving `total` is the whole move:
                // `band_l` / `band_w` read it when they are called, so the band, the indent and the rtl origin
                // all come from the new y.
                if clear != 0 {
                    let fy = top + total;
                    let below = clearance_y(&floats.borrow(), fy, clear);
                    if below > fy {
                        total += below - fy;
                    }
                }
            }
        }};
    }

    // What is kept of where the flow has got to, by `$do`: every `let mut` above that outlives a run — one left out has a line laid
    // out again go on from what it was at the start.
    macro_rules! state {
        ($do:ident) => {
            $do!(
                line_segs, line_x, hang, hang_at, hang_no, hang_segs, hang_pre, wide_hang, hang_gap, pre_gap,
                total, dropped, lines, line_no, line_asc, line_desc, line_outer_min, line_hung, hung, line_placed,
                line_has_content, line_has_wbr, next_float, line_floats, floats_before, frags, open, line_frags,
                line_empties, line_hangs, line_gaps, line_pieces, last_piece, texts, pending_space, space_segs,
                after, boundary_depth, unit_fits, last_oof, shy_pending, first_line, last_line, reach,
                line_atomics, atomics, line_oofs, under_line, oofs, over_line, pending_oofs, placed_floats,
                on_first, after_space, floats_under_line, forced_break
            )
        };
    }
    macro_rules! keep {
        ($($name:ident),*) => {
            KeptLines {
                run: at_run,
                floats: floats.borrow().len(),
                line_rtl: line_rtl.get(),
                indent_now: indent_now.get(),
                taken_tall: taken_tall.get(),
                cloned: cloned.get(),
                line_lead: line_lead.get(),
                broken_wide: broken_wide.get(),
                $($name: $name.clone()),*
            }
        };
    }
    if let Some(kept) = kept {
        macro_rules! go_on {
            ($($name:ident),*) => {
                ($($name),*) = ($(kept.$name.clone()),*)
            };
        }
        state!(go_on);
        line_rtl.set(kept.line_rtl);
        indent_now.set(kept.indent_now);
        taken_tall.set(kept.taken_tall);
        cloned.set(kept.cloned);
        line_lead.set(kept.line_lead);
        broken_wide.set(kept.broken_wide);
        opened = kept.run;
        if line_no > 0 {
            (now, now_texts) = (runs, run_texts);
        }
    }
    let from = kept.as_ref().map_or(0, |kept| kept.run);
    for ri in from..runs.len() {
        at_run = ri;
        if ri == keep && keep > from {
            *kept = Some(state!(keep));
        }
        if runs[ri].kind != RUN_CLOSE {
            end_forced_line!();
        }
        taller!((line_asc + line_desc).max(line_outer_min));
        let mut run = &now[ri];
        unit_fits &= !matches!(run.kind, RUN_WBR | RUN_BR | RUN_FLOAT);
        match run.kind {
            RUN_OPEN => {
                let mut f = frag_here!(run.font as usize, ri);
                if f.ib.line_mode != 0 {
                    f.hung = frags.len() + 1;
                    hung = f.hung;
                }
                note_isolate!(ri);
                // (…the opening edge: margin and border + padding, each resolved in the table — and clamped apart.)
                let w = f.ib.ml + f.ib.left;
                let cloned_end = f.ib.clone.then_some(f.ib.right);
                frags.push(f);
                open.push(OpenBox { w, placed: false, frag: frags.len() - 1, ws: run.ws_mode, cloned_end });
                if cloned_end.is_some() {
                    cloned.set(cloned_edges(&open));
                }
            }
            RUN_CLOSE => {
                // Nothing landed inside it, so the box shows its edges where it OPENED: the close of a box whose
                // own opening edge is still pending puts the WHOLE open stack down (Chrome gives a lone padded
                // empty `<span>` a 10x27 box on its line, and `<span style="padding-left:6px"></span>` puts the
                // next box at 6), and an out-of-flow child of such a box reads the cursor past the edge.
                // Settled BEFORE the flush, as at every other flush site: a marker's own edges are the ones
                // still unflushed, so reading them after would add nothing.
                // An edge put down here goes AFTER a collapsed space still pending: that space counts as placed
                // where the flow met it, so the space's advance and its justification gap come BEFORE the edge.
                // Kept pending, both would land after it, and a marker inside the inline — past the space, before
                // the gap — would miss the spread (48 where Chrome says 60.4).
                // …and whether the close LANDS: a half the walk saw a length or a percentage in, still there once it is
                // resolved (a `calc()` cancelling to nothing in this block lands nothing).
                // (…an rtl box's closing halves on a line that reorders are its LEFT ones, which the walk's flag is not about)
                let closing = &frags[open.last()?.frag].ib;
                let lands = (run.lands || bidi.is_some()) && (closing.right != 0.0 || closing.mr != 0.0);
                // (…its closing edge after the opening ones of the boxes around it, too)
                let flushes = open.last().is_some_and(|o| !o.placed && (o.w != 0.0 || closing.ml != 0.0 || closing.right != 0.0 || closing.mr != 0.0));
                // A box with an out-of-flow one in it goes to the next line with what follows it where that does not fit beside it,
                // through the opportunity a space before it left (Chrome and Firefox), and an empty one with what the box around
                // it holds, whose edge waits for that (Chrome; Firefox leaves the edges behind). Any other stays.
                let own = open.last()?.frag;
                let empty = frags[own].lines.is_empty() && line_has_content && !unit_fits && pending_space.is_some_and(|p| p.breaks);
                if empty && (last_oof > frags[own].run || flushes && awaits_content(&open, &runs[ri + 1..], &run_texts[ri + 1..])) {
                    let ow = unplaced(&open);
                    let (end, space) = before_space!(0.0);
                    unit_fits = !no_room!(end + ow + glued!(ri - 1, After::Nothing, Some(space), end + ow), band_w!(total), ri, 0);
                    if !unit_fits {
                        place_pending_space!();
                        take_break!();
                        pending_space = None;
                        after = After::Nothing;
                        // (…the boxes still empty opening there)
                        let mut at = band_l!(total);
                        for o in &open {
                            let f = &mut frags[o.frag];
                            if f.lines.is_empty() {
                                (f.open_x, f.open_past, f.open_top, f.open_line) = (at, 0, total, line_no);
                            }
                            if !o.placed {
                                at += o.w;
                            }
                        }
                    } else if open.iter().all(|o| o.placed || o.w == 0.0) {
                        settle_pending_oofs!(); // (…and what it holds stays with it)
                    }
                }
                if flushes || lands {
                    if let Some(p) = place_pending_space!() {
                        pending_space = Some(PendingSpace { w: 0.0, placed: true, ..p });
                    }
                }
                if flushes {
                    settle_pending_oofs!();
                    flush_open_edges!();
                }
                // LIFO (a CLOSE with nothing open is no stream the walk makes)
                if open.pop().is_some_and(|o| o.cloned_end.is_some()) {
                    cloned.set(cloned_edges(&open));
                }
                for m in &mut pending_oofs {
                    m.depth = m.depth.min(open.len());
                }
                hung = open.last().map_or(0, |o| frags[o.frag].hung);
                boundary_depth = boundary_depth.min(open.len());
                // The closing edge goes down as its two halves, each only where it is non-zero: the border and
                // padding inside the box, which the box itself holds, then the margin outside it, which only the
                // boxes around it do.
                let (right, mr) = (frags[own].ib.right, frags[own].ib.mr);
                if right != 0.0 {
                    let (at, to) = advance!(right);
                    note_edge!(at, to, own, false, false);
                    note!(own, at, to, false, 0.0);
                    note_open!(at, to, false);
                }
                if mr != 0.0 {
                    let (at, to) = advance!(mr);
                    note_edge!(at, to, own, false, true);
                    note_open!(at, to, false);
                }
                note_isolate!(ri);
                frags[own].segs[1] = line_segs.len();
                // (…an empty one that opened on an earlier line already has its answer, from that line's close.)
                if frags[own].lines.is_empty() && frags[own].open_line == line_no {
                    line_empties.push(own);
                }
                // Neither `hang` nor `hang_pre` is cleared: an edge is not content, and leaves the spaces before
                // it hanging — only a real placement ends their run.
                // A close that LANDS is an edge PLACEMENT, and it grows the line like any other non-hanging
                // placement by the metrics of the collapsible space hanging at the line's end — banked here, so a
                // wrap that drops the space still leaves the line as tall. (The box itself grows it by its strut, as
                // every box on the line does, at the close.)
                if lands {
                    line_placed = true;
                    if let Some(p) = pending_space.filter(|p| p.sep) {
                        grow!(p.extent);
                    }
                }
            }
            RUN_BR => {
                // A `<br>` puts every opening edge still pending down on the line it ENDS, then breaks (Chrome
                // gives `<span style="padding-left:20px"><br>b</span>` two fragments, the first that padding),
                // which is exactly what the preserved-newline arm does: settle the markers waiting on those
                // edges, flush them, break (`end_forced_line!`). An inline still open then continues on the next
                // line with its edge already down, and its CLOSE lands there.
                settle_pending_oofs!();
                // …the edges this break puts down landing after a collapsed space still pending, as at a close.
                if let Some(p) = place_pending_space!() {
                    pending_space = Some(PendingSpace { w: 0.0, placed: true, ..p });
                }
                flush_open_edges!();
                // …where each box around it has a fragment, of no width if it holds nothing else there (Chrome and Firefox) — and
                // then it is text of the box it is right in.
                if let Some(o) = open.last().filter(|o| frags[o.frag].lines.last().is_none_or(|l| l.line_no != line_no)) {
                    frags[o.frag].direct_line = line_no + 1;
                }
                let pen = band_l!(total) + line_x;
                note_open!(pen, pen, false);
                // …and a `<br>` element's own box — an inline box with nothing in it, like a `<wbr>`'s — an EMPTY
                // fragment where the line ends (`font` names its inline entry; negative for a segment break the walk
                // made up).
                // (At the pen itself: the space before it is down already, so it is no gap still to come.)
                if run.font >= 0 {
                    let mut f = frag_here!(run.font as usize, ri);
                    f.open_x = band_l!(total) + line_x;
                    frags.push(f);
                    line_empties.push(frags.len() - 1);
                }
                hold_empty_line!();
                forced_break = Some((ri, run.metric as u8));
            }
            RUN_TEXT => {
                let asked = std::mem::take(&mut unit_fits);
                let within = Within::of(run);
                let boundary = boundary_wraps!();
                // Whether the line may break before it, where white space gives no opportunity of its own.
                let mut opens = after.breaks_before(run_texts[ri].as_deref()?, within, strictness(run), boundary);
                if !opens {
                    shy_pending = None;
                }
                boundary_depth = open.len();
                // This TEXT's own `white-space`: whether ITS spaces are real advances, whether a break may
                // fall at one of them, whether ITS newlines force a break. All three are the run's, not the
                // block's — an inline declaring `nowrap` holds its own words together inside a wrapping
                // paragraph, and one declaring `pre` keeps its own spaces.
                let ws_mode = run.ws_mode;
                let (no_wrap, preserve, break_nl) = ws_modes(ws_mode)?;
                // …and whether its spaces neither hang nor go with what is before them, a break falling after each and none
                // before the first (CSS Text 3 §3, `break-spaces`).
                let spaces_break = breaks_spaces(ws_mode);
                // A run that does not wrap is ONE unit per newline segment: its first piece turns the separators
                // held back before it into gaps (`body_started`), and after that each separator of its body is
                // held back in turn until a non-separator follows it (a body ENDING in separators leaves them
                // held) — a collapsed space INSIDE the body included (`body_space`), which is no hang at the
                // line's end. Counting those at once put a marker after
                // `<span style="white-space:nowrap">?\n&nbsp;…</span>` at the end of a justified line (45 where
                // Chrome says 28.8).
                let mut body_started = false;
                let mut body_space = false;
                let mut text = now_texts.get(ri).and_then(|t| t.as_ref())?;
                // A run that does not soft-wrap is ONE token — its collapsed text less a trailing collapsible
                // space — and the only decision the line makes about it is whether to break BEFORE it. So the
                // fit test is asked ONCE, of the whole run, rather than word by word, or a
                // `<span style="white-space:nowrap">` would place its first word and overflow the rest. Only
                // where the LINE may break at all (`outer_wraps`, the block's mode): inside an unbreakable block
                // there is nothing to decide.
                //
                // The unit is the run and what goes on beside it with no opportunity between (`glued_width`): a `<b>`
                // inside the span is a second run of the same unit. Under a PRESERVING mode the unit is the first
                // newline-SEGMENT — a newline after it breaks the line regardless.
                let mut space_w = space_width(run)?;
                // (…an ideographic space at the end of an element hangs in the text of that alone, and in that of one direction:
                // Firefox, and Chrome for most)
                if wide_hang && (!preserve || spaces_break) {
                    (hang_pre, wide_hang) = (0.0, false);
                }
                macro_rules! turn_wide_hang {
                    ($at:expr) => {
                        if wide_hang && bidi.as_ref().is_some_and(|b| $at > 0 && b.of(ri, $at) != b.of(ri, $at - 1)) {
                            (hang_pre, wide_hang) = (0.0, false);
                        }
                    };
                }
                // Whether the line that ended was a styled first one, and the run is another on the next: what was measured in it
                // is to be measured again.
                macro_rules! restyled {
                    () => {{
                        let was = std::mem::replace(&mut run, &now[ri]);
                        let other = !std::ptr::eq(was, run);
                        if other {
                            space_w = space_width(run)?;
                            text = now_texts[ri].as_ref()?;
                        }
                        other
                    }};
                }
                // A run of collapsible white space, `$start..$end`, that is not a `pre-line` newline's: ONE space where it collapses
                // into content, nothing (but its break opportunity) where it does not.
                macro_rules! collapse_space {
                    ($start:expr, $end:expr) => {{
                        if !line_has_content {
                            // At a line start — no CONTENT on it yet; an inline box's edges alone do not
                            // end it (`line_has_content`) — the space itself collapses away, but the break
                            // opportunity it leaves does not, whether or not it placed anything. A non-wrapping
                            // run leaves a HARD barrier (a zero-width pending space that does not break), which
                            // an atomic after it may neither break at nor drop below a float at; a wrapping one
                            // leaves what stood there, a `<wbr>`'s.
                            // No metrics as well as zero width: nothing was placed, so nothing grows the
                            // line box — a taller space that collapsed away was raising the line by its own
                            // leading. And NO metrics is `-inf`, the identity for a max, not zero: ZERO is a
                            // height, and at a line-height below
                            // the font box the line's descent is NEGATIVE, so a word taking this placeholder
                            // on a line an edge had started grew `line-height: 8px` to 10.
                            if no_wrap {
                                (after, opens) = (After::Nothing, false);
                            }
                            pending_space = if no_wrap {
                                Some(PendingSpace { w: 0.0, extent: NO_EXTENT, breaks: false, sep: false, placed: false, justify: run.justify })
                            } else {
                                None
                            };
                        } else {
                            match pending_space {
                                // A REAL collapsed space is already waiting: a run of white space is ONE
                                // space, so this one collapses away — but its OPPORTUNITY survives: a
                                // wrapping segment that starts with white space arriving on a line that
                                // already ends with one makes the waiting space a break, which is how a
                                // `nowrap` block's space still opens a line for the wrapping inline after it.
                                Some(ps) if ps.sep => {
                                    if !no_wrap {
                                        // (…what is before the opportunity stays on this line, but where an edge that goes
                                        // with what follows is before it)
                                        if open.iter().all(|o| o.placed || o.w == 0.0) {
                                            settle_pending_oofs!();
                                        }
                                        pending_space = Some(PendingSpace { breaks: true, ..ps });
                                    }
                                }
                                // …otherwise this space takes the slot: either nothing was waiting, or all
                                // that was is the zero-width OPPORTUNITY a preserved space left behind
                                // (the line does not end in a collapsible space after one, so this space is
                                // placed like any other).
                                _ => {
                                    // The space counts as PLACED where the flow meets it, and placing
                                    // anything puts the open inline edges down first. So the edges go down
                                    // HERE — and a marker written after them is not waiting on anything,
                                    // which is what lets it keep the relative offset of its own inline. The
                                    // space's ADVANCE still only waits (one the next wrap drops grows
                                    // nothing), but the line holds CONTENT from here on: anything but an
                                    // edge sets `line_has_content`, and a non-wrapping run's pre-pass asks
                                    // that before any word consumes the space — or, after an edge-only line,
                                    // ` <nowrap>aaaa</nowrap>` in a 30px block would stay on the line rather
                                    // than wrap.
                                    settle_pending_oofs!();
                                    flush_open_edges!();
                                    // …and it is placed as a HANG, which every open box holds from here: the
                                    // space itself only waits (below), but where it will
                                    // sit is where the flow stands now.
                                    // (…its end read as the pen will read it once the space is placed.)
                                    let (at, to) = (band_l!(total) + line_x, band_l!(total) + (line_x + space_w));
                                    note_open!(at, to, true);
                                    space_segs = line_segs.len();
                                    note_white!(ri, $start, $end, at, to);
                                    // …and it REPLACES the opportunity the text before it left (a hyphen,
                                    // a wide character): trailing white space supersedes any earlier
                                    // opportunity. Whether it breaks is ITS OWN mode's to say (`!no_wrap`).
                                    shy_pending = None;
                                    (after, opens) = (After::Nothing, false); // …as above: one barrier, and this is it now
                                    pending_space = Some(PendingSpace { w: space_w, extent: Extent { hung, asc: run.asc, desc: run.line_height - run.asc }, breaks: !no_wrap, sep: true, placed: false, justify: run.justify });
                                    body_space = no_wrap;
                                    line_has_content = true;
                                }
                            }
                        }
                    }};
                }
                // …unless what is before it is a wrapping run's, whose opportunity that is.
                while no_wrap && (outer_wraps || opens || pending_space.is_some_and(|p| p.breaks)) {
                    // …but only where the answer can change anything: either something OPENS the line here (a
                    // space that breaks, a `<wbr>`/atomic, a hyphen or a wide character) so the unit may move
                    // to the next line, or the line is EMPTY and the unit may drop below a float. Asked before
                    // the measure, so a run glued straight to a letter — the common case — pays two branches.
                    let breaks = (may_end!()) && (pending_space.is_some_and(|p| p.breaks) || opens);
                    let may_drop = outer_wraps && !line_has_content && !floats.borrow().is_empty();
                    if breaks || may_drop {
                        let end = if break_nl {
                            text.iter().position(|&u| u == 0x0A).unwrap_or(text.len())
                        } else {
                            text.len()
                        };
                        // A run's LEADING white space is stripped only at a line start, which is an empty
                        // line or one already ending in a real hanging space. Anywhere else it stays in the
                        // body and in the width the fit test is asked of. A PRESERVED space is not a hanging
                        // one, so the zero-width marker does not count.
                        // …and only a COLLAPSING run ever asks: a preserved space is kept wherever it sits,
                        // so both readers below already stand behind `!preserve`.
                        // (…where no CONTENT is on the line: an inline box's edges alone leave it at its start —
                        // `!line_has_content`, and what `text_intrinsic` assumes.)
                        let at_line_start = !preserve
                            && (!line_has_content || pending_space.is_some_and(|p| p.sep));
                        // …and `has_body` is a test of the TEXT, not of its advance: a run that is non-empty but
                        // zero-advance (a U+200B) is still a body, and still asks the question.
                        let has_body = if preserve {
                            end > 0
                        } else {
                            text[..end].iter().any(|&u| !is_ws_u16(u))
                        };
                        let mut pending_w = pending_space.map_or(0.0, |p| p.w);
                        let ow = unplaced(&open);
                        let room = band_w!(total);
                        let mut unit = 0.0f64;
                        // …and what of it is the run's own leading space, which a break before it takes away.
                        let mut lead = 0.0f64;
                        // (…and what goes on beside it: past a space it ends in too, which is no opportunity)
                        let (mut goes_on, mut tail) = (false, 0.0);
                        macro_rules! glued_on {
                            ($used:expr) => {{
                                let ends_white = text.last().is_some_and(|&u| is_ws_u16(u));
                                glued!(ri, after.text(text, within, false), ends_white.then_some(if preserve { 0.0 } else { space_w }), $used)
                            }};
                        }
                        if has_body {
                            let mut k = 0usize;
                            let mut first = true;
                            // …and the early-out only where nothing else needs the full width: the float drop
                            // below is asked of the WHOLE run plus the pending open edges, so a truncated prefix
                            // would drop the line on the wrong answer.
                            let stop_at = if floats.borrow().is_empty() { room } else { f64::INFINITY };
                            while k < end && !overflows(line_x + pending_w + ow + unit, stop_at) {
                                if is_ws_u16(text[k]) {
                                    let ws_start = k;
                                    while k < end && is_ws_u16(text[k]) {
                                        k += 1;
                                    }
                                    if !preserve && !break_nl && break_removed(text, ws_start) {
                                        continue;
                                    }
                                    if preserve {
                                        // …measured where it will SIT: preserved white space may hold a tab,
                                        // whose advance is the gap to the next stop from the block's content
                                        // edge, so the pen this piece starts at is part of its width.
                                        unit += measure_at(run, &text[ws_start..k], band_l!(total) + line_x + pending_w + ow + unit)?;
                                    } else if k < end && !(first && at_line_start) {
                                        // …one space per retained gap; a TRAILING collapsible space hangs outside
                                        // the run, so it is no part of what has to fit.
                                        unit += space_w;
                                        if first {
                                            lead = space_w;
                                        }
                                    }
                                } else {
                                    let w_start = k;
                                    while k < end && !is_ws_u16(text[k]) {
                                        k += 1;
                                    }
                                    unit += measure_word(run, &text[w_start..k])?;
                                }
                                first = false;
                            }
                            if k == text.len() {
                                goes_on = true;
                                tail = glued_on!(line_x + pending_w + ow + unit);
                                unit += tail;
                            }
                        } else if breaks {
                            // A run of nothing but a collapsible space goes with what is glued to it, and asks for nothing
                            // where nothing is.
                            if !asked {
                                let (end, space) = before_space!(space_w);
                                pending_w = end - line_x;
                                unit = glued!(ri, After::Nothing, Some(space), end + ow);
                            }
                            unit_fits = true;
                        }
                        if breaks && (has_body || unit > 0.0) && no_room!(line_x + pending_w + ow + unit, room, ri, 0) {
                            // The collapsed space still pending goes down first, as a HANG: it counts as placed
                            // where the flow met it, and that placement ends any run of preserved spaces before
                            // it — dropped with the line instead, the wrapped line would be aligned as if they
                            // still hung (28.8 where Chrome says 19.2).
                            place_pending_space!();
                            take_break!();
                            pending_space = None;
                            (after, opens) = (After::Nothing, false);
                            if restyled!() {
                                continue;
                            }
                            unit -= lead;
                            if goes_on && float_waits!() {
                                unit -= tail;
                                unit += glued_on!(line_x + unplaced(&open) + unit);
                            }
                        }
                        // …and a line still too narrow for the whole unit DROPS below the float instead (asked
                        // of the whole run plus the pending open edges, and not of its first word — a `nowrap`
                        // span beside a float goes under it, not through it). Asked of the line the unit LANDS on.
                        if has_body && outer_wraps {
                            drop_below_floats!(unit + unplaced(&open));
                            restyled!();
                        }
                    }
                    break;
                }
                // Asked ONCE per run so the per-word scans below are skipped outright on the runs that hold
                // neither — almost all of them (these are per word of every line layout).
                let run_has_wide = text.iter().any(|&u| is_wide_unit(u));
                let run_has_cut = text.iter().any(|&u| is_cut_unit(u));
                let run_has_shy = text.contains(&SOFT_HYPHEN);
                let mut i = 0;
                // (…the rest of a word the first line ends before or in, from `$at` on, on the next)
                macro_rules! go_on_restyled {
                    ($line:lifetime, $at:expr) => {{
                        if restyled!() {
                            (after, opens) = (After::Nothing, false);
                            i = $at;
                            continue $line;
                        }
                    }};
                }
                'text: while i < text.len() {
                    if is_ws_u16(text[i]) {
                        if preserve {
                            // pre / pre-wrap: every space is a REAL advance (kept, not collapsed); a newline
                            // forces a break; a tab / other control is not modelled. Under pre-wrap a preserved
                            // space is ALSO a soft-wrap opportunity — carried as a zero-width `pending_space` so
                            // the word branch may break before the next word (the space itself already advanced
                            // the line and hangs at a wrap). Leading whitespace is KEPT (code indentation).
                            while i < text.len() && is_ws_u16(text[i]) {
                                match text[i] {
                                    0x0A => {
                                        // A preserved newline ends this line with the open edges FLUSHED onto
                                        // it: they go down here, and the
                                        // line becomes a PLACED one, so its `text-align` moves what sits on it
                                        // — a marker waiting on one of those edges included.
                                        settle_pending_oofs!();
                                        // (…after a collapsed space still pending, which counts as placed where
                                        // the flow met it — as at a `<br>`.)
                                        place_pending_space!();
                                        flush_open_edges!();
                                        hold_empty_line!();
                                        note_newline!(ri, i);
                                        if i + 1 == text.len() {
                                            forced_break = Some((ri, 0));
                                            i += 1;
                                            break;
                                        }
                                        break_line!(ri, i + 1); // newline → forced break
                                        restyled!();
                                        body_started = false; // …and the next segment is a placement of its own
                                        // …and the SEGMENT it opens drops below a float as one unit, exactly
                                        // as the first did: every segment asks, not only the run's first.
                                        if no_wrap && outer_wraps && !floats.borrow().is_empty() {
                                            let from = i + 1;
                                            let seg_end = text[from..]
                                                .iter()
                                                .position(|&u| u == 0x0A)
                                                .map_or(text.len(), |p| from + p);
                                            // (no open edge can be pending here — the flush above emptied the
                                            // stack and nothing opens between a newline and the segment it
                                            // starts — so the unit is the segment alone)
                                            if seg_end > from {
                                                let seg_w = measure_at(run, &text[from..seg_end], band_l!(total) + line_x)?;
                                                drop_below_floats!(seg_w);
                                            }
                                        }
                                    }
                                    // …and a preserved TAB is the same placement with a different advance: the
                                    // gap from the pen to the next stop rather than a width of its own. So it
                                    // joins this arm rather than having one, and the advance is taken below,
                                    // once the pen is where the tab actually starts.
                                    0x20 | 0x09 => {
                                        // A preserved space is content on the line: it grows the line box by its
                                        // run's metrics as a word would (a lone space in a larger font is a fragment
                                        // there). It is a placement like any other run's,
                                        // so the open edges are PLACED before it — and a marker waiting on one
                                        // settles here, on this line, rather than wherever the next word lands.
                                        // (…one that breaks goes on a line it fits: after another or an ideographic one, after an atomic or a `<wbr>`
                                        // that gives the opportunity, or by an `overflow-wrap`'s emergency break)
                                        if spaces_break && line_has_content && (pending_space.is_some_and(|p| p.breaks) || opens || pending_space.is_none() && word_mode(run) >= 2) {
                                            let ow = unplaced(&open);
                                            let (end, _) = before_space!(0.0);
                                            let waits = pending_space.map_or(0.0, |p| p.w);
                                            let adv = measure_at(run, &text[i..i + 1], band_l!(total) + end + waits + ow)?;
                                            // (…with the edges of the inline boxes it ends)
                                            let ended = if i + 1 == text.len() { &runs[ri + 1..] } else { &[] };
                                            let closing: f64 = ended.iter().take_while(|r| r.kind == RUN_CLOSE).map(|r| {
                                                let ib = inline_box(r.font as usize).resolved(content_w, pct_h).oriented(bidi.is_some());
                                                if ib.clone { 0.0 } else { ib.right + ib.mr } // (…a cloned one's the band leaves out)
                                            }).sum();
                                            if overflows(line_x + waits + ow + adv + closing, band_w!(total)) {
                                                place_pending_space!();
                                                take_break!();
                                                pending_space = None;
                                                restyled!();
                                            }
                                        }
                                        settle_pending_oofs!();
                                        line_has_content = true; // the space itself is content on this line
                                        line_placed = true;
                                        // A COLLAPSED space still waiting from an earlier run is placed first —
                                        // it counts as placed where the flow met it, and a preserved space is a
                                        // placement like any other, so it does not swallow the one before it.
                                        // BEFORE the open edges, which went down after it there: the gap it
                                        // leaves and the edge's fragment both start where the space ends.
                                        if let Some(ps) = pending_space.take() {
                                            let (w, extent) = (ps.w, ps.extent);
                                            if ps.sep && !ps.placed {
                                                line_gaps.space(band_l!(total) + line_x, ps.justify); // (a placed one noted it)
                                            }
                                            line_x += w;
                                            grow!(extent);
                                            // (…between two runs of preserved ones, one of those that hang)
                                            if hang_pre > 0.0 {
                                                hang_pre += w;
                                            }
                                        }
                                        flush_open_edges!();
                                        // The separators an earlier non-wrapping run ENDED in become gaps where
                                        // THIS run is placed WHOLE — a `pre` run is a content placement, which
                                        // flushes the tail it follows — and stay held past a wrapping run's
                                        // preserved spaces, which are white space and not content.
                                        if no_wrap && !body_started {
                                            line_gaps.settle();
                                            body_started = true;
                                        }
                                        // Measured HERE, after the waiting space and the open edges have moved
                                        // the pen: a tab's advance is the gap to the next stop from the block's
                                        // content edge, and everything placed before it on this line is part of
                                        // where it stands.
                                        let adv = if text[i] == 0x09 {
                                            measure_at(run, &text[i..i + 1], band_l!(total) + line_x)?
                                        } else {
                                            space_w
                                        };
                                        // …a justification gap of its own — held back while the run is placed
                                        // WHOLE, where the separators it ENDS in are the line's end until
                                        // something follows them (`LineGaps::held`).
                                        if line_gaps.is_on() {
                                            // (…as a tab a `break-spaces` line ends in is: Chrome and Firefox)
                                            if no_wrap || spaces_break && text[i] == 0x09 {
                                                line_gaps.hold_space(band_l!(total) + line_x, run.justify);
                                            } else {
                                                if spaces_break {
                                                    line_gaps.settle();
                                                }
                                                if hang_pre == 0.0 {
                                                    pre_gap = Some(line_gaps.len());
                                                }
                                                line_gaps.space_piece(band_l!(total) + line_x, run.justify);
                                            }
                                        }
                                        let (at, to) = advance!(adv);
                                        if spaces_break {
                                            note_text!(ri, i, i + 1, at, adv, open.last().map(|o| o.frag));
                                        } else {
                                            note_white!(ri, i, i + 1, at, to);
                                        }
                                        drop_hangs!(false);
                                        note_open!(at, to, false);
                                        if let Some(o) = open.last() {
                                            frags[o.frag].direct_line = line_no + 1; // (…preserved white space is text)
                                        }
                                        hang = 0.0;
                                        hang_gap = None;              // …and it is not a COLLAPSED hang any more
                                        if no_wrap || spaces_break {
                                            // A `pre` run is placed WHOLE, as content: its spaces are on the
                                            // line, never hanging off it (only a WRAPPING run's preserved spaces
                                            // seed that hang). It still ENDS a `pre-wrap` hang before it.
                                            hang_pre = 0.0;
                                        } else {
                                            hang_pre += adv;
                                            wide_hang = false;
                                        }
                                        grow!(Extent { hung, asc: run.asc, desc: run.line_height - run.asc });
                                        // …and it REPLACES whatever opportunity the text before it left, just
                                        // as a collapsed space does: ANY trailing white space supersedes it —
                                        // a break where the run wraps, a hard barrier where it does not. A
                                        // `pre` run leaving none at all would let a hyphen, a wide character or
                                        // an atomic on the far side of it open the line. Zero width, because
                                        // the advance is already on the line.
                                        shy_pending = None;
                                        (after, opens) = (After::Nothing, false);
                                        pending_space = Some(PendingSpace { w: 0.0, extent: Extent { hung, asc: run.asc, desc: run.line_height - run.asc }, breaks: !no_wrap, sep: false, placed: false, justify: run.justify });
                                    }
                                    _ => return None, // \r / \f — not modelled
                                }
                                i += 1;
                            }
                        } else {
                            // collapse (normal / nowrap / pre-line): consume the whitespace run. Under pre-line
                            // each NEWLINE it holds forces a break (spaces around it collapse away); otherwise the
                            // run collapses to a single break-space. A run of N newlines makes N breaks (blank
                            // lines), so count them.
                            let run_start = i;
                            let mut nl = 0u32;
                            // …and whether any of it comes BEFORE the first newline: that much is a collapsible
                            // space on the line the newline ends, placed there like any other (its first
                            // `\n`-segment) and then eaten by the break — so an empty inline box holding
                            // ` \n ` has a line record there, and hangs from that line's baseline.
                            let spaces_first = if break_nl { text[i] != 0x0A } else { !break_removed(text, i) };
                            while i < text.len() && is_ws_u16(text[i]) {
                                if text[i] == 0x0A {
                                    nl += 1;
                                }
                                i += 1;
                            }
                            if spaces_first {
                                collapse_space!(run_start, i);
                            } else if !break_nl {
                                // (…removed, and what is either side of it side by side)
                                opens = after.breaks_before(&text[i..], within, strictness(run), if run_start == 0 { boundary } else { !no_wrap });
                            }
                            if break_nl && nl > 0 {
                                // …and a `pre-line` newline ends its line the same way a preserved one does,
                                // with the open edges on it — whitespace-only run or not (Chrome breaks for
                                // both). Unconditionally: a marker waiting on an open edge would otherwise
                                // settle on the line AFTER the break
                                // (`<span style="padding-left:6px"><i abspos></i>\n<span>y</span></span>` puts
                                // it at y 0 in Chrome, not 22).
                                settle_pending_oofs!();
                                place_pending_space!();
                                flush_open_edges!();
                                let mut at = (run_start..i).filter(|&k| text[k] == 0x0A);
                                for _ in 1..nl {
                                    hold_empty_line!();
                                    note_newline!(ri, at.next().unwrap_or(i));
                                    break_line!(ri, i);
                                    restyled!();
                                    flush_open_edges!(); // (…of the boxes that take theirs on every line)
                                }
                                hold_empty_line!();
                                note_newline!(ri, at.next().unwrap_or(i));
                                if i == text.len() {
                                    forced_break = Some((ri, 0));
                                } else {
                                    break_line!(ri, i);
                                    restyled!();
                                }
                            }
                        }
                    } else {
                        let start = i;
                        while i < text.len() && !is_ws_u16(text[i]) {
                            i += 1;
                        }
                        let word = &text[start..i];
                        turn_wide_hang!(start);
                        // A WORD holds no tab: the tokenizer splits on white space and a tab is white space.
                        // So it is measured with no pen (`measure_word`), and so are the pieces it splits into.
                        let width = measure_word(run, word)?;
                        // `space_before` is the ADVANCE that is waiting; `space_breaks` is whether it opens a
                        // line here, which is the mode of the run that queued it.
                        let (space_before, sw, space_extent, space_breaks, space_sep, space_placed, space_justify) = match pending_space.take() {
                            Some(p) => (true, p.w, p.extent, p.breaks, p.sep, p.placed, p.justify),
                            None => (false, 0.0, NO_EXTENT, false, false, false, Justify::Auto),
                        };
                        let inside_body = std::mem::take(&mut body_space) && space_sep && !space_placed;
                        // A word glued to the previous one across a run boundary — no space between, a mixed-font
                        // word like `foo<b>bar</b>` or `H<sub>2</sub>O` where the edgeless inline emits no
                        // OPEN/CLOSE run to split the fonts — has `space_before` false, so the break-before test
                        // below already skips it: it places right after the leading segment, glued — a mid-word run boundary
                        // is never a line-break opportunity (CSS Text: no break within a word), and the unit's leading word
                        // is fit-tested with all of it (`glued_width`).
                        // The collapsed space lands on the line as a fragment of ITS run — a whitespace-only inline in
                        // a larger font grows the line it sits on (Chrome: 47 for `a<span style="font-size:40px"> </span>b`
                        // in a 16px block). It grows the line only where the space STAYS, so the growth is applied once
                        // the line the space sits on is settled. (KNOWN GAP: a space the wrap drops grows nothing here,
                        // where Chrome grows the line for any fragment on it — see the native_layout_text spec.)
                        let space_on_line = space_before && line_placed;
                        if space_on_line {
                            // …an OPPORTUNITY is no gap: what is asked is what the pending space IS, not what it
                            // measures (see `PendingSpace`). The two coincide at every producer today — nothing
                            // queues a non-zero opportunity — which is exactly why reading the width looked like
                            // asking the question. (Hanging after preserved ones, under pre-wrap: all of them hang.)
                            // …and one INSIDE a run placed whole is a separator of its body, held like the others.
                            if inside_body {
                                // (…the body's FIRST piece where it leads it: what was held back before the run is
                                // flushed then, and not with the space's own gap.)
                                if !body_started {
                                    line_gaps.settle();
                                    body_started = true;
                                }
                                line_gaps.hold_space(band_l!(total) + line_x, space_justify);
                                hang_space!(false, sw, space_justify);
                            } else {
                                hang_space!(space_sep && !space_placed, sw, space_justify);
                            }
                        }
                        // IN-WORD BREAKING (`overflow-wrap: break-word|anywhere` / `word-break: break-all`): a word
                        // WIDER THAN THE BAND may break between characters (a word that fits the band stays atomic
                        // and takes the normal path below, so it only ever soft-wraps as a whole). `wrap_mode` rides
                        // the run's otherwise-unused `metric` slot: 1 = break-all (fill the current line), 2 =
                        // break-word / 3 = anywhere (the over-long word moves to a FRESH line first, then breaks —
                        // alike in the flow; they differ only for the min-content measure, `text_intrinsic`), and 4 /
                        // 5 = break-all WITH break-word / anywhere, which fills the line by break-all's rules and keeps
                        // the overflow-wrap's emergency break for a unit those rules glue wider than the band.
                        // A WIDE character takes the same loop by a different door (below), so this is
                        // `break_unit_len` either way — one unit per code point under a per-character mode, wide
                        // characters as units of their own otherwise.
                        let wrap_mode = word_mode(run);
                        let (break_all, units) = (breaks_all(run), Units::of(run));
                        // A word holding a WIDE character always breaks into units — it is not a question of
                        // room, the character IS the opportunity — where an in-word Latin break is offered only
                        // to a word too wide for the band. A piece holding a wide character is cut into its wide
                        // units, and per character under `break-all` alone; what is between two of them, where
                        // that is wider than the band itself (`cut_to`).
                        // (…but one `keep-all` leaves whole, a word like any other)
                        let whole = || units.keep_all && !text[start..i].iter().any(|&u| units.ends_at(u.into())) && break_unit_len(text, start, i, false, false, units) == i - start;
                        let has_wide = run_has_wide && text[start..i].iter().any(|&u| is_wide_unit(u)) && !whole();
                        // …and a HYPHEN or dash inside the word, or a zero-width or fixed-width space, is an opportunity of its
                        // own, whatever the room (§UAX #14): `well-known` is two PIECES wherever it sits, so the word takes the unit
                        // loop below and each piece is fit-tested against the room that is left — which is how a
                        // hyphenated word breaks at its hyphen instead of moving whole. Not under `nowrap`, which
                        // soft-wraps nowhere.
                        // Nor under `word-break: break-all`, where it is one between two characters like any other.
                        let word_cut = run_has_cut && !break_all && cuts_word(text, start, i, units.strictness);
                        // …and a SOFT hyphen likewise (`piece_end` cuts after one), whose piece shows a hyphen
                        // only where the line breaks at it (below).
                        let word_shy = run_has_shy && text[start..i].contains(&SOFT_HYPHEN);
                        // The band this word's units are cut against — `None` where the word has no units at
                        // all, which is most words and skips the float-list walk `band_w` does. (Not under an
                        // in-word mode: a container that declares one — Discourse's `.cooked` and Forem's article
                        // body do — asks the band of every word.) Read ONCE for the whole word, as the band its
                        // units are cut against; the line's own fit tests below stay live, following the band
                        // down past a float the word drops below.
                        // …and under `word-break: break-all` a word the line has no ROOM left for is cut too, though
                        // it fits the band: every boundary between its characters is an ordinary opportunity, so it
                        // fills the line it is on rather than moving whole (Chrome: `aa bbbc` in 50px is "aa bb" /
                        // "bc"). That holds for a word GLUED to the text before it across a run boundary
                        // (`ab<b>cd</b>ef`) — no space, no atomic, no hyphen the text before ended in
                        // (`glued_break`) — which is the same word, so the boundary is an opportunity like any
                        // other between two of its characters (Chrome: `ab<b>cd</b>ef` in 20px is three lines)… unless
                        // the punctuation there forbids one (`abc<b>.</b>` keeps the `.` on the line with the `c`).
                        // The room is what is left after the edges the word opens, as the unit loop asks it. (Not
                        // under `anywhere` / `break-word`, whose in-word breaks are a last resort — but for a word glued to
                        // the text before it, whose head an earlier opportunity took down with the rest of it (`glued!`): what
                        // is left of the line is what the whole is cut in, to the first opportunity inside this part.)
                        // (The band is read once for both questions: `band_w` walks the float list.)
                        let band = (!no_wrap && (has_wide || word_cut || word_shy || wrap_mode != 0)).then(|| band_w!(total));
                        // (…a word cut between its characters with what is glued to its last one, in the runs after it — or, under
                        // break-all, the `break-spaces` space after it, which only an emergency break falls before: an
                        // `overflow-wrap`'s, taken there and not in a word that fits. Chrome and Firefox)
                        // (…but for one after an ideographic space, which may break before it)
                        let space_after = if spaces_break && units.strictness != Strictness::Anywhere && i < text.len() && text[i] != 0x0A { space_w } else { 0.0 };
                        let glued_tail = if units.ends_at(text[i - 1].into()) {
                            0.0
                        } else if i == text.len() && !no_wrap && wrap_mode != 0 {
                            glued!(ri, after.text(&text[..i], within, !no_wrap), None, line_x + unplaced(&open) + width, !break_all)
                        } else if break_all {
                            space_after
                        } else {
                            0.0
                        };
                        let glued_on = !space_before && !opens;
                        let fills = line_has_content
                            && (break_all || wrap_mode != 0 && glued_on)
                            && match band {
                                Some(b) => no_room!(line_x + unplaced(&open) + width + glued_tail, b, ri, start),
                                None => false,
                            };
                        // (…where break-all's rules glue it, or its boundary does not wrap, an `overflow-wrap` breaks it all the same,
                        // the two having no line that holds them; an ideographic space hangs)
                        let glued_break = fills && glued_on && (!break_all || wrap_mode >= 4) && text[start] != IDEOGRAPHIC_SPACE;
                        // (…less the edges a fresh line opens with)
                        let split_band = band.map(|b| b - cloned.get()[0]).filter(|&a| has_wide || word_cut || word_shy || fills || overflows(unplaced(&open) + width + glued_tail, a));
                        if let Some(avail) = split_band {
                            // The over-long word's break opportunity before it (a space / atomic) is what `first`
                            // and the loop's fit tests act on; capture it before the fresh-line break clears the
                            // line.
                            let preceded = space_breaks || opens || glued_break;
                            // (…a `break-all` word cut between its characters wherever the line has no room for all of it)
                            let over = fills || overflows(unplaced(&open) + width + glued_tail, avail);
                            // The space before the word stays on the line it hangs from — unless a fresh line is
                            // taken below before anything is placed, which drops it with the line it closes.
                            let mut space_pending = space_on_line;
                            let mut u = start;
                            let mut first = true;
                            while u < i {
                                // The word's next PIECE — `well-`, then `known`; the whole word where nothing
                                // cuts it. The PIECE is what the fit question is asked of: a per-character
                                // mode cuts inside one only where that piece alone does not fit the band, which is
                                // how `super-cali-fragilistic` breaks at its hyphens and only `fragilistic` breaks
                                // between characters under `overflow-wrap`.
                                let pend = if word_cut || word_shy { piece_end(text, u, i, break_all, units.strictness) } else { i };
                                let piece_wide = has_wide && text[u..pend].iter().any(|&c| is_wide_unit(c));
                                let piece_w = if u == start && pend == i { width } else { measure_word(run, &text[u..pend])? };
                                let tail_w = if pend == i { glued_tail } else { 0.0 };
                                let per_char = if break_all { over } else { wrap_mode != 0 && !piece_wide && (fills && first || overflows(unplaced(&open) + piece_w + tail_w, avail)) };
                                // break-word / anywhere first move a piece they must cut to a fresh line, where a
                                // break opportunity sits — exactly the normal break-before condition, which the
                                // over-long piece always satisfies. break-all takes no fresh line: it fills the
                                // line it is on.
                                if per_char && !break_all && (may_end!()) && (!first || preceded && !glued_break) {
                                    take_break!();
                                    go_on_restyled!('text, u);
                                    space_pending = false; // dropped with the line it closed
                                }
                                // (…a soft hyphen ENDING the piece is no unit of its own: it rides the piece's last one,
                                // which is the unit that decides the hyphen — cut per character, the SHY alone would be
                                // a zero-wide unit deciding the hyphen in the 'b' of `ab&shy;cd`'s stead.)
                                let tail = if word_shy { trailing_shys(&text[u..pend]) } else { 0 };
                                let cut_end = if tail > 0 && pend - u > tail { pend - tail } else { pend };
                                // (…where an emergency break cut a glued unit, up to the end of what it cut.)
                                let glued_unit = if first && glued_break && break_all { break_unit_len(text, u, pend, true, false, units) } else { 0 };
                                let (mut emergency_end, mut cut_to) = (u + glued_unit, u);
                                while u < pend {
                                    turn_wide_hang!(u);
                                    let per_char = per_char || u < cut_to;
                                    let mut ulen = break_unit_len(text, u, cut_end.max(u + 1), per_char, per_char && (!break_all || u < emergency_end), units);
                                    if u + ulen == cut_end && cut_end < pend {
                                        ulen = pend - u;
                                    }
                                    let mut cw = measure_word(run, &text[u..u + ulen])?;
                                    // (…and where break-all's rules glue a unit wider than the band, a declared
                                    // `overflow-wrap` still breaks it, between grapheme clusters: `.......` in 30px is
                                    // three lines under `break-all` + `anywhere`, one overflowing under break-all alone.
                                    // An emergency break is taken only where the line has no other, so the unit first
                                    // takes the ordinary one before it, to a fresh line — `ab.......` in 30px is "a" /
                                    // "b.." / "..." / ".." in Chrome, the `b` glued to the dots.)
                                    if per_char && wrap_mode >= 4 && u >= emergency_end && overflows(cw, avail) {
                                        emergency_end = u + ulen;
                                        if (may_end!()) && (!first || preceded) {
                                            take_break!();
                                            go_on_restyled!('text, u);
                                            space_pending = false;
                                        }
                                        ulen = break_unit_len(text, u, cut_end.max(u + 1), true, true, units);
                                        cw = measure_word(run, &text[u..u + ulen])?;
                                    }
                                    let past_end = if !spaces_break && text[u + ulen - 1] == IDEOGRAPHIC_SPACE { ideographic_spaces(run, &text[u..u + ulen])? } else { 0.0 };
                                    // (…and a part of a word with a wide character in it is cut so where it is wider, with the edges beside it)
                                    let beside = unplaced(&open) + if u + ulen == i { tail_w } else { 0.0 };
                                    if !per_char && wrap_mode != 0 && ulen > 1 && overflows(beside + cw - past_end, avail) {
                                        cut_to = u + ulen;
                                        if !break_all && (may_end!()) && (!first || preceded && !glued_break) {
                                            take_break!();
                                            go_on_restyled!('text, u);
                                            space_pending = false;
                                        }
                                        continue;
                                    }
                                    let ow_now = unplaced(&open);
                                    let ends_glued = u + ulen == text.len() && !units.ends_at(text[text.len() - 1].into()) && !(break_all || per_char);
                                    let mut glued = match u + ulen == text.len() {
                                        true if ends_glued => glued!(ri, after.text(text, within, !no_wrap), None, line_x + ow_now + cw),
                                        _ if units.ends_at(text[u + ulen - 1].into()) => 0.0,
                                        true => glued_tail,
                                        // (…which takes no mark along that no line starts with)
                                        false if u + ulen == i && (break_all || !per_char && !(u > start && glues_after(text, u, units.strictness))) => space_after,
                                        false => 0.0,
                                    };
                                    // A unit boundary is always an opportunity (`u > start`); the first unit breaks only
                                    // where one already preceded the word (a space / atomic / line start).
                                    let may_break = !first || preceded || !line_has_content;
                                    // A SOFT hyphen's piece (its last unit) shows the hyphen only where the line breaks
                                    // at it: it goes plain where the next unit fits beside it, takes the hyphen where
                                    // that leaves room for it, and where neither fits the line ends BEFORE it — at the
                                    // previous soft hyphen, whose hyphen shows after all (`take_break!`), or at the
                                    // space — and the choice is made again on the fresh line, hyphen and all even where
                                    // that overflows ("aaaabbb\u00ADcc" in 60px is "aaaabbb-" / "cc"). Decided on the
                                    // band the piece LANDS on (an empty line too narrow for it drops first).
                                    // (…and none where the line may break before it all the same, after an ideographic space of a
                                    // `break-spaces` text)
                                    let shy_unit = word_shy && u + ulen == pend && text[pend - 1] == SOFT_HYPHEN && !(cut_end > u && units.ends_at(text[cut_end - 1].into()));
                                    let mut hyphen = None;
                                    // (…one that ends the text no opportunity where the next starts with what glues to it: how
                                    // wide that is)
                                    let mut held = None;
                                    let broke = if shy_unit {
                                        let hy = soft_hyphen_width(run)?;
                                        if i == text.len() && pend == i && next_glues(&now[ri + 1..], &now_texts[ri + 1..], SOFT_HYPHEN) {
                                            held = Some(glued!(ri, after.text(&[SOFT_HYPHEN], within, !no_wrap), None, line_x + ow_now + cw));
                                        }
                                        let next_w = if pend < i {
                                            let npend = piece_end(text, pend, i, break_all, units.strictness);
                                            let n_wide = has_wide && text[pend..npend].iter().any(|&c| is_wide_unit(c));
                                            let npw = measure_word(run, &text[pend..npend])?;
                                            let n_per = if break_all { over } else { wrap_mode != 0 && !n_wide && overflows(npw, avail) };
                                            let mut nlen = break_unit_len(text, pend, npend, n_per, !break_all, units);
                                            let mut nw = measure_word(run, &text[pend..pend + nlen])?;
                                            if n_per && wrap_mode >= 4 && overflows(nw, avail) {
                                                nlen = break_unit_len(text, pend, npend, true, true, units);
                                                nw = measure_word(run, &text[pend..pend + nlen])?;
                                            }
                                            nw
                                        } else if let Some(held) = held {
                                            held
                                        } else if i == text.len() {
                                            glued!(ri, After::Nothing, None, line_x + ow_now + cw)
                                        } else {
                                            0.0
                                        };
                                        if outer_wraps {
                                            drop_below_floats!(cw + ow_now);
                                            go_on_restyled!('text, u);
                                        }
                                        let mut pen = line_x + unplaced(&open) + cw;
                                        let broke = (may_end!()) && may_break && no_room!(pen + next_w, band_w!(total), ri, u) && (held.is_some() || overflows(pen + hy, band_w!(total)));
                                        if broke {
                                            take_break!();
                                            go_on_restyled!('text, u);
                                            if outer_wraps {
                                                drop_below_floats!(cw + unplaced(&open));
                                            }
                                            pen = line_x + unplaced(&open) + cw;
                                        }
                                        if pend < i && overflows(pen + next_w, band_w!(total)) {
                                            hyphen = Some(hy);
                                        }
                                        broke
                                    } else {
                                        // (…an ideographic space alone hangs with the preserved ones before it)
                                        let hanging = if cw == past_end { hang_pre } else { 0.0 };
                                        let broke = (may_end!()) && may_break && no_room!(line_x + ow_now + cw - past_end - hanging + glued, band_w!(total), ri, u);
                                        if broke {
                                            take_break!();
                                            go_on_restyled!('text, u);
                                            if ends_glued && float_waits!() {
                                                glued = glued!(ri, after.text(text, within, !no_wrap), None, line_x + unplaced(&open) + cw);
                                            }
                                        }
                                        broke
                                    };
                                    // The pending space's line is settled only once the first unit is placed on it or
                                    // wraps away from it: a space the wrap DROPS grows nothing, so the metrics are
                                    // applied after the break test, never before it.
                                    if space_pending {
                                        if !broke {
                                            grow!(space_extent);
                                        }
                                        space_pending = false;
                                    }
                                    // An empty line still too narrow for even one character drops below the float — where the block's lines
                                    // wrap at all (`outer_wraps`): a `nowrap` block's never drops, a wrapping run in it included.
                                    if outer_wraps {
                                        drop_below_floats!(cw + glued + unplaced(&open));
                                        go_on_restyled!('text, u);
                                    }
                                    settle_pending_oofs!();
                                    flush_open_edges!();
                                    line_gaps.settle();
                                    // (…the piece's own text, a soft hyphen it ends in left out: zero-wide and no content,
                                    // it must not make an NBSP before it an inner gap.)
                                    let gap_end = u + ulen - trailing_shys(&text[u..u + ulen]);
                                    line_gaps.word(run, text, u, gap_end, band_l!(total) + line_x)?;
                                    let (at, to) = advance!(cw);
                                    if gap_end > u {
                                        note_text!(ri, u, gap_end, at, cw, open.last().map(|o| o.frag));
                                    }
                                    drop_hangs!(false);
                                    note_open!(at, to, false);
                                    hang = 0.0;
                                    hang_gap = None;
                                    // (…the ideographic spaces it ends in hang as preserved ones do)
                                    if past_end == 0.0 || cw != past_end {
                                        hang_pre = 0.0;
                                    }
                                    if past_end > 0.0 && hang_pre == 0.0 {
                                        pre_gap = Some(line_gaps.solid);
                                    }
                                    hang_pre += past_end;
                                    wide_hang = past_end > 0.0;
                                    let (asc, desc) = text_extent(run, &text[u..gap_end]);
                                    grow!(Extent { hung, asc, desc });
                                    line_has_content = true;
                                    line_placed = true;
                                    taller!(line_asc + line_desc);
                                    first = false;
                                    // …and the soft hyphen's own piece where it shows, as in Chrome (a fragment of its
                                    // own: `getClientRects` counts it); where it does not, it waits for the next break.
                                    if let Some(hy) = hyphen {
                                        line_gaps.settle(); // (…content, which makes an NBSP held before it a gap)
                                        let (at, to) = advance!(hy);
                                        note_text!(ri, pend, pend, at, hy, open.last().map(|o| o.frag));
                                        note_open!(at, to, false);
                                        shy_pending = None;
                                    } else {
                                        shy_pending = if shy_unit && held.is_none() {
                                            Some(PendingHyphen { w: soft_hyphen_width(run)?, frags: open.iter().map(|o| o.frag).collect(), run: ri, at: pend })
                                        } else {
                                            None
                                        };
                                    }
                                    u += ulen;
                                }
                            }
                            // …and what this word leaves behind, the soft hyphen that ends its last piece included, whose hyphen
                            // waits for whatever comes next — a space (which clears it) or the next run. (An ideographic space of a
                            // `break-spaces` text leaves what any space of it does, on the line itself.)
                            (after, opens) = (after.text(&text[..i], within, !no_wrap), false);
                            if units.ends_at(text[i - 1].into()) {
                                after = After::Nothing;
                                pending_space = Some(PendingSpace { w: 0.0, extent: Extent { hung, asc: run.asc, desc: run.line_height - run.asc }, breaks: true, sep: false, placed: false, justify: run.justify });
                            }
                        } else {
                            let ow = unplaced(&open);
                            // A break opportunity precedes this word at a collapsed space OR right after an atomic —
                            // but `white-space: nowrap` never SOFT-wraps (only <br>), so the line grows past the band.
                            let mut broke = false;
                            // (No `is_wide_unit(text[start])` here: under a wrapping mode a wide-bearing word took
                            // the unit loop above, and under `nowrap` — the one way one reaches this branch — the
                            // line never soft-wraps at all, so the whole test is moot.)
                            let may_break = space_breaks || opens;
                            // (…asked of the whole unit, where the word goes on in the runs after it)
                            let decides = !no_wrap && if may_end!() { may_break } else { !floats.borrow().is_empty() };
                            macro_rules! tail {
                                ($ow:expr) => {
                                    if break_all { glued_tail } else if decides && i == text.len() { glued!(ri, after.text(&text[..i], within, !no_wrap), None, line_x + $ow + width) } else { space_after }
                                };
                            }
                            let mut width_glued = width + tail!(ow);
                            if !no_wrap && (may_end!()) && may_break && no_room!(line_x + ow + width_glued, band_w!(total), ri, start) {
                                take_break!(); // break: close the line (the hanging space is dropped)
                                go_on_restyled!('text, start);
                                broke = true;
                                if float_waits!() {
                                    width_glued = width + tail!(unplaced(&open));
                                }
                            }
                            // An empty line whose first word won't fit the band drops below the float squeezing
                            // it (§9.5, "if a shortened line box is too small…"), growing the block by the gap. A
                            // `nowrap` line is NOT shortened by a float and never drops — it overlaps it on one line,
                            // so skip this too: a run that does not wrap, or any in a block whose lines do not (Chrome
                            // and Firefox keep a `white-space: normal` span's word in a `nowrap` block beside the float).
                            if !no_wrap && outer_wraps {
                                drop_below_floats!(width_glued + unplaced(&open));
                                go_on_restyled!('text, start);
                            }
                            // Flush the still-open edges onto this line (once), then place the word.
                            settle_pending_oofs!();
                            flush_open_edges!();
                            // (…a later piece of a run placed whole flushes at its first non-separator, below.)
                            if !(no_wrap && body_started) {
                                line_gaps.settle();
                            }
                            line_gaps.word(run, text, start, i, band_l!(total) + line_x)?;
                            body_started = true;
                            let (at, to) = advance!(width);
                            note_text!(ri, start, i, at, width, open.last().map(|o| o.frag));
                            drop_hangs!(false);
                            note_open!(at, to, false);
                            hang = 0.0;
                            hang_gap = None;
                            hang_pre = 0.0;
                            let (asc, desc) = text_extent(run, &text[start..i]);
                            grow!(Extent { hung, asc, desc });
                            line_has_content = true;
                            line_placed = true;
                            taller!(line_asc + line_desc);
                            (after, opens) = (after.text(&text[..i], within, !no_wrap), false);
                            shy_pending = None;
                            if space_on_line && !broke {
                                grow!(space_extent); // the space stayed: its run's metrics grow the line
                            }
                        }
                    }
                }
            }
            RUN_ATOMIC => {
                // A single box on the line — placed like an unbreakable word of width `metric`, growing the
                // line box by its own ascent / descent. It may break BEFORE it here, and it leaves `After::Atomic`, so
                // the NEXT box may break before itself too — each where the `white-space` that governs that side
                // lets it (below, and `After::breaks_before`). A space that is NOT an opportunity does not
                // become one by having an atomic after it: a non-wrapping run's trailing space leaves a HARD
                // barrier (`breaks: false`), and the atomic honours it.
                unit_fits = false;
                // (…a ruby's base the text the line breaks beside, as if it were on the line itself: CSS Ruby 1 §3.5)
                let (base, spaced) = ruby::base_text(&run_texts[ri]);
                // (…without the space a ruby's base ends in, which comes after it as any other does)
                let space_after = if spaced { run.ws } else { 0.0 };
                let mut width = run.metric - space_after;
                let ends_in = base.map_or(After::Atomic, |text| After::Nothing.text(text, Within::Nowhere, false));
                let (space_before, sw, space_extent, space_breaks, space_sep, space_placed, space_justify) = match pending_space.take() {
                    Some(p) => (true, p.w, p.extent, p.breaks, p.sep, p.placed, p.justify),
                    None => (false, 0.0, NO_EXTENT, false, false, false, Justify::Auto),
                };
                let space_is_hard = space_before && !space_breaks;
                let space_on_line = space_before && line_placed;
                let mut broke = false;
                if space_on_line {
                    hang_space!(space_sep && !space_placed, sw, space_justify); // …an OPPORTUNITY is no gap (see `PendingSpace`)
                }
                let ow = unplaced(&open);
                // A soft wrap may fall before an atomic at a space before it, whose own box's `white-space` gives
                // that opportunity (CSS Text 3 §5.1), at a `<wbr>` that gave one, or else at the boundary itself — where the `white-space` of the atomic's nearest common
                // ancestor with what precedes it lets one fall (`boundary_wraps!`: Chrome and Firefox keep
                // `xxxx<img>` on one overflowing line in a `nowrap` block, and two images). A HARD barrier, which is
                // what a non-wrapping run's trailing space leaves, gives none.
                let at_boundary = match base {
                    Some(text) => after.breaks_before(text, Within::Nowhere, Strictness::Normal, boundary_wraps!()),
                    None => after.breaks_anyway() || boundary_wraps!(),
                };
                let may_break_here = !space_is_hard && (space_breaks || at_boundary);
                // …and what follows it with no opportunity between — `<span style="white-space:nowrap"><img>Label`
                // — has to fit beside it, and goes with it where it does not (…none after a ruby whose base ends in a space).
                let beside = !spaced && (may_break_here && (may_end!()) || !space_is_hard && outer_wraps);
                let mut glued = if beside { glued!(ri, ends_in, None, line_x + ow + width) } else { 0.0 };
                if may_break_here && (may_end!()) && no_room!(line_x + ow + width + glued, band_w!(total), ri, 0) {
                    take_break!(); // break before the atomic (drop any hanging space)
                    broke = true;
                    // (…on a line of the block's own style, after a styled first one: both as they are there)
                    if !std::ptr::eq(run, &now[ri]) || float_waits!() {
                        run = &now[ri];
                        glued = if beside { glued!(ri, ends_in, None, line_x + unplaced(&open) + width) } else { 0.0 };
                    }
                }
                if space_on_line && !broke {
                    grow!(space_extent); // the space stayed: its run's metrics grow the line
                }
                // An ATOMIC drops the line below a float where the block's lines may wrap at all, as the TEXT arm
                // above does: a no-wrap line never drops (Chrome: a `nowrap` block with a 5px inline-block beside a
                // 90px float of 80 is 60 tall).
                if !space_is_hard && outer_wraps {
                    drop_below_floats!(width + unplaced(&open) + glued);
                    run = &now[ri];
                }
                settle_pending_oofs!();
                flush_open_edges!();
                // (…a ruby's annotation over no text where the line starts)
                let lead = if base.is_some() && !line_has_content { run.ls } else { 0.0 };
                width += lead;
                let (at, to) = advance!(width);
                // …where its margin box starts from there: past that, or, right to left, before the space its base ends in
                let turned = bidi.as_ref().is_some_and(|levels| levels.of(ri, 0) % 2 == 1);
                // …and the separators a preceding non-wrapping run ENDED in are gaps now that this box follows
                // them, so they are flushed BEFORE the count is taken: they precede it in flow order.
                let gaps = line_gaps.ruby(base.filter(|_| run.size > 0.0), run.justify, band_l!(total) + at, band_l!(total) + to)?;
                line_atomics.push(LineAtomic { run: ri, x: at, gaps, item: line_segs.len(), hung, lead: if turned { -space_after } else { lead }, turned });
                if let Some(levels) = &bidi {
                    let (before, after) = levels.around(ri, 0, 1);
                    let level = levels.of(ri, 0);
                    // (…the space a ruby's base ends in is the ruby's, at its level, whatever isolate it is the end of)
                    let after = if spaced { level } else { after };
                    line_segs.push(crate::bidi::Placed { at, to, level, kind: crate::bidi::Kind::Text, before, after });
                }
                drop_hangs!(false);
                note_open!(at, to, false);
                hang = 0.0;
                hang_gap = None;
                hang_pre = 0.0;
                // A LINE-RELATIVE box gives the line no ascent and no descent — it is placed against an edge
                // the line does not have yet, so all it can say is how tall the line has to be.
                if run.line_mode != 0 {
                    line_outer_min = line_outer_min.max(run.line_height);
                } else {
                    grow!(Extent { hung, asc: run.asc, desc: run.line_height - run.asc });
                }
                line_has_content = true;
                line_placed = true;
                after = ends_in; // a break opportunity follows it
                if spaced {
                    // (…on the line already, in the boxes the ruby is in: hung there until content follows it)
                    let from = band_l!(total) + line_x;
                    space_segs = line_segs.len();
                    hang_space!(true, space_after, run.justify);
                    let to = band_l!(total) + line_x;
                    note_open!(from, to, true);
                    if let Some(levels) = &bidi {
                        line_segs.push(crate::bidi::Placed { at: from, to, level: levels.of(ri, 0), kind: crate::bidi::Kind::Space, before: 0, after: 0 });
                    }
                    pending_space = Some(PendingSpace { w: 0.0, extent: NO_EXTENT, breaks: !ws_modes(run.ws_mode)?.0, sep: true, placed: true, justify: run.justify });
                }
                boundary_depth = open.len();
                shy_pending = None; // …the one opportunity: it replaces a soft hyphen's
            }
            RUN_OOF => {
                // §4.1: it neither sizes nor shifts the line. `font` carries its record index (the walk's
                // marker), and what is wanted is only WHERE the flow had reached: this x on this line. A line
                // that holds nothing else is still a line the flow reached — `line_placed` is untouched,
                // so an empty block keeps its zero height and the marker settles at the line that never opens
                // (top 0, x 0).
                //
                // A collapsed space still PENDING is part of where the flow has reached — the box goes after
                // it (`hello ` + an abspos + `x` is x = 35.99, not 31.99) — so its width counts here. It is
                // only PEEKED: the space has not been placed, and the next real content still places it (and
                // may still wrap away from it), which an out-of-flow box neither prevents nor consumes — nor does it
                // keep one that ends the line, which closes up before it (`closed_up`).
                //
                // An rtl paragraph's pen runs from the right, and the line's close turns the figure round; `place_out_of_flow`
                // reads an rtl container's corner as the box's right one, as it does block flow's.
                //
                // A BLOCK-LEVEL box's hypothetical box is a block, which the line ends before: under the line, at the
                // content's start edge, where the flow has put anything on it — an inline box's edge included — and at
                // its top where it has not (Chrome and Firefox).
                //
                // `size` / `ls` carry the `position: relative` offset of the inline boxes around it, which
                // moves the content this position is a reading of (§9.4.3) and so moves the reading too — its lengths,
                // with its fractions in `metric` / `asc` and its indefinite-height figure in `line_height`, resolved as
                // the boxes' are (`InlineBox::resolved`).
                let ci = run.font as usize;
                if styles_line(line_no) {
                    if pending_space.is_some() { after_space.push((ci, line_x - hang)) } else { on_first.push(ci) }
                }
                // (…and its programs in `tab_px` / `tab_min`, which an out-of-flow run leaves unread otherwise.)
                let rx = run.size + run.metric * content_w + bounded(0.0, math_ref(run.tab_px), content_w);
                let ry = if is_auto(pct_h) {
                    run.line_height
                } else {
                    run.ls + run.asc * pct_h + bounded(0.0, math_ref(run.tab_min), pct_h)
                };
                // An inline box around it that holds nothing yet has not told the flow where it reaches: its opening edge goes
                // down when the box's first content does, which may be a later line than this one. Wait for
                // it, keeping the cursor as the fallback for an edge that never lands.
                let pen = line_x + pending_space.map_or(0.0, |p| p.w);
                let level = bidi.as_ref().map_or(0, |b| b.of(ri, 0));
                last_oof = ri;
                if open.iter().any(|o| !o.placed && (o.w != 0.0 || !run.block_level)) {
                    // (`open.len()` is its own inline's depth.)
                    pending_oofs.push(PendingMarker { ci, rx, ry, depth: open.len(), pen, line_no, block_level: run.block_level, level });
                } else if !run.block_level {
                    line_oofs.push((ci, band_l!(total) + pen, rx, total + ry, level, line_segs.len(), false));
                } else if line_placed {
                    under_line.push((ci, rx, ry));
                } else {
                    over_line.push(oofs.len());
                    oofs.push((ci, start_edge + rx, total + ry, 0.0, false));
                }
            }
            RUN_FLOAT => {
                // Placed as block flow places a float (`place_float`), from the top of the line the flow is on,
                // beside the floats already there — where it fits beside what this line holds so far (§9.5.1 rule
                // 8: "as high as possible"; §9.5: "Any content in the current line before a floated box is reflowed
                // in the same line on the other side of the float"). The line then takes the band the float leaves,
                // and what it holds moves past a left one (`line_lead`):
                // Chrome and Firefox put `aaa <float 50px>bbb` at x 0 and "aaa" at 50. One that does not fit goes
                // under the line, when it closes, and the rest of the line goes on beside the floats it had.
                let f = inline_floats.get(next_float)?;
                next_float += 1;
                if styles_line(line_no) {
                    on_first.push(run.font as usize);
                }
                let used = if line_placed { line_x - hang } else { 0.0 };
                if !floats_under_line.is_empty() || line_placed && exceeds(units_up(used) + outer_units(f.w, f.ml, f.mr), band_w!(total)) {
                    floats_under_line.push((run.font as usize, f));
                    continue;
                }
                let left_before = raw_band_l(total);
                let (x, y) = place_float(&mut floats.borrow_mut(), f, top + total, cl, cr);
                placed_floats.push((run.font as usize, x, y));
                let lead = raw_band_l(total) - left_before;
                if line_placed {
                    line_lead.set(line_lead.get() + lead);
                } else {
                    floats_before = floats.borrow().len();
                    // (…and with nothing placed, an empty inline box and an out-of-flow box's corner, all there is to move)
                    for fi in line_empties.iter().copied().chain(open.iter().map(|o| o.frag)) {
                        let f = &mut frags[fi];
                        if f.lines.is_empty() && f.open_line == line_no && f.open_top == total {
                            f.open_x += lead;
                        }
                    }
                    for oof in &mut line_oofs {
                        oof.1 += lead;
                    }
                }
            }
            RUN_WBR => {
                // …an inline box of its own, opened and closed where the flow stands with nothing in it: an EMPTY
                // fragment there, on a line it makes one as an edge does (Chrome and Firefox: `a<br><wbr>` is two lines).
                line_placed = true;
                settle_pending_oofs!();
                // (…the opening edges of the boxes around it before it, on the line it may end, or on the next with it where
                // they have no room there)
                let wraps = !ws_modes(run.ws_mode)?.0;
                let ow = unplaced(&open);
                if wraps && ow != 0.0 {
                    let opens = line_has_content && (pending_space.is_some_and(|p| p.breaks) || after.is_open());
                    let waiting = place_pending_space!();
                    if opens && overflows(line_x + ow, band_w!(total)) {
                        take_break!();
                        pending_space = None;
                    } else if let Some(p) = waiting {
                        pending_space = Some(PendingSpace { w: 0.0, placed: true, ..p });
                    }
                    flush_open_edges!();
                }
                frags.push(frag_here!(run.font as usize, ri));
                line_empties.push(frags.len() - 1);
                // `<wbr>`: a zero-width soft-wrap opportunity — the same thing an atomic inline leaves after
                // itself. So it is carried as what the line ends in (`after`) rather than the `pending_space` slot: the next box may break before it, yet a collapsible
                // space that immediately FOLLOWS still installs its own advance (a phantom width-0 pending space
                // would suppress that space's width). Where its own `white-space` does not wrap it gives none, as
                // a nowrap run's text arm never breaks before itself on it either (Firefox; Chrome breaks at a
                // `<wbr>` under `nowrap`) — and it leaves an opportunity an atomic before it left as it was.
                shy_pending = None;
                if wraps {
                    line_has_wbr = true;
                    after = After::Wbr;
                    // …and it OVERWRITES what stood there, a non-wrapping run's hard space included: there is ONE
                    // pending opportunity, and a `<wbr>` makes it a break outright. Without this the atomic arm's
                    // `!space_is_hard` veto would cancel the opportunity the `<wbr>` had just installed.
                    if let Some(ps) = pending_space {
                        pending_space = Some(PendingSpace { breaks: true, ..ps });
                    }
                }
            }
            _ => return None, // unknown run kind
        }
    }

    #[allow(unused_assignments)] // (nothing reads the state of the line it opens after the last)
    {
        end_forced_line!();
    }
    if line_placed {
        settle_pending_oofs!();
        place_pending_space!(); // (…white space that ends it hangs)
        close_line!(false, false); // close the final line (a trailing <br>'s fresh empty line is NOT closed)
    }
    on_first.extend(after_space.into_iter().map(|(ci, _)| ci));
    // (…and a float the last line had no room for, where no line closed after it, goes down where the flow ends)
    for (ci, f) in floats_under_line.drain(..) {
        let (x, y) = place_float(&mut floats.borrow_mut(), f, top + total, cl, cr);
        placed_floats.push((ci, x, y));
    }
    // A marker still waiting, in an inline that closed with nothing on a line that never opened, keeps the cursor read at it.
    for m in pending_oofs.drain(..) {
        if m.block_level {
            oofs.push((m.ci, start_edge + m.rx, total + m.ry, 0.0, false));
        } else {
            line_oofs.push((m.ci, band_l!(total) + if m.line_no == line_no { m.pen } else { 0.0 }, m.rx, total + m.ry, m.level, 0, false));
        }
    }
    // …and a line that never OPENED never closed, so the markers on it are still waiting: a block whose only
    // children are out-of-flow has no content to close a line with, and the cursor those boxes read is the one
    // an empty line starts at — the indent, the band a float leaves, and where the alignment puts a line of nothing
    // (Chrome and Firefox: the middle of a centred block).
    // — a line of no height, beside no float below its top.
    let empty = {
        let (left, room) = if floats.borrow().is_empty() {
            (cl, content_w)
        } else {
            let (l, r) = line_band(&floats.borrow(), top + total, 0.0, cl, cr);
            (line_left(&floats.borrow(), top + total, 0.0, cl, cr, line_rtl.get()), r - l)
        };
        left - cl - raw_band_l(total) + align_shift(align.last, line_rtl.get(), room - indent_now.get())
    };
    for (ci, x, rx, y, ..) in line_oofs.drain(..) {
        oofs.push((ci, x + empty + rx, y, 0.0, false));
    }
    // The inline boxes' fragments: a rect per line the box's content
    // reached — from its leftmost extent to the furthest of what it placed and what still hangs there, hung from the
    // line's baseline by the box's own ascent and grown by its vertical edges — skipping a line whose only
    // placement a break ate; an EMPTY box a zero-width rect on the first line it reached, or where it opened (on
    // the line, if that line became one, else where the alignment puts a line of nothing, as the markers above), and
    // then its relative offset.
    let mut inline_frags: Vec<FragRow> = Vec::new();
    for f in &frags {
        let ib = f.ib;
        // (…its font box, from how far over the line's baseline to how tall in all, on line `no` — `over` towards the side
        // its lines start at)
        let own_box = |no: usize| {
            let [own_h, own_asc] = ib.own_first.filter(|_| styles_line(no)).unwrap_or([ib.own_h, ib.own_asc]);
            let over = if over_is_end { own_h - own_asc } else { own_asc };
            [over + ib.top, own_h + ib.top + ib.bottom]
        };
        let down = |l: &FragLine| {
            let [over, h] = own_box(l.line_no);
            [l.top + l.base - over, h]
        };
        let at = inline_frags.len();
        for l in &f.lines {
            let [top, h] = down(l);
            let row = |a: f64, b: f64| [f.idx as f64, a, top, (b - a).max(0.0), h, l.hangs.map_or(0.0, |hangs| hangs.of(a, b)), f64::from(styles_line(l.line_no))];
            if !l.pieces.is_empty() {
                inline_frags.extend(l.pieces.iter().map(|&[a, b]| row(a, b)));
                continue;
            }
            let right = l.max_right.max(l.hang_right);
            if right == f64::NEG_INFINITY {
                continue;
            }
            inline_frags.push(row(l.min_x, right));
        }
        if inline_frags.len() == at {
            let [x, y, h] = match f.lines.first() {
                Some(l) => {
                    let [top, h] = down(l);
                    [l.min_x, top, h]
                }
                None => match f.on_line {
                    Some(base) => {
                        let [over, h] = own_box(f.open_line);
                        [f.open_x, f.open_top + base - over, h]
                    }
                    None => [f.open_x + empty, f.open_top, 0.0],
                },
            };
            let no = f.lines.first().map_or(f.open_line, |l| l.line_no);
            inline_frags.push([f.idx as f64, x, y, 0.0, h, 0.0, f64::from(styles_line(no))]);
        }
        for piece in &mut inline_frags[at..] {
            piece[1] += ib.rel_x;
            piece[2] += ib.rel_y;
        }
    }
    let reach = (reach[0] <= reach[1]).then_some(reach);
    let laid = LineLayout { height: total, lines, first: first_line, last: last_line, reach, atomics, oofs, floats: placed_floats, on_first_line: on_first, frags: inline_frags, texts };
    Some(Lines::Laid(std::boxed::Box::new(laid)))
}
// How far a line's alignment (`Input::text_align`) moves it along the `free` width its content leaves: `right` by all
// of it and `center` by half — clamped at zero in ltr, where an overflowing line stays at the start edge; in rtl the
// overflow hangs off the LEFT, so the shift goes negative. `start` / `end` are resolved against the paragraph's
// direction, and a `justify` line whose gaps do not spread starts at the inline-start edge, which in rtl is the far one.
pub(crate) fn align_shift(align: u8, rtl: bool, free: f64) -> f64 {
    let free = if free.abs() < LAYOUT_UNIT { 0.0 } else { free }; // (…none in a box its text alone sizes, rounded up)
    match (align, rtl) {
        (ALIGN_RIGHT | ALIGN_JUSTIFY | ALIGN_START, true) => free,
        (ALIGN_RIGHT | ALIGN_END, false) => free.max(0.0),
        (ALIGN_MIDDLE, true) => (free / 2.0).min(free),
        (ALIGN_MIDDLE, false) => (free / 2.0).max(0.0),
        (_, true) => free.min(0.0),
        _ => 0.0,
    }
}
// Whether a box around the innermost of `open`, which closes before `runs`, has an opening edge that waits, and content of its
// own to come that starts in no space.
fn awaits_content(open: &[OpenBox], runs: &[Run], run_texts: &[RunText]) -> bool {
    let mut depth = open.len() - 1;
    let Some(edged) = open[..depth].iter().position(|o| !o.placed && o.w != 0.0) else { return false };
    for (run, text) in runs.iter().zip(run_texts) {
        match run.kind {
            RUN_OPEN => depth += 1,
            RUN_CLOSE if depth == edged + 1 => return false,
            RUN_CLOSE => depth -= 1,
            RUN_ATOMIC => return true,
            RUN_TEXT => match text.as_deref().and_then(|t| t.first()) {
                Some(&first) => return !is_ws_u16(first),
                None => {}
            },
            RUN_OOF | RUN_FLOAT => {}
            _ => return false,
        }
    }
    false
}
// Where the words of a text break beside the opportunities every text has: nowhere — nor at those between two letters, one of
// them wide (`word-break: keep-all`, `unicode::keeps_together`) — between any two characters but where one
// glues to the other (`word-break: break-all`), or between any two — `line-break: anywhere`, and to the
// min-content measure `overflow-wrap: anywhere`, whose emergency breaks the line layout takes as it fills a line.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Within {
    Kept,
    Nowhere,
    Unglued,
    Anywhere,
}
impl Within {
    fn of(run: &Run) -> Within {
        match word_mode(run) {
            _ if strictness(run) == Strictness::Anywhere => Within::Anywhere,
            _ if breaks_all(run) => Within::Unglued,
            _ if keeps_all(run) => Within::Kept,
            _ => Within::Nowhere,
        }
    }
}
// What a line, or a word being measured, ends in where a run ends: THE rule of whether it may break before the next. The line
// layout, its lookahead (`glued_width`) and the min-content measure (`text_intrinsic`) all ask it here, so a box is as wide as
// the lines in it come to; inside one text the same breaks are `piece_end`'s and `break_unit_len`'s.
#[derive(Clone, Copy, PartialEq, Default)]
enum After {
    // (…or in white space, whose own opportunity it is)
    #[default]
    Nothing,
    // (…the last character that is no mark on another, whether one is on it, what is before it where it is a dash
    // (`hyphen_breaks`), and whether the text wraps itself, `white-space`)
    Text { last: u32, marked: bool, before: Option<char>, within: Within, wrapping: bool },
    Atomic,
    Wbr,
}
impl After {
    // What a line that ended in `self` ends in with `text`, a run's up to there, on it.
    #[inline]
    fn text(self, text: &[u16], within: Within, wrapping: bool) -> After {
        // (…most words end in a printable ASCII character, which is no mark, white space or, but for one, dash)
        match text.last() {
            Some(&last @ 0x21..=0x7E) if last != u16::from(b'-') => After::Text { last: last.into(), marked: false, before: None, within, wrapping },
            _ => self.any_text(text, within, wrapping),
        }
    }
    fn any_text(self, text: &[u16], within: Within, wrapping: bool) -> After {
        // (…marks alone go on the character before them, whichever run that is in: UAX #14 LB9)
        let Some((at, last)) = last_base(text) else {
            return match self {
                After::Text { last, before, .. } => After::Text { last, marked: true, before, within, wrapping },
                ended => ended,
            };
        };
        if is_ws_u16(first_unit(last)) {
            return After::Nothing;
        }
        let before = is_dash(last).then(|| match (at, self) {
            (0, After::Text { last, .. }) => char::from_u32(last),
            (at, _) => cp_back(text, at),
        });
        let marked = at + if last > 0xFFFF { 2 } else { 1 } < text.len();
        After::Text { last, marked, before: before.flatten(), within, wrapping }
    }
    // Whatever the boundary's `white-space`: at a `<wbr>`, and after a text that wraps between any two of its characters (Chrome
    // and Firefox; Firefox not before an atomic).
    fn breaks_anyway(self) -> bool {
        self == After::Wbr || matches!(self, After::Text { within: Within::Unglued | Within::Anywhere, wrapping: true, .. })
    }
    // Before the text `text`: where the boundary between the two wraps (`wraps`, their nearest common ancestor's `white-space`),
    // after a character a line may break after (`ends_word`), before a wide one, between the punctuation that parts
    // (`punctuation_breaks`) or as either text's words break — but not before white space (UAX #14 LB7), a fixed-width space
    // (LB21) or what glues to the last character (`line_break_glues`). After an atomic before anything but a zero-width space
    // (LB20), and at a `<wbr>`.
    // (`strictness` the text's; which of the two texts' CSS Text 3 §5.1 leaves open)
    fn breaks_before(self, text: &[u16], within: Within, strictness: Strictness, wraps: bool) -> bool {
        let Some(&unit) = text.first() else { return false };
        match self {
            After::Nothing => false,
            After::Wbr => true,
            After::Atomic => wraps && unit != ZERO_WIDTH_SPACE,
            After::Text { last, marked, before, within: ended, .. } => {
                let first = code_point(text, 0, text.len());
                let opens = || match is_dash(last) {
                    true if !is_wide_unit(unit) => hyphen_breaks(before, last, first, strictness),
                    true => true,
                    false => (ends_word(first_unit(last)) || is_wide_unit(unit) && unit != IDEOGRAPHIC_SPACE) && !crate::unicode::sign_joins(last, first),
                };
                (wraps || self.breaks_anyway())
                    && !is_ws_u16(unit)
                    && match if ended > within { ended } else { within } {
                        Within::Anywhere => !attaches(first),
                        within => {
                            if marked && mark_holds(before, last, first, strictness) {
                                return false;
                            }
                            let glues = || crate::unicode::line_break_glues(last, first, strictness) || within == Within::Kept && crate::unicode::keeps_together(last, first);
                            punctuation_breaks(last, first, strictness) || (within == Within::Unglued || opens()) && !joins_spaces(last, unit) && !glues()
                        }
                    }
            }
        }
    }
    // …and before the edges of a box, whatever is in it.
    fn is_open(self) -> bool {
        match self {
            After::Nothing => false,
            After::Text { last, .. } => ends_word(first_unit(last)),
            After::Atomic | After::Wbr => true,
        }
    }
}
// Where a `glued_width` lookahead starts: how deep in the line's open inline boxes (`depth`), whether the `white-space` of
// the box at a depth up to that lets a soft wrap fall (`wraps_at`, 0 the block), and what it follows (`after`).
struct Glue<'a> {
    wraps_at: &'a dyn Fn(usize) -> Option<bool>,
    depth: usize,
    after: After,
    // (…the space a run that does not wrap ended in, no opportunity itself: its advance, none for a preserved one, which is
    // on the line)
    gap: Option<f64>,
    // (…whether the word it follows is cut wherever it must be, `overflow-wrap`, and with it text of that sort after it)
    emergency: bool,
    // (…and whether the line reorders, where an rtl box's opening edges are its right ones: `InlineBox::oriented`)
    reorders: bool,
    // (…and by how much the next float narrows the line that much further on, which takes what comes after it down with the
    // word where it leaves that no room: none where the float goes under the line. Chrome and Firefox)
    narrows: &'a mut dyn FnMut(f64) -> f64,
}
// Whether the text that goes on in the runs after the character `last` starts with what glues to it (`line_break_glues`), by
// the strictness of that text, as `After::breaks_before` has it.
fn next_glues(runs: &[Run], run_texts: &[RunText], last: u16) -> bool {
    let content = runs.iter().zip(run_texts).find(|(run, text)| match run.kind {
        RUN_OPEN | RUN_CLOSE | RUN_OOF | RUN_FLOAT => false,
        RUN_TEXT => text.as_deref().is_some_and(|text| !text.is_empty()),
        _ => true,
    });
    let first = content.and_then(|(run, text)| Some((run, crate::font::code_points(text.as_deref()?).next()?)));
    first.is_some_and(|(run, first)| crate::unicode::line_break_glues(last.into(), first, strictness(run)))
}
// How far the runs after a word, `runs` on, go on with no break opportunity: the rest of a word an inline box, a comment or
// another font splits — `body text<!-- -->more` wraps before `text` — with the edges of the inline boxes between, a run that
// does not wrap (`ws_modes`) whole, and an atomic beside it where their nearest common ancestor's `white-space` gives the
// boundary no opportunity (CSS Text 3 §5.1: `<span style="white-space:nowrap"><img>Label</span>` is one unit).
fn glued_width(runs: &[Run], run_texts: &[RunText], ws_modes: &impl Fn(u8) -> Option<(bool, bool, bool)>, content_w: f64, pct_h: f64, glue: Glue) -> Option<f64> {
    // (…the furthest its content goes, which a closing edge that comes to less than nothing gives no more room: Chrome and Firefox)
    let (mut width, mut furthest) = (0.0f64, 0.0f64);
    // (…less the ideographic spaces it ends in, which hang)
    let mut hang = 0.0;
    // (…how many of the line's open boxes are still open (`base`), the modes of the boxes the lookahead opened past them,
    // and how deep the last content's nearest common ancestor with the next is — no deeper than any box closed since)
    let mut opened: Vec<u8> = Vec::new();
    let Glue { mut after, mut gap, .. } = glue;
    // (…what the floats since the last content take of the line)
    let mut floated = 0.0;
    let (mut base, mut depth, mut boundary) = (glue.depth, glue.depth, glue.depth);
    // (…and the opening edges since the last content, which go with what they open to the next line)
    let mut lead = 0.0;
    let wraps = |opened: &[u8], base: usize, d: usize| -> Option<bool> {
        if d <= base { (glue.wraps_at)(d) } else { Some(!ws_modes(opened[d - base - 1])?.0) }
    };
    for (run, text) in runs.iter().zip(run_texts) {
        match run.kind {
            RUN_OPEN => {
                let ib = inline_box(run.font as usize).resolved(content_w, pct_h).oriented(glue.reorders);
                // (…and the closing edges with them of a box that takes both on every line)
                let edges = ib.ml + ib.left + if ib.clone { ib.right } else { 0.0 };
                width += edges;
                lead += edges;
                opened.push(run.ws_mode);
                depth += 1;
            }
            RUN_CLOSE => {
                let ib = inline_box(run.font as usize).resolved(content_w, pct_h).oriented(glue.reorders);
                // (…its margin as any box's: Chrome; Firefox lets a cloned box's hang)
                width += if ib.clone { ib.mr } else { ib.right + ib.mr };
                lead = 0.0;
                if opened.pop().is_none() {
                    base = base.saturating_sub(1);
                }
                depth = depth.saturating_sub(1);
                boundary = boundary.min(depth);
            }
            RUN_OOF => {}
            RUN_FLOAT => floated += (glue.narrows)(width + floated),
            // (…a `<wbr>` an opportunity where its own `white-space` wraps, and nothing where it does not)
            RUN_WBR if ws_modes(run.ws_mode)?.0 => {}
            RUN_WBR => break,
            RUN_ATOMIC => {
                let breaks_after = wraps(&opened, base, depth)?;
                let wraps = wraps(&opened, base, boundary)?;
                let (base_text, spaced) = ruby::base_text(text);
                if gap.is_none() && base_text.map_or(wraps, |text| after.breaks_before(text, Within::Nowhere, Strictness::Normal, wraps)) {
                    return Some(furthest.max(width - hang - lead));
                }
                width += gap.take().unwrap_or(0.0) + std::mem::take(&mut floated) + run.metric;
                furthest = furthest.max(width);
                gap = spaced.then_some(0.0);
                let ends_in = base_text.map_or(After::Atomic, |text| After::Nothing.text(text, Within::Nowhere, false));
                // (…and the space a ruby's base ends in an opportunity)
                if spaced && breaks_after {
                    return Some(furthest);
                }
                (boundary, after, lead, hang) = (depth, ends_in, 0.0, 0.0);
            }
            RUN_TEXT => {
                let text: &[u16] = text.as_ref()?;
                if text.is_empty() {
                    continue;
                }
                let within = Within::of(run);
                if gap.is_none() && after.breaks_before(text, within, strictness(run), wraps(&opened, base, boundary)?) {
                    return Some(furthest.max(width - hang - lead));
                }
                boundary = depth;
                let (no_wrap, preserve, break_nl) = ws_modes(run.ws_mode)?;
                if glue.emergency && !no_wrap && word_mode(run) != 0 {
                    return Some(furthest.max(width - hang - lead));
                }
                if no_wrap {
                    lead = 0.0;
                    let end = if break_nl { text.iter().position(|&u| u == 0x0A).unwrap_or(text.len()) } else { text.len() };
                    if preserve {
                        width += gap.take().unwrap_or(0.0) + std::mem::take(&mut floated) + measure_at(run, &text[..end], 0.0)?;
                        gap = text[..end].last().is_some_and(|&u| is_ws_u16(u)).then_some(0.0);
                    } else {
                        let space_w = measure_word(run, &[0x20])?;
                        let mut at = 0;
                        for piece in text[..end].chunk_by(|&a, &b| is_ws_u16(a) == is_ws_u16(b)) {
                            if !is_ws_u16(piece[0]) {
                                width += gap.take().unwrap_or(0.0) + std::mem::take(&mut floated) + measure_word(run, piece)?;
                            } else if break_nl || !break_removed(text, at) {
                                gap = Some(space_w);
                            }
                            at += piece.len();
                        }
                    }
                    furthest = furthest.max(width);
                    hang = 0.0;
                    if end < text.len() {
                        break;
                    }
                    after = after.text(&text[..end], within, !no_wrap);
                    continue;
                }
                // (…up to its first opportunity: white space, a hyphen, a wide character's side — or any character's, under
                // `word-break: break-all`)
                let end = text.iter().position(|&u| is_ws_u16(u)).unwrap_or(text.len());
                // (…and with a `break-spaces` space, which no break falls before)
                let space_at = |at: usize| match text.get(at) {
                    Some(&u) if breaks_spaces(run.ws_mode) && is_ws_u16(u) && u != 0x0A => measure_word(run, &[0x20]),
                    _ => Some(0.0),
                };
                if end == 0 {
                    width += space_at(0)?;
                    break;
                }
                let end = match within >= Within::Unglued {
                    true => break_unit_len(text, 0, end, true, false, Units::of(run)),
                    false if text[..end].iter().any(|&u| is_wide_unit(u)) => piece_end(text, 0, break_unit_len(text, 0, end, false, false, Units::of(run)), false, strictness(run)),
                    false => piece_end(text, 0, end, false, strictness(run)),
                };
                // (…and past a soft hyphen the hyphen it shows, or what it does not break before)
                let past = match text[end - 1] == SOFT_HYPHEN && text.get(end).is_some_and(|&u| !is_ws_u16(u)) {
                    true => {
                        let word_end = text[end..].iter().position(|&u| is_ws_u16(u)).map_or(text.len(), |at| end + at);
                        let next = break_unit_len(text, end, piece_end(text, end, word_end, false, strictness(run)), within >= Within::Unglued, false, Units::of(run));
                        soft_hyphen_width(run)?.min(measure_word(run, &text[end..end + next])?)
                    }
                    false => 0.0,
                };
                width += gap.take().unwrap_or(0.0) + std::mem::take(&mut floated) + measure_word(run, &text[..end])? + past + space_at(end)?;
                hang = match text[end - 1] == IDEOGRAPHIC_SPACE && !breaks_spaces(run.ws_mode) {
                    true if text[..end].iter().all(|&u| u == IDEOGRAPHIC_SPACE) => hang + ideographic_spaces(run, &text[..end])?,
                    true => ideographic_spaces(run, &text[..end])?,
                    false => 0.0,
                };
                furthest = furthest.max(width - hang);
                lead = 0.0;
                // (…and no further than a line holds: no answer past that differs)
                if end < text.len() || Units::of(run).ends_at(text[end - 1].into()) || width - hang > content_w {
                    break;
                }
                after = after.text(&text[..end], within, !no_wrap);
            }
            _ => break,
        }
    }
    Some(furthest.max(width - hang))
}
// A piece of text on the line being laid out (`line_layout`): `start..end` of run `run` from `x`, `w` wide, the white
// space of its run before it on the line from `after` (told where the line reorders nothing) — `white` for white space
// alone (`note_white!`) — `rel` the relative offset of the inlines around it, `levels` its bidi level
// and those either side, `item` which of the line's reordered stretches it is, `follows` whether anything on the line is
// before it, `hung` the vertical alignment it has and `gaps` which of the line's justification gaps its word has (`LineGaps::piece`).
#[derive(Clone)]
struct LinePiece {
    run: usize,
    start: usize,
    end: usize,
    x: f64,
    after: f64,
    w: f64,
    rel: [f64; 2],
    levels: [u8; 3],
    item: usize,
    follows: bool,
    hung: usize,
    gaps: [usize; 2],
    white: bool,
}
// An out-of-flow marker waiting on an inline's unplaced opening edge (`line_layout`): its record, the relative offset of
// the inlines around it, how many inlines are open around it, the pen and line it was written at, and whether its box is
// block-level.
#[derive(Clone)]
struct PendingMarker {
    ci: usize,
    rx: f64,
    ry: f64,
    depth: usize,
    pen: f64,
    line_no: usize,
    block_level: bool,
    // (…the bidi level of the object replacement character it stands in the line's text as: bidi.rs `Levels`)
    level: u8,
}
// Where one ATOMIC run landed on its line, in the frame the text arm places boxes in. `x` is its margin box
// from the content edge, with its float band and the line's alignment already applied. The three line figures
// are the LINE's, not the box's: a baseline-aligned box needs `line_base`, one hanging from a line EDGE
// (`vertical-align: top` / `bottom`) needs `line_h` instead, and neither can be recovered afterwards because
// the line is gone by then.
#[derive(Clone)]
struct PlacedAtomic {
    run: usize,
    x: f64,
    // (…its ascent on that line)
    asc: f64,
    line_top: f64,
    line_base: f64,
    line_h: f64,
    // …whether that is a first line a `::first-line` styles,
    on_first_line: bool,
    // …and how much of what a justified one has free is in the text of a ruby's base.
    room: f64,
}
// …and an atomic on the line being laid out: its run, where it is, how many gaps are before it and in it (`LineGaps::ruby`), its
// place among the line's items, the box it is hung in, how far its margin box starts from there, and whether it is in a
// right-to-left text.
#[derive(Clone)]
struct LineAtomic {
    run: usize,
    x: f64,
    gaps: [usize; 2],
    item: usize,
    hung: usize,
    lead: f64,
    turned: bool,
}
// A line box, from the content top: what a line-clamp container counts (`line_clamp_lines`) and columns break between
// (columns.rs).
#[derive(Clone, Copy)]
struct CountedLine {
    top: f64,
    baseline: f64,
    bottom: f64,
}
// What `line_layout` lays out: the line count, the content height, and the first / last line as (top, baseline from there)
// within the content box — the baselines a box hands its container.
struct LineLayout {
    height: f64,
    // Each line, from the content top, where it is asked for (`CountedLine`).
    lines: Vec<CountedLine>,
    first: Option<(f64, f64)>,
    last: Option<(f64, f64)>,
    // How far the lines' content reaches across, `[left, right]` from the content box's origin — none for no line.
    reach: Option<[f64; 2]>,
    // Where each ATOMIC run landed — the text arm drops a natively laid-out atomic onto its line from these.
    atomics: Vec<PlacedAtomic>,
    // Where each OUT-OF-FLOW marker's flow position fell: (record index, x from the content edge, line top, and how tall
    // the line is that it is in, or that a block-level one is before or under, and whether the text there runs against the
    // block's direction). `place_out_of_flow` reads it as the static corner, exactly as block flow's cursor is read.
    oofs: Vec<(usize, f64, f64, f64, bool)>,
    // Where each inline FLOAT landed: (record index, border-box x, border-box y) in the float context's frame.
    floats: Vec<(usize, f64, f64)>,
    // …and those of either kind written on a first line a `::first-line` styles: a part of its content, wherever they are.
    on_first_line: Vec<usize>,
    // Each inline box's fragments, from the content box's origin.
    frags: Vec<FragRow>,
    // …and the text pieces, where the pass records them (`TextRow`, its run the index in the stream `line_layout` was
    // handed, from the content box's origin).
    texts: Vec<TextRow>,
}

impl LineLayout {
    // A line of nothing but the strut of the block `n`, after the others — or the first, beside its marker.
    fn add_line(&mut self, n: &Input) {
        let marker = if self.first.is_none() { n.marker_line } else { NO_MARKER };
        let (asc, desc) = (n.strut_asc.max(marker[0]), (n.strut_lh - n.strut_asc).max(marker[1]));
        let (top, base) = (self.height, if n.over_is_end() { desc } else { asc });
        self.last = Some((top, base));
        self.first = self.first.or(self.last);
        self.height += asc + desc;
        self.lines.push(CountedLine { top, baseline: top + base, bottom: self.height });
    }
}

// `\p{L}\p{N}`, the general categories the hyphen-break rule is spelled in — read from regex-syntax's tables
// (`unicode.rs` parses the classes), never from Rust std. The Unicode tables in this process disagree and move
// independently: rustc's `char::is_alphabetic` knows 4662 code points this V8 does not, and
// `char::is_alphanumeric` is Alphabetic ∪ N, which reads a COMBINING MARK as a letter where `\p{L}` does
// not. Either one MOVES BOXES — under it `abab-\u{93E}cdcd` and `abab-\u{A7F1}cdcd` break after the hyphen,
// under `\p{L}` they do not — and with Rust std the answer moves with the toolchain the build happened to use.
fn letter_or_number(c: char) -> bool {
    let cp = c as u32;
    crate::unicode::is_letter(cp) || crate::unicode::is_number(cp)
}
// A hyphen, a figure dash or an en dash.
fn is_dash(cp: u32) -> bool {
    matches!(cp, 0x2D | 0x2010 | 0x2012 | 0x2013)
}
// Is there a line-break opportunity between the dash `here` and `next`, with `before` before it? UAX #14 as Chrome applies
// it: it breaks AFTER itself when it joins two words (or opens one, as in `-leading`).
fn hyphen_breaks(before: Option<char>, here: u32, next: u32, strictness: Strictness) -> bool {
    if next > 0x7F && crate::unicode::line_break_glues(here, next, strictness) {
        return false;
    }
    // (…of a lone surrogate none: it is no letter)
    let Some(after) = char::from_u32(next) else { return false };
    let minus = here == 0x2D;
    let letter_num = |c: Option<char>| c.is_some_and(letter_or_number);
    // (…before a sign, and all but the hyphen-minus before a digit or an opening bracket; before another symbol but at the start of
    // a word: UAX #14 LB20a. `punctuation_breaks` has the hyphen-minus's in ASCII)
    let parts = match minus {
        true => next > 0x7F && crate::unicode::is_sign(next),
        false => matches!(after, '(' | '[' | '{') || crate::unicode::is_digit(next) || crate::unicode::is_sign(next),
    };
    let symbol = || if after.is_ascii() { !minus && "#&*<=>@^_`~".contains(after) } else { !letter_or_number(after) && !attaches(next) };
    let in_word = || before.is_some_and(|c| !c.is_ascii_whitespace() && !matches!(c, '-' | '\u{2010}'..='\u{2013}'));
    if parts || !is_dash(next) && symbol() && in_word() {
        return true;
    }
    // (…a hyphen-minus's none before a digit after another or a wide character: `--0`)
    if letter_num(before) || matches!(before, Some('-' | '\u{2010}')) {
        let numbered = || letter_num(before) && !before.is_some_and(|c| crate::font::is_wide_char(c as u32));
        return letter_or_number(after) && (!minus || !crate::unicode::is_digit(next) || numbered()) || matches!(after, '(' | '\u{A0}') || minus && after == '"';
    }
    // …and one that opens a word instead: `-leading` breaks after the hyphen, `2-3` does not (the arm above
    // already took that one). `\p{L}` alone here.
    crate::unicode::is_letter(next)
}
// Is there one between the punctuation `here` and `next`, whatever is round the two, as Chrome and Firefox alike have it
// (2026-12-26): before an opening bracket after a closing one, an infix separator, an exclamation or a question mark —
// `f(a)(b)`, `a,[b]` — before a letter, a number or a symbol after a question mark (`/search?q=a`), a symbol after a hyphen,
// all three after an ellipsis, and what is no ASCII after a slash (`日/€5`), a bar or either mark, but only a
// letter or a number after a closing brace; on both sides of an em dash, but between
// two; and after a hyphen before another (`a--b`: Chrome; Firefox keeps the two together, UAX #14 LB21). (Between two ellipses
// where `line-break: loose` has one: CSS Text 3 §5.3 and Chrome; Firefox breaks before the first alone.)
fn punctuation_breaks(here: u32, next: u32, strictness: Strictness) -> bool {
    const EM_DASH: u32 = 0x2014;
    if here == EM_DASH || next == EM_DASH {
        return !crate::unicode::line_break_glues(here, next, strictness);
    }
    let is = |set: &[u8]| u8::try_from(next).is_ok_and(|next| set.contains(&next));
    let word = || u8::try_from(next).is_ok_and(|next| next.is_ascii_alphanumeric());
    let beyond_ascii = || next > 0x7F && !crate::unicode::line_break_glues(here, next, strictness);
    match u8::try_from(here) {
        Ok(b')' | b',' | b'.' | b':' | b';' | b']') => is(b"([{"),
        Ok(b'!' | b'|') => is(b"([{<") || beyond_ascii(),
        Ok(b'}') => is(b"([{<") || beyond_ascii() && char::from_u32(next).is_some_and(letter_or_number),
        Ok(b'?') => is(b"([{<=>#$%&*+@\\^_`~|") || word() || beyond_ascii(),
        Ok(b'-') => is(b"-([{<=>#%&*+@\\^_`~|"),
        Ok(b'/') => beyond_ascii(),
        _ => is_ellipsis(here) && (is(b"([{<=>#$%&*+@\\^_`~") || word() || beyond_ascii() || strictness.is_loose() && is_ellipsis(next)),
    }
}
// The code point that ENDS just before `i` (a surrogate pair decoded, a lone surrogate `None`).
fn cp_back(text: &[u16], i: usize) -> Option<char> {
    let u = *text.get(i.checked_sub(1)?)?;
    if (0xDC00..=0xDFFF).contains(&u) {
        // …only where a HIGH one really precedes it: `decode_utf16` yields the leading unit's own `Ok` for an
        // unpaired low surrogate, which would answer with the character BEFORE it.
        let lead = *text.get(i.checked_sub(2)?)?;
        return if (0xD800..=0xDBFF).contains(&lead) { char::decode_utf16([lead, u]).next()?.ok() } else { None };
    }
    char::from_u32(u as u32)
}
fn is_hyphen_unit(u: u16) -> bool {
    matches!(u, 0x2D | 0x2010 | 0x2012 | 0x2013 | 0x2014)
}
// The ZERO WIDTH SPACE (UAX #14 ZW) and the fixed-width spaces (BA) a line may break after, none of them CSS white space:
// each stays inside a word.
const ZERO_WIDTH_SPACE: u16 = 0x200B;
// …as it may after the IDEOGRAPHIC SPACE (BA), a wide character: it goes with what is before it, off the line's end where the
// line has no room for it.
const IDEOGRAPHIC_SPACE: u16 = 0x3000;
fn is_spacing_unit(u: u16) -> bool {
    matches!(u, 0x1680 | 0x2000..=0x2006 | 0x2008..=0x200B | 0x205F)
}
// Whether the character `next` is such a space that goes on in the line of the one before it: any but after a ZERO WIDTH SPACE,
// which only another and an ideographic one do there (Chrome and Firefox).
fn joins_spaces(last: u32, next: u16) -> bool {
    next == IDEOGRAPHIC_SPACE || is_spacing_unit(next) && (last != u32::from(ZERO_WIDTH_SPACE) || next == ZERO_WIDTH_SPACE)
}
// The ellipsis and the leaders (UAX #14's IN).
fn is_ellipsis(cp: u32) -> bool {
    matches!(cp, 0x2024..=0x2026 | 0x22EF)
}
// The characters beside which a word may be cut (`cuts_word`): a hyphen or a dash, such a space, a question or an exclamation
// mark, a slash, a bar, an ellipsis, or a bracket that opens or a brace (`punctuation_breaks`).
fn is_cut_unit(u: u16) -> bool {
    // (…asked of every character of every text: an ASCII one by the table)
    const ASCII: [bool; 128] = {
        let mut cuts = [false; 128];
        let (set, mut k) = (b"-?/([{<!|}", 0);
        while k < set.len() {
            cuts[set[k] as usize] = true;
            k += 1;
        }
        cuts
    };
    ASCII.get(usize::from(u)).copied().unwrap_or_else(|| is_hyphen_unit(u) || is_spacing_unit(u) || is_ellipsis(u.into()))
}
// Where the line-break opportunity after the character `text[i]` is, that there is whatever the mode: at a hyphen or a dash,
// between the punctuation that has one, or after a space of `is_spacing_unit` — none before one, so a row of them is one
// opportunity, nor before what no line starts with.
fn cuts_after(text: &[u16], i: usize, end: usize, strictness: Strictness) -> Option<usize> {
    let here = text[i];
    // (…a mark's the character's it is on)
    if i > 0 && attaches(here.into()) {
        return None;
    }
    // (…past the marks on it: UAX #14 LB9)
    let marked = text[i + 1..end].first().is_some_and(|&next| next >= 0x300 && attaches(next.into()));
    let at = if marked { cluster_end(text, i, end, false) } else { i + 1 };
    let &next = text[..end].get(at)?;
    if joins_spaces(here.into(), next) {
        return None;
    }
    let (here, next) = (u32::from(here), code_point(text, at, end));
    if marked && mark_holds(cp_back(text, i), here, next, strictness) {
        return None;
    }
    let cuts = is_spacing_unit(text[i]) && !crate::unicode::line_break_glues(here, next, strictness)
        || is_dash(here) && hyphen_breaks(cp_back(text, i), here, next, strictness)
        || punctuation_breaks(here, next, strictness);
    cuts.then_some(at)
}
// Whether `here`, with a mark on it and `before` before it, holds on to `next` where the bare character does not: a hyphen before
// another (Chrome and Firefox), or that starts a word before its letter (UAX #14 LB20a).
fn mark_holds(before: Option<char>, here: u32, next: u32, strictness: Strictness) -> bool {
    let letter = || crate::unicode::is_letter(next) && !crate::font::is_wide_char(next);
    crate::unicode::line_break_glues(here, next, strictness) || is_dash(here) && before.is_none_or(|c| c.is_ascii_whitespace()) && letter()
}
// Whether the word `text[start..end]` has such an opportunity in it — a word with none of the characters one is beside asked no
// further.
fn cuts_word(text: &[u16], start: usize, end: usize, strictness: Strictness) -> bool {
    text[start..end].iter().any(|&u| is_cut_unit(u)) && (start..end).any(|k| cuts_after(text, k, end, strictness).is_some())
}
// Whether the white space of `text` from `at` on collapses to nothing and not to a space, a newline in it and a ZERO WIDTH
// SPACE beside it: a segment break there is removed (CSS Text 3 §4.1.3), with the spaces around it.
pub(crate) fn break_removed(text: &[u16], at: usize) -> bool {
    let end = text[at..].iter().position(|&u| !is_ws_u16(u)).map_or(text.len(), |n| at + n);
    let beside = [at.checked_sub(1), Some(end)].into_iter().flatten().any(|k| text.get(k) == Some(&ZERO_WIDTH_SPACE));
    beside && text[at..end].contains(&0x0A)
}
// Whether no line may start with the character at `text[u]`, for the one before it there (`unicode::line_break_glues`).
fn glues_after(text: &[u16], u: usize, strictness: Strictness) -> bool {
    let next = crate::font::code_points(&text[u..]).next();
    cp_back(text, u).zip(next).is_some_and(|(prev, next)| crate::unicode::line_break_glues(prev.into(), next, strictness))
}
// Whether a run's `white-space` is `break-spaces`.
fn breaks_spaces(ws_mode: u8) -> bool {
    ws_mode == crate::walk::WS_BREAK_SPACES
}
// How a text run's words break (walk.rs `wrap_mode`), in its `metric`: between any two of their characters
// (`word-break: break-all`), and not between two letters (`keep-all`).
pub(crate) const KEEP_ALL: u8 = 8;
fn word_mode(run: &Run) -> u8 {
    run.metric as u8 & (KEEP_ALL - 1)
}
// …and by how strict rules, in the bits above those.
const STRICTNESS_SHIFT: u32 = 4;
pub(crate) const fn strictness_bits(strictness: Strictness) -> u8 {
    (strictness as u8) << STRICTNESS_SHIFT
}
pub(crate) fn strictness_of(mode: u8) -> Strictness {
    Strictness::ALL[usize::from(mode >> STRICTNESS_SHIFT)]
}
fn strictness(run: &Run) -> Strictness {
    strictness_of(run.metric as u8)
}
fn breaks_all(run: &Run) -> bool {
    matches!(word_mode(run), 1 | 4 | 5)
}
fn keeps_all(run: &Run) -> bool {
    run.metric as u8 & KEEP_ALL != 0
}
// The last code point of a word that is no mark attached to the one before, and where it is — what UAX #14 asks of a
// boundary after it (LB9: a combining mark takes the class of the character it attaches to). None in marks alone.
fn last_base(word: &[u16]) -> Option<(usize, u32)> {
    // (…most words end in a printable ASCII character, which is none)
    if let Some(&last @ 0x20..=0x7E) = word.last() {
        return Some((word.len() - 1, last.into()));
    }
    let mut i = word.len();
    while i > 0 {
        let at = if i > 1 && (0xDC00..=0xDFFF).contains(&word[i - 1]) && (0xD800..=0xDBFF).contains(&word[i - 2]) { i - 2 } else { i - 1 };
        let cp = crate::font::code_points(&word[at..i]).next().unwrap_or(0x20);
        if !attaches(cp) {
            return Some((at, cp));
        }
        i = at;
    }
    None
}
// …and the UTF-16 unit it starts with, which says what `is_wide_unit` asks.
fn first_unit(cp: u32) -> u16 {
    u16::try_from(cp).unwrap_or(0xD7C0 + (cp >> 10) as u16)
}
// A text run ENDING in this unit leaves a break opportunity for whatever the next one starts with: a dash, a wide
// character, a ZERO WIDTH SPACE (ZW, which is there to be one: Chrome breaks
// `ab&#x200B;<b>cdcd</b>`), or a white-space character UAX #14 breaks after. That is
// not JS `\s`: of its 25 characters Chrome breaks after none of U+00A0, U+2007,
// U+202F (GL), U+FEFF (WJ) or U+000B — no UAX #14 case at all: a vertical tab is neither CSS white space nor a
// segment break, so there is no opportunity beside it to begin with (measured over all 25). None of them is CSS
// white space either, so each stays inside a word, where only this test sees it (and of the `0x09..=0x0D | 0x20`
// block only U+000B could ever be asked: the others end a word, so `is_ws_u16` cut it first).
fn ends_with_break(u: u16) -> bool {
    // (…asked of every word: most end in none of them, an ASCII letter, a comma or a full stop)
    if matches!(u, 0x21..=0x7E) {
        return u == 0x2D;
    }
    is_hyphen_unit(u)
        || is_wide_unit(u)
        || is_spacing_unit(u)
        || matches!(u, 0x09 | 0x0A | 0x0C | 0x0D | 0x20 | 0x2028 | 0x2029 | 0x3000)
}
// …or a soft hyphen, which its own line may break at too: the word ending in either is fitted to the line without the runs
// after it.
fn ends_word(u: u16) -> bool {
    u == SOFT_HYPHEN || ends_with_break(u)
}
// Where the PIECE starting at `u` ends: after the first hyphen or space the word may break at (`cuts_after`), which the piece
// keeps (`well-known` is `well-` then `known`), or at the word's end where there is none. Only those cut here: a
// wide character inside a piece is the unit loop's business (`break_unit_len`), not this one's, and the two cuts
// compose: pieces first, then units within each.
// A RUN of soft hyphens is ONE opportunity, ending the piece after the last of them (`aa&shy;&shy;bb` is `aa` then
// `bb`): cutting after the first would make the second a zero-wide piece of its own that decides the hyphen against
// nothing (Chrome: 88 tall where that cut gives 66) — and none before what glues to it (`&shy;!`, UAX #14 LB13: Chrome;
// Firefox breaks there). `soft`: at soft hyphens alone — `word-break: break-all` breaks at the rest as between any two
// characters.
fn piece_end(text: &[u16], u: usize, end: usize, soft: bool, strictness: Strictness) -> usize {
    let mut k = u;
    while k < end {
        if text[k] == SOFT_HYPHEN {
            k += text[k..end].iter().take_while(|&&c| c == SOFT_HYPHEN).count();
            if k == end || !crate::unicode::line_break_glues(SOFT_HYPHEN.into(), code_point(text, k, end), strictness) {
                return k;
            }
            continue;
        }
        if let Some(cut) = if soft { None } else { cuts_after(text, k, end, strictness) } {
            return cut;
        }
        k += 1;
    }
    end
}
// The ascent and descent a piece `text` of the TEXT run `run` needs on its line: its own face's, raised — its shift on
// them — to the deepest of the other faces its characters are set in (`Run::other_faces`, font.rs `run_vmax`). Asked of
// each piece as it lands, so only the line a character of another face is on is raised by it, as in Chrome and Firefox.
fn text_extent(run: &Run, text: &[u16]) -> (f64, f64) {
    let own = (run.asc, run.line_height - run.asc);
    let Some(shift) = run.other_faces else { return own };
    match crate::font::with_font(run.font, |m| m.run_vmax(text, run.size, run.central)).flatten() {
        Some((asc, desc)) => (own.0.max(asc + shift), own.1.max(desc - shift)),
        None => own,
    }
}

// How wide the ideographic spaces `text` ends in are.
fn ideographic_spaces(run: &Run, text: &[u16]) -> Option<f64> {
    let count = text.iter().rev().take_while(|&&u| u == IDEOGRAPHIC_SPACE).count();
    measure_word(run, &text[text.len() - count..])
}
// How many soft hyphens `text` ENDS in — the zero-wide tail a piece's last unit carries (`cut_end`) and a gap test
// leaves out (`note_nbsp_gaps`).
fn trailing_shys(text: &[u16]) -> usize {
    text.iter().rev().take_while(|&&c| c == SOFT_HYPHEN).count()
}
// A SOFT hyphen (U+00AD) is zero-wide (`font::zero_width`) and an opportunity wherever it sits; where the line breaks
// at it, it shows a hyphen — the bare `-` advance of its run's font, no letter-spacing after it (Chrome: `aaaa&shy;bbbb`
// under `letter-spacing: 2px` breaks at 56.02, not 58).
const SOFT_HYPHEN: u16 = 0xAD;
fn soft_hyphen_width(run: &Run) -> Option<f64> {
    measure_word(&Run { ls: 0.0, ws: 0.0, ..*run }, &[0x2D])
}
// What of a run's style decides where its words come apart into units: `word-break: keep-all`, `line-break`, and `white-space:
// break-spaces`, whose lines may break after every ideographic space (CSS Text 3 §3).
#[derive(Clone, Copy)]
struct Units {
    keep_all: bool,
    strictness: Strictness,
    spaces_break: bool,
}
impl Units {
    fn of(run: &Run) -> Units {
        Units { keep_all: keeps_all(run), strictness: strictness(run), spaces_break: breaks_spaces(run.ws_mode) }
    }
    fn ends_at(self, last: u32) -> bool {
        self.spaces_break && last == u32::from(IDEOGRAPHIC_SPACE)
    }
}
// The next break UNIT at `u` in `text[..end]`: a WIDE character is its
// own — which is what makes a Japanese paragraph wrap at all, having no spaces to break at — but for the punctuation that
// glues to it (`unicode::line_break_glues`: `（あ）、` is one unit), under `per_char`
// (`word-break: break-all`, `overflow-wrap: anywhere`) every character is one (but for the punctuation break-all's
// own rules glue to it, below), and otherwise a maximal run of
// non-wide characters is one unit — with the wide letters beside it under `keep-all`. A surrogate pair is never split, and a unit is never cut before what ATTACHES
// to the character before it — a combining mark, a variation selector, an emoji modifier, a tag character, a ZERO
// WIDTH JOINER — nor after a joiner, by the rules of the breaking at hand (`grapheme`):
// - LINE breaking (UAX #14) never breaks after a ZWJ, whatever follows (LB8a): `漢‍字‍か` is one unit (Chrome);
// - an emergency break INSIDE a word (`overflow-wrap: anywhere` / `break-word`) falls between GRAPHEME CLUSTERS
//   (UAX #29), and a ZWJ joins a cluster only from a pictograph — through any Extend after it — to a pictograph
//   (GB11): `🏳️‍🌈` and `👩🏽‍💻` stay whole there, `c‍d` breaks.
// An ideographic space ends one in a `break-spaces` text, whatever comes after it.
fn break_unit_len(text: &[u16], u: usize, end: usize, per_char: bool, grapheme: bool, units: Units) -> usize {
    let anywhere = units.strictness == Strictness::Anywhere;
    let cluster = |at: usize| cluster_end(text, at, end, grapheme || anywhere);
    let first = cluster(u);
    // (…what the next is beside: the character a joiner took in, of a cluster it did)
    let base = |at: usize, to: usize| if to - at > 2 { last_base(&text[at..to]).map_or(0x20, |(_, cp)| cp) } else { code_point(text, at, end) };
    if per_char {
        // …and under `word-break: break-all` (a per-character LINE break, not an emergency one) a unit runs on through
        // whatever the punctuation's own rules glue to it: `c.` is one unit, and so is `(c` (`line_break_glues`).
        let mut e = first;
        if !(grapheme || anywhere) {
            let mut last = u;
            while e < end && !units.ends_at(base(last, e)) && crate::unicode::line_break_glues(base(last, e), code_point(text, e, end), units.strictness) {
                (last, e) = (e, cluster(e));
            }
        }
        return e - u;
    }
    let (mut last, mut e) = (u, first);
    while e < end {
        let before = base(last, e);
        let beside = is_wide_unit(first_unit(before)) || is_wide_unit(text[e]);
        if beside {
            let next = code_point(text, e, end);
            let joined = !units.ends_at(before)
                && (crate::unicode::line_break_glues(before, next, units.strictness)
                    || !is_wide_unit(text[e]) && crate::unicode::sign_joins(before, next)
                    || units.keep_all && crate::unicode::keeps_together(before, next));
            if !joined {
                break;
            }
        }
        (last, e) = (e, cluster(e));
    }
    e - u
}
// The code point at `text[at]`, before `end` — a PAIRED surrogate's, or the unit itself.
pub(crate) fn code_point(text: &[u16], at: usize, end: usize) -> u32 {
    match (text[at], text.get(at + 1)) {
        (h @ 0xD800..=0xDBFF, Some(&l @ 0xDC00..=0xDFFF)) if at + 1 < end => 0x10000 + (((h as u32) - 0xD800) << 10) + ((l as u32) - 0xDC00),
        (c, _) => c as u32,
    }
}
// Where the character at `at` ends, with what attaches to it — and, across a joiner, with what the breaking at hand joins
// (`break_unit_len`). An unpaired high surrogate is a lone unit, exactly as `measure_run` slices it (a disagreement there
// would measure a slice the break did not cut).
pub(crate) fn cluster_end(text: &[u16], at: usize, end: usize, grapheme: bool) -> usize {
    let pict = crate::unicode::is_extended_pictographic;
    let len = |cp: u32| if cp > 0xFFFF { 2 } else { 1 };
    let first = code_point(text, at, end);
    let mut p = at + len(first);
    // (…nothing below the combining marks goes with what is before it, nor a Han character or a kana, and most of a text is those)
    if text[p.min(end)..end].first().is_none_or(|&u| u < 0x300 || crate::unicode::is_plain_cjk(u.into())) {
        return p;
    }
    let mut joined = first;
    let mut last = first;
    let mut after_zwj = false;
    // (…a flag's two letters, UAX #14 LB30a, UAX #29 GB12)
    if p < end && [first, code_point(text, p, end)].iter().all(|c| (0x1F1E6..=0x1F1FF).contains(c)) {
        p += 2;
    }
    while p < end {
        let c = code_point(text, p, end);
        if after_zwj {
            if grapheme && !(pict(joined) && pict(c)) {
                break;
            }
            joined = c;
            after_zwj = false;
        } else if c == 0x200D {
            after_zwj = true;
        } else if !(attaches(c) || is_one_syllable(last, c) || grapheme && matches!(c, 0x0E33 | 0x0EB3) && (0x0E00..=0x0EFF).contains(&first)) {
            // (…a Thai or a Lao AM, whose mark goes on the letter before it, in a grapheme cluster: GB9a)
            break;
        }
        last = c;
        p += len(c);
    }
    p
}
// Whether the conjoining jamo `next` is in the syllable of the jamo or the syllable `last` (UAX #29 GB6-GB8, UAX #14 LB26).
fn is_one_syllable(last: u32, next: u32) -> bool {
    if !matches!(next, 0x1100..=0x11FF | 0xA960..=0xD7FB) {
        return false;
    }
    let of = |cp: u32| match cp {
        0x1100..=0x115F | 0xA960..=0xA97C => 'L',
        0x1160..=0x11A7 | 0xD7B0..=0xD7C6 => 'V',
        0x11A8..=0x11FF | 0xD7CB..=0xD7FB => 'T',
        // (…a precomposed one, of a leading consonant and a vowel, or with a trailing one too)
        0xAC00..=0xD7A3 if (cp - 0xAC00) % 28 == 0 => 'V',
        0xAC00..=0xD7A3 => 'T',
        _ => ' ',
    };
    match of(next) {
        // (…a precomposed one after a leading consonant alone)
        _ if (0xAC00..=0xD7A3).contains(&next) => of(last) == 'L',
        'L' => of(last) == 'L',
        'V' => matches!(of(last), 'L' | 'V'),
        'T' => matches!(of(last), 'V' | 'T'),
        _ => false,
    }
}
// Whether `cp` attaches to the character before it, never a break unit of its own (UAX #14 LB9, UAX #29 GB9): a
// combining mark, a variation selector, an emoji modifier, a tag character.
fn attaches(cp: u32) -> bool {
    cp >= 0x300
        && match cp {
            0xFE00..=0xFE0F | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F | 0xE0100..=0xE01EF => true,
            // (…the kana, the ideographs, the Hangul syllables, their punctuation and forms, the emoji and the pictographs, which
            // most of what is asked past the letters are: none a mark, as none of `unicode::is_plain_cjk`'s is)
            0x3000..=0x3029 | 0x3041..=0x3096 | 0x30A0..=0x30FF | 0x3400..=0x9FFF | 0xAC00..=0xD7A3 | 0xFF00..=0xFFEF | 0x1F000..=0x1FBFF => false,
            _ => crate::unicode::is_combining_mark(cp),
        }
}
// A UTF-16 unit that starts a character a line may break on either side of (UAX #14's ID): a WIDE one of the metrics
// (`font::is_wide_char`), a halfwidth katakana, a pictograph (`☃`, and by their first surrogate the emoji of 1F000–1FBFF), an ideograph of planes 2
// and 3.
fn is_wide_unit(u: u16) -> bool {
    // (…asked of every character of every text: one compare for most)
    u >= 0x1100
        && (crate::font::is_wide_char(u.into())
            || matches!(u, 0xD83C..=0xD83E | 0xD840..=0xD8BF | 0xFF61..=0xFF9F)
            || (0x2300..0x2C00).contains(&u) && crate::unicode::is_ideographic(u.into()))
}

// The FLOAT CONTEXT of one block formatting context (§9.5): the margin boxes of the floats placed in
// it so far, in the OWNER's border-box frame (the frame `measure(owner)` lays its children in). A float
// never crosses a `starts_bfc` boundary, so each such block gets a fresh, empty context. `side` is
// FLOAT_LEFT / FLOAT_RIGHT.
//
// A float does cross every OTHER boundary: its containing block is its own parent, but the context it is
// recorded in — the one whose lines it shortens and whose `clear` it answers — is the nearest ancestor
// that establishes one, however many plain `<div>`s lie between (the everyday `.row > .col { float }`).
// Each block in between hands its children a fresh context of its own and `shifted`s what they leave in it
// into its own frame, so the rectangles arrive at the owner in the owner's frame however deep they started.
#[derive(Clone)]
struct FloatItem {
    side: u8,
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
    // What of that rectangle the lines beside it keep clear of, from its corner, where that is not all of it (`shape-outside`).
    shape: Option<FloatArea>,
}
// The area of a float with a shape: none for one that holds nothing.
type FloatArea = Option<Rc<Area>>;
impl FloatItem {
    // The same rectangle read in the frame one level up: the frame of a block that holds the box this
    // float was placed in. Every `measure` lays a subtree out relative to its own border box, so a float
    // that ESCAPES its parent (the parent establishes no context of its own) arrives in the parent's frame
    // and is shifted by where the parent itself landed.
    fn shifted(&self, dx: f64, dy: f64) -> FloatItem {
        FloatItem { side: self.side, left: self.left + dx, right: self.right + dx,
                    top: self.top + dy, bottom: self.bottom + dy, shape: self.shape.clone() }
    }
    // Whether a box with `clear` goes below it (CLEAR_LEFT / CLEAR_RIGHT / CLEAR_BOTH).
    fn cleared_by(&self, clear: u8) -> bool {
        clear == CLEAR_BOTH || clear == self.side
    }
    // …and whether it is `o`, to the bit.
    fn same(&self, o: &FloatItem) -> bool {
        self.side == o.side
            && [self.left, self.right, self.top, self.bottom].map(f64::to_bits) == [o.left, o.right, o.top, o.bottom].map(f64::to_bits)
            && match (&self.shape, &o.shape) {
                (Some(Some(a)), Some(Some(b))) => Rc::ptr_eq(a, b),
                (a, b) => a.is_some() == b.is_some() && a.as_ref().is_none_or(Option::is_none) && b.as_ref().is_none_or(Option::is_none),
            }
    }
}
// Whether two lists of floats are the same, one by one.
fn same_floats<'a>(a: impl IntoIterator<Item = &'a FloatItem>, b: impl IntoIterator<Item = &'a FloatItem>) -> bool {
    let (mut a, mut b) = (a.into_iter(), b.into_iter());
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if x.same(y) => {}
            _ => return false,
        }
    }
}
// The floats of a context that the layout of a box whose top is at `top` in its frame can meet: those reaching below that
// top — a band, a place for a float and a clearance line are each asked at a height, and none of them reads a float that
// ends above it (`float_band`, `float_fit_y`, `clearance_y`), and nothing in a box is asked above its top — but every one
// where a negative margin in it (`reaches_up`) can take a box or a line above that top.
fn floats_met(items: &[FloatItem], top: f64, reaches_up: bool) -> impl Iterator<Item = &FloatItem> {
    items.iter().filter(move |f| reaches_up || f.bottom > top || f.top > top)
}
// Whether a negative margin in box `i`'s formatting context can take a box or a line in it above its top: one on a box in
// it — but not in a box that starts a context of its own, a float or an out-of-flow box, whose contents meet none of its
// floats (a Bootstrap list group's `margin-bottom: -1px` items in a column floated beside a sidebar).
fn reaches_up(i: usize, inputs: &[Cell<Input>], children: &[Vec<usize>]) -> bool {
    let mut stack: Vec<usize> = children[i].clone();
    while let Some(c) = stack.pop() {
        let n = inputs[c].get();
        if n.mt < 0.0 || n.mb < 0.0 {
            return true;
        }
        if !n.starts_bfc && n.float_kind == 0 && n.out_of_flow == 0 {
            stack.extend_from_slice(&children[c]);
        }
    }
    false
}
// How many floats boxes `among` put in the formatting context they are in, being floats or holding some.
fn floats_among(among: &[usize], inputs: &[Cell<Input>], children: &[Vec<usize>]) -> usize {
    let (mut stack, mut floats) = (among.to_vec(), 0);
    while let Some(c) = stack.pop() {
        let n = inputs[c].get();
        if n.float_kind != 0 && !n.placed_after() {
            floats += 1;
        } else if n.in_flow() && !n.starts_bfc {
            stack.extend_from_slice(&children[c]);
        }
    }
    floats
}
struct FloatCtx {
    items: Vec<FloatItem>,
    // How much further down the box it is handed to would be if no margin that box passes out of its top were cut off by a
    // clearance: `clear` asks of a box where it would be without one (CSS 2 §9.5.2), its margin still in the run of the
    // boxes it is the first in — which is not where those are, once it is found to have one.
    lift: f64,
    // …and from which of the floats on they are placed in those boxes, and go where they go.
    adjoining: usize,
}
impl FloatCtx {
    fn new() -> Self {
        FloatCtx { items: Vec::new(), lift: 0.0, adjoining: 0 }
    }
    // These floats as a box whose corner is at `x`, `y` reads them, none of them placed in one it is the first in.
    fn around(&self, x: f64, y: f64) -> Self {
        FloatCtx { items: self.items.iter().map(|f| f.shifted(-x, -y)).collect(), lift: 0.0, adjoining: self.items.len() }
    }
    // …and as the first box in the one they are handed to does, whose content starts at `y`.
    fn around_first(&self, x: f64, y: f64) -> Self {
        FloatCtx { lift: self.lift, adjoining: self.adjoining, ..self.around(x, y) }
    }
    // Where a `clear` takes the first box in the one they are handed to, whose content starts at `top` — None where it has
    // no clearance: the floats it names all end above where it would be without. One placed in a box this is the first in
    // always gives it one (Chrome, Firefox): it goes down with that box's margin, and this one's would be part of it. (So
    // it goes below the others too, wherever it would be without.)
    // (Nor does it go higher than its own margin `mt` has it for a margin of a box in it, which §9.5.2 to the letter would
    // take it up to the float by: Chrome and Firefox.)
    fn clearance_of_first(&self, top: f64, mt: f64, clear: u8) -> Option<f64> {
        let (around, adjoining) = self.items.split_at(self.adjoining);
        if adjoining.iter().any(|f| f.cleared_by(clear)) {
            return Some(clearance_y(&self.items, top, clear));
        }
        let line = clearance_y(around, f64::NEG_INFINITY, clear);
        (line > top + self.lift).then_some(line.max(top + mt.min(0.0)))
    }
}

// The band [l, r] a box of height `h` starting at `y` has to itself: the content edges
// [left, right] moved in by every float overlapping [y, y + max(h, 1)).
fn float_band(items: &[FloatItem], y: f64, h: f64, left: f64, right: f64) -> (f64, f64) {
    let (l, r) = float_edges(items, y, h, left, right);
    (l, r.max(l))
}
// …and a line, which goes up to a float's shape (float_shapes.rs).
fn line_band(items: &[FloatItem], y: f64, h: f64, left: f64, right: f64) -> (f64, f64) {
    let (l, r) = line_edges(items, y, h, left, right);
    (l, r.max(l))
}
// …whose left edge, where the floats leave it no room, is the one a line starts from: in an rtl paragraph (`from_right`) the
// right one.
fn line_left(items: &[FloatItem], y: f64, h: f64, left: f64, right: f64, from_right: bool) -> f64 {
    let (l, r) = line_edges(items, y, h, left, right);
    if from_right { l.min(r) } else { l }
}
fn line_edges(items: &[FloatItem], y: f64, h: f64, left: f64, right: f64) -> (f64, f64) {
    edges_beside(items, y, h, left, right, |f, y, bottom| match &f.shape {
        None => Some([f.left, f.right]),
        Some(area) => area.as_ref()?.between(y - f.top, bottom - f.top).map(|[l, r]| [f.left + l, f.left + r]),
    })
}
// …or none where the floats leave less than nothing: those of the two sides overlap over it, or one is wider than the box
// itself. (Firefox; Chrome leaves a box beside one such float alone, 0 wide past the edge, and none beside two.)
fn band_beside(items: &[FloatItem], y: f64, h: f64, left: f64, right: f64) -> Option<(f64, f64)> {
    let edges = float_edges(items, y, h, left, right);
    (edges.0 <= edges.1 || edges == (left, right)).then_some(edges)
}
// The edges themselves, the right one before the left where the floats leave less than nothing.
fn float_edges(items: &[FloatItem], y: f64, h: f64, left: f64, right: f64) -> (f64, f64) {
    edges_beside(items, y, h, left, right, |f, _, _| Some([f.left, f.right]))
}
// …by what `reach` says a float takes from the one height to the other, of a line of no height as good as none: none for nothing.
fn edges_beside(items: &[FloatItem], y: f64, h: f64, left: f64, right: f64, reach: impl Fn(&FloatItem, f64, f64) -> Option<[f64; 2]>) -> (f64, f64) {
    let mut l = left;
    let mut r = right;
    let bottom = y + h.max(1.0);
    let down_to = y + h.max(1.0 / 64.0);
    for f in items {
        // (…one of no width narrows nothing, wherever it is: Chrome, Firefox)
        if f.bottom <= y || f.top >= bottom || f.right <= f.left {
            continue;
        }
        let Some([from, to]) = reach(f, y, down_to) else { continue };
        if f.side == FLOAT_LEFT {
            if to > l {
                l = to;
            }
        } else if f.side == FLOAT_RIGHT && from < r {
            r = from;
        }
    }
    (l, r)
}

// The first y at or below `y` where a band of height `h` is at least `w` wide (§9.5.1 rule 3) — where a
// float that doesn't fit beside the ones there drops to. The band only widens at a float bottom, so this
// scans those, not pixels.
fn float_fit_y(items: &[FloatItem], y: f64, w: f64, left: f64, right: f64, h: f64) -> f64 {
    fit_y(y, w, exceeds, [left, right], |at| float_band(items, at, h, left, right), |at| next_float_bottom(items, at))
}
// …and where a line too narrow for its first word starts: beside a shape it widens anywhere, and is tried a px further down each
// time (Chrome and Firefox) — or, past a hundred thousand of them, as many more. One that had come to more than its strut has as
// little as that again further down: from where it holds less than it `held`, which made it as tall.
fn line_fit_y(items: &[FloatItem], y: f64, w: f64, [left, right]: [f64; 2], taken: TakenTall, strut: f64) -> f64 {
    let h = taken.h;
    let band = |at: f64| {
        let tall = line_band(items, at, h, left, right);
        let holds = |w: f64, (l, r): (f64, f64)| !overflows(w, r - l);
        if at > y && h > strut && !holds(w, tall) && !holds(taken.held, line_band(items, at, 0.0, left, right)) {
            line_band(items, at, strut, left, right)
        } else {
            tall
        }
    };
    let next = |at: f64| {
        let below = next_float_bottom(items, at);
        let shaped = items.iter().any(|f| f.shape.is_some() && f.top < at + h.max(1.0) && f.bottom > at);
        if shaped { below.min(at + ((at - y) / 1e5).max(1.0)) } else { below }
    };
    fit_y(y, w, overflows, [left, right], band, next)
}
// …each by its own measure (`too_wide`), its own band and where the next place to try is.
fn fit_y(y: f64, w: f64, too_wide: fn(f64, f64) -> bool, [left, right]: [f64; 2], band: impl Fn(f64) -> (f64, f64), next: impl Fn(f64) -> f64) -> f64 {
    let mut at = y;
    loop {
        let (bl, br) = band(at);
        // (…what is wider than the whole box fits as well where nothing narrows it as anywhere further down, beside a float of no width too)
        if !too_wide(w, br - bl) || (bl <= left && br >= right) {
            return at;
        }
        let below = next(at);
        if below == at {
            return at;
        }
        at = below;
    }
}
// …the nearest float bottom below `y` (`y` where there is none).
fn next_float_bottom(items: &[FloatItem], y: f64) -> f64 {
    let next = items.iter().map(|f| f.bottom).filter(|&b| b > y).fold(f64::INFINITY, f64::min);
    if next.is_finite() { next } else { y }
}
// A box that starts its own context, as the band `[bl, br]` floats leave it in the content box `[cl, cr]` has it: its margins
// from the content edges, what of them the floats do not cover — so one beside a float narrower than its margin stands off the
// edge by that margin, and one beside a wider float touches it (Chrome and Firefox; §9.5 asks only that the border box
// not overlap the float's margin box).
fn beside_floats(cn: &Input, bl: f64, br: f64, cl: f64, cr: f64) -> Input {
    Input { ml: (cl + Input::m(cn.ml) - bl).max(0.0), mr: (br - cr + Input::m(cn.mr)).max(0.0), ..*cn }
}

// Where a box with `clear` starts: at or below every float bottom on the side(s) it named (`clear`:
// CLEAR_LEFT / CLEAR_RIGHT / CLEAR_BOTH) — and every top, where a bottom margin takes the bottom above that: such a float
// narrows nothing, and is there still to be cleared (Chrome, Firefox). The last one's top is the lowest (`place_float`).
fn clearance_y(items: &[FloatItem], y: f64, clear: u8) -> f64 {
    let mut out = items.iter().rfind(|f| f.cleared_by(clear)).map_or(y, |last| last.top.max(y));
    for f in items {
        if f.cleared_by(clear) && f.bottom > out {
            out = f.bottom;
        }
    }
    out
}

// A float's laid-out box, as placing it needs it: its side and `clear`, its border box and its margins.
struct FloatBox {
    side: u8,
    clear: u8,
    w: f64,
    h: f64,
    ml: f64,
    mr: f64,
    mt: f64,
    mb: f64,
    shape: Option<FloatArea>,
}
// Lay a float's subtree out (in a fresh context — a float starts its own BFC) in `content_w` of room. §10.3.5: its
// AUTO width SHRINKS TO FIT where a block's fills — its min-content widened to the room its containing block leaves
// it (its own margins off), capped at its max-content, and then through `used_width` for
// its min/max and the border-box floor like any declared one. That is `block_child_width`'s own `fit-content` arm,
// and an intrinsic-size KEYWORD on a float wants the same treatment as on any other box, so the one helper answers
// both — reading only `is_auto` would send `width: max-content` down the fit-content path, which is the same answer
// only while `intrinsic_widths_of` happens to PIN the keyword's figure (it returns early for a table before that
// pin). The walk marks such a float a MEASURED subtree, so a measure that fails is that gate having a hole rather
// than a shape to defer.
#[allow(clippy::too_many_arguments)]
fn measure_float(
    c: usize,
    content_w: f64,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
) -> FloatBox {
    let cn = inputs[c].get();
    // (…its width the parent's, an orthogonal one's its block size: `Input::outer`)
    let fw = if is_auto(cn.outer().width) || cn.width_kw != 0 {
        let room = (content_w - Input::m(cn.ml) - Input::m(cn.mr)).max(0.0);
        match content_sized_width(c, room, inputs, runs, run_texts, grids, children) {
            Some(w) => ratio_floor(c, used_width(&cn, w), inputs, runs, run_texts, grids, children),
            None => {
                failed.set(true);
                0.0
            }
        }
    } else {
        resolve_width(&cn, content_w)
    };
    measure(c, fw, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0);
    FloatBox {
        side: cn.float_kind,
        clear: cn.clear,
        w: boxes[c].w,
        h: boxes[c].h,
        ml: Input::m(cn.ml),
        mr: Input::m(cn.mr),
        mt: Input::m(cn.mt),
        mb: Input::m(cn.mb),
        shape: crate::float_shapes::area(&cn, [boxes[c].w, boxes[c].h], content_w),
    }
}
// Place a float whose MARGIN box hangs from `top0` (§9.5.1): no higher than the top of the float before it (rule 5) — so
// than any before it, `items` being in document order — below the floats it clears, then at the first y where the band is
// wide enough for it, against that band's edge on its side. The rectangle joins the context and the
// box's border-box origin comes back. Its own margins never collapse with anything (§8.3.1).
fn place_float(items: &mut Vec<FloatItem>, f: &FloatBox, top0: f64, cl: f64, cr: f64) -> (f64, f64) {
    let outer = outer_units(f.w, f.ml, f.mr);
    let outer_h = f.h + f.mt + f.mb;
    let mut mtop = items.last().map_or(top0, |last| top0.max(last.top));
    if f.clear != 0 {
        mtop = mtop.max(clearance_y(items, mtop, f.clear));
    }
    mtop = float_fit_y(items, mtop, outer, cl, cr, outer_h);
    let top = mtop + f.mt;
    let (band_l, band_r) = float_band(items, mtop, outer_h, cl, cr);
    let (left, right, x) = if f.side == FLOAT_LEFT { (band_l, band_l + outer, band_l + f.ml) } else { (band_r - outer, band_r, band_r - f.mr - f.w) };
    items.push(FloatItem { side: f.side, left, right, top: mtop, bottom: top + f.h + f.mb, shape: f.shape.clone() });
    (x, top)
}

// The lowest edge any float reaches — what a box that CONTAINS its floats (started the context) grows
// to. -inf when there are none, so `max` with the flow bottom is a no-op.
fn floats_bottom(items: &[FloatItem]) -> f64 {
    let mut b = f64::NEG_INFINITY;
    for f in items {
        if f.bottom > b {
            b = f.bottom;
        }
    }
    b
}

// A collapsing-margin SET: the largest positive and the smallest (most negative) adjoining margins.
// Its used value is `pos + neg` (CSS 2.1 §8.3.1), which is why adjoining margins DON'T sum.
#[derive(Clone, Copy)]
struct CMargin {
    pos: f64,
    neg: f64,
    // Whether the run starts at a clearance, which holds it in the block it is in: it does not collapse with the bottom
    // margin of that one (§8.3.1).
    cleared: bool,
}
impl CMargin {
    fn new() -> Self {
        CMargin { pos: 0.0, neg: 0.0, cleared: false }
    }
    fn of(m: f64) -> Self {
        let mut c = CMargin::new();
        c.add(m);
        c
    }
    fn add(&mut self, m: f64) {
        if m > self.pos {
            self.pos = m;
        }
        if m < self.neg {
            self.neg = m;
        }
    }
    fn merge(&mut self, o: CMargin) {
        if o.pos > self.pos {
            self.pos = o.pos;
        }
        if o.neg < self.neg {
            self.neg = o.neg;
        }
    }
    fn value(&self) -> f64 {
        self.pos + self.neg
    }
    // What this run would come to with `o` joined — asked where a box's position is wanted before the run
    // is actually advanced (a child that turns out to collapse through never joins it at all).
    fn peek(&self, o: CMargin) -> f64 {
        let mut c = *self;
        c.merge(o);
        c.value()
    }
}

// What a measured node exposes to its parent: its collapsed top and bottom margins (each a set, so the parent can go on
// collapsing), and whether the node collapses THROUGH (empty, no border/padding/height — its top and bottom margins are
// one and the same, and adjoining margins pass straight through it). `top_only` is the run ABOVE the box's own bottom
// margin — its top margin joined with its first children's, but NOT its own bottom (§8.3.1). It equals `top` for a
// non-through box; for a through box it is where the box is PLACED (its bottom margin still folds on to the next
// sibling) — so a `margin-top:5; margin-bottom:40` empty spacer sits 5 below, not 40.
#[derive(Clone, Copy)]
struct MInfo {
    top: CMargin,
    top_only: CMargin,
    bottom: CMargin,
    collapse_through: bool,
    // What a clearance has kept out of `top`, as `clear` asks of a box before it (`FloatCtx::lift`).
    cut: Option<Cut>,
}
impl MInfo {
    // A box whose margins are its own.
    fn apart(top: CMargin, bottom: CMargin) -> Self {
        MInfo { top, top_only: top, bottom, collapse_through: false, cut: None }
    }
    // …and as one whose boxes have no clearance.
    fn uncut(self) -> Self {
        let mut top_only = self.top_only;
        if let Some(cut) = self.cut {
            top_only.merge(cut.run);
        }
        MInfo { top_only, ..self }
    }
    // …and as one whose top is at a trimmed edge (`Input::margin_trim`), which keeps none of the run it is in.
    #[cold]
    fn trim_top(&mut self) {
        (self.top, self.top_only, self.cut) = (CMargin::new(), CMargin::new(), None);
        if self.collapse_through {
            self.bottom = CMargin::new();
        }
    }
}
// The run of margins that would collapse with a box's top if no box in it had clearance, from the first that has on —
// `open` as long as that goes through every box after it.
#[derive(Clone, Copy)]
struct Cut {
    run: CMargin,
    open: bool,
}
impl Cut {
    // …with the next box in the flow.
    fn then(mut self, next: &MInfo) -> Cut {
        if self.open {
            self.run.merge(next.uncut().top_only);
            self.open = next.collapse_through || next.cut.is_some_and(|c| c.open);
            if self.open {
                self.run.merge(next.bottom);
            }
        }
        self
    }
}

// ── The measure cache ────────────────────────────────────────────────────────────────────────────────────────────── A
// KEPT subtree — one the walk spliced back whole from the last kept pass (`walk.rs` `Prior`), not one of whose records
// changed — measured under the same record for its root (where it stands in the pass aside: `Input::at_rest`), at the
// same width and imposed height, at the same place in its formatting context's frame and among the same floats of that
// context, lays out exactly as it did last time: the same boxes relative to its root, the same writes into its records
// (the percentages its boxes resolve for their children), the same fragments on its lines, the same count of indefinite
// percentage heights read and the same floats of its own left in the context. So the first such measure of a chunk is
// KEPT and a later one under the same conditions PUT BACK (`measure`), instead of laying the subtree out again: a text
// edit relaid every row of a 1,500-row list to change one. Kept per chunk (a few conditions each: a flex item is measured at
// more than one size in a pass) and dropped with the chunk. What a put-back measure does NOT reproduce, on purpose: the
// intrinsic-width memo (`IW_MEMO`, pass-local — a later question asks again), and in the records it writes back, every
// field that names a POSITION in this pass — a record's parent, its run and grid start (the chunk may sit elsewhere
// than when it was kept) and the containing block an out-of-flow box names (this pass's patch, read only by `place`) —
// though not the area of a grid in the chunk, which the grid's measure leaves in it.
pub(crate) struct Measured {
    root: Input,
    w: u64,
    imposed_h: u64,
    // …and where the root stands in its formatting context's frame, which a box placed by the lines reads even with no
    // float to place it around (an out-of-flow box's static position is taken in that frame).
    bfc: [u64; 2],
    // …and the floats of that context it was laid out among, in that frame — a box beside them is laid out in the band
    // they leave, and a line around them: whether there were any, whether a margin in it can reach above it (`reaches_up`),
    // and those of them it met (`floats_met`) — and the floats it left there: put back with it, as a clearfix row's columns.
    beside: bool,
    // …and what a first box in it asks of them (`FloatCtx::lift`, and how many of them are placed in a box it is first in)
    lift: u64,
    adjoining: usize,
    reaches_up: bool,
    floats: Vec<FloatItem>,
    left: Vec<FloatItem>,
    info: MInfo,
    boxes: Vec<Box>,
    inputs: Vec<Input>,
    frags: Vec<(usize, Vec<FragRow>)>,
    inl_at: usize,
    // …and its text pieces — run indices counted from `runs_at`.
    texts: Vec<(usize, Vec<TextRow>)>,
    runs_at: usize,
    // …and the tracks of the grids in it (`grid::UsedTracks`).
    tracks: Vec<(usize, grid::UsedTracks)>,
    // …and the columns of the multi-column containers in it.
    columns: Vec<(usize, UsedColumns)>,
    // …and what the subgrids in it were handed, which their records name.
    handed: Vec<(u64, grid::HandedAxes)>,
    indef: u64,
    // …and the pass that last kept it or put it back (`MeasureCache::pass`).
    used: std::cell::Cell<u64>,
}
impl Measured {
    // What it holds, in ROWS: a record (its box, and its input but for the root's), a fragment, a text piece and a float
    // each one — what the cache's cap counts (see `MEASURED_ROWS_PER_PASS_ROW`).
    fn rows(&self) -> usize {
        self.boxes.len()
            + self.frags.iter().map(|(_, r)| r.len()).sum::<usize>()
            + self.texts.iter().map(|(_, r)| r.len()).sum::<usize>()
            + self.floats.len()
            + self.left.len()
            + self.tracks.len()
            + self.columns.iter().map(|(_, c)| c.rows()).sum::<usize>()
            + self.handed.len()
    }
}
#[derive(Default)]
pub(crate) struct MeasureCache {
    by_chunk: rustc_hash::FxHashMap<u32, Vec<Measured>>,
    // What the last checked pass found a kept measure to differ in (see `measure`), for the caller to report.
    pub(crate) mismatch: Option<String>,
    // How many measures have been put back, and how many kept, for the spec that pins a kept list to not being laid out
    // again (a geometry read cannot tell a put-back layout from a fresh one).
    pub(crate) put_back: u64,
    pub(crate) kept: u64,
    // …how many times the passes laid a box out, its contents with it, rather than answering for it: what a nesting that
    // doubles with its depth shows in, whatever its time.
    pub(crate) laid_out: u64,
    // …and how many rows the kept measures hold between them (`Measured::rows`), and how many fragments and text pieces the
    // last pass laid out — what the cap is counted against beside the records of the pass keeping one (see
    // `MEASURED_ROWS_PER_PASS_ROW`).
    rows: usize,
    pass_pieces: usize,
    // …and how many passes it has been installed for, the current one's number (`Measured::used`).
    pass: u64,
}
impl MeasureCache {
    pub(crate) fn rows(&self) -> usize {
        self.rows
    }
    // …and those of chunk `id`'s measures `stale` picks.
    fn drop_where(&mut self, id: u32, stale: impl Fn(&Measured) -> bool) {
        if let Some(list) = self.by_chunk.get_mut(&id) {
            let rows = &mut self.rows;
            list.retain(|k| {
                let gone = stale(k);
                if gone {
                    *rows -= k.rows();
                }
                !gone
            });
        }
    }
    pub(crate) fn forget(&mut self, id: u32) {
        if let Some(list) = self.by_chunk.remove(&id) {
            self.rows -= list.iter().map(Measured::rows).sum::<usize>();
        }
    }
    // …and every chunk's.
    pub(crate) fn forget_all(&mut self) {
        self.by_chunk.clear();
        self.rows = 0;
    }
}
const MEASURED_PER_CHUNK: usize = 4;
// A kept measure holds its chunk's WHOLE subtree, the chunks nested in it included — so a measure taken INSIDE one being
// kept is not kept itself: putting the outer one back puts it back too, and one kept at every level of a nest held the
// records under it once per level, copied on every pass that laid the nest out. (A cap on those copies kept the measures
// of the outermost chunks a pass happened to meet first and refused the rest: on an Avo page most chunks a pass laid out
// had none, and were laid out on the next pass again.) A chunk nested in a kept one gets a measure of its own the pass
// the outer one changes, as the outer one is laid out then with no measure to put back — and with one being kept, but
// none of the chunks in it the pass after. What the cache holds is still capped at this many times what the pass keeping
// one lays out, both counted in ROWS — a record, a fragment, a text piece and a float each one (`Measured::rows`):
// counted by its records alone, a text-heavy page's few blocks of many lines each held their lines without limit — and a
// chunk is not kept the pass it is first placed, since one packed afresh on every edit (a wrapper on the edit's spine)
// never comes back. The measures of the chunks the pass does not place are gone by then (walk_reuse.rs `chunks`): held
// on to, a list walked afresh filled the cap with those of chunks it had just replaced. The pieces counted are the LAST
// laid-out pass's (this one's are known only at its end), so a page that shrank keeps the larger cap a pass longer.
const MEASURED_ROWS_PER_PASS_ROW: usize = 4;
// Where a pass placed a chunk, by the record of its root: the chunk, its records (the root's included), where its
// runs, grid values and inline entries start, and whether the root's own run range and grid are among them.
#[derive(Clone, Copy)]
pub(crate) struct ChunkRoot {
    pub(crate) id: u32,
    pub(crate) n: usize,
    pub(crate) runs_at: usize,
    pub(crate) grids_at: usize,
    pub(crate) inl_at: usize,
    pub(crate) root_runs: bool,
    pub(crate) root_grid: bool,
    // …and whether this is the first pass that places it (see `MEASURED_ROWS_PER_PASS_ROW`).
    pub(crate) fresh: bool,
}
impl Input {
    // A chunk root's record as a kept measure is keyed on it (`Measured::root`): what names a POSITION in the pass made
    // the chunk's own — its run and grid start counted from the chunk's — or cleared where a measure reads none of it —
    // its parent (which only builds the child lists) and its containing block (which only `place` reads). Keyed on the
    // positions themselves, anything inserted before a kept list cost every row after it its measure.
    fn at_rest(mut self, root: &ChunkRoot) -> Input {
        self.parent = -1;
        if root.root_runs {
            self.run_start -= root.runs_at as i32;
        }
        if root.root_grid {
            self.grid_start -= root.grids_at as i32;
        }
        self.cb_index = CB_NONE;
        self.area_start = -1;
        self.place_start = -1;
        self.cb_rect = [0.0; 4];
        self
    }
}
struct MeasurePass {
    cache: MeasureCache,
    roots: Vec<Option<ChunkRoot>>,
    check: bool,
    // …and whether the pass is laying out a chunk whose measure it will keep (see `MEASURED_ROWS_PER_PASS_ROW`).
    keeping: bool,
    answers: Answers,
}
impl MeasurePass {
    // Whether a measure of `rows` more fits under the cap of a pass of `records` (see `MEASURED_ROWS_PER_PASS_ROW`).
    fn room_for(&self, rows: usize, records: usize) -> bool {
        self.cache.rows + rows <= MEASURED_ROWS_PER_PASS_ROW * (records + self.cache.pass_pieces)
    }
}
thread_local! {
    static MEASURE_PASS: std::cell::RefCell<Option<MeasurePass>> = const { std::cell::RefCell::new(None) };
}
// The pass's cache, lent to the thread for the pass and handed back when the guard drops.
struct MeasureCacheGuard<'a>(&'a mut MeasureCache);
impl<'a> MeasureCacheGuard<'a> {
    fn install(cache: &'a mut MeasureCache, roots: Vec<Option<ChunkRoot>>, check: bool, records: usize) -> Self {
        let mut taken = std::mem::take(cache);
        taken.pass += 1;
        MEASURE_PASS.with(|m| *m.borrow_mut() = Some(MeasurePass { cache: taken, roots, check, keeping: false, answers: Answers::of(records) }));
        MeasureCacheGuard(cache)
    }
}
impl Drop for MeasureCacheGuard<'_> {
    fn drop(&mut self) {
        if let Some(p) = MEASURE_PASS.with(|m| m.borrow_mut().take()) {
            *self.0 = p.cache;
            self.0.laid_out += p.answers.laid_out;
        }
    }
}
// A subtree's layout state, for the check and for a layout that is a question (`orthogonal_box`): its records, boxes,
// fragments, text pieces, grid tracks, columns, lines on a strip and the indefinite-percentage count.
struct MeasureState {
    inputs: Vec<Input>,
    boxes: Vec<Box>,
    frags: Vec<Vec<FragRow>>,
    texts: Vec<Vec<TextRow>>,
    tracks: Vec<(usize, grid::UsedTracks)>,
    columns: Vec<(usize, UsedColumns)>,
    lines: StripLines,
    indef: u64,
}
impl MeasureState {
    fn of(i: usize, n: usize, inputs: &[Cell<Input>], boxes: &[Box]) -> Self {
        MeasureState {
            inputs: (i..i + n).map(|c| inputs[c].get()).collect(),
            boxes: boxes[i..i + n].to_vec(),
            frags: (i..i + n).map(frags_of).collect(),
            texts: (i..i + n).map(texts_of).collect(),
            tracks: tracks_in(i..i + n),
            columns: columns_in(i..i + n),
            lines: StripLines::of(i..i + n),
            indef: INDEF_PCT_H_READS.with(|c| c.get()),
        }
    }
    fn restore(&self, i: usize, inputs: &[Cell<Input>], boxes: &mut [Box]) {
        for (k, x) in self.inputs.iter().enumerate() {
            inputs[i + k].set(*x);
        }
        boxes[i..i + self.boxes.len()].copy_from_slice(&self.boxes);
        for (k, rows) in self.frags.iter().enumerate() {
            store_frags(i + k, rows.clone());
        }
        for (k, rows) in self.texts.iter().enumerate() {
            store_texts(i + k, rows.clone());
        }
        put_back_tracks(i, self.boxes.len(), &self.tracks);
        put_back_columns(i, self.boxes.len(), &self.columns);
        self.lines.restore(i..i + self.boxes.len());
        INDEF_PCT_H_READS.with(|c| c.set(self.indef));
    }
    // (…the root's box by its SIZE only: its position is its caller's.)
    fn differs_from(&self, o: &MeasureState) -> Option<String> {
        for k in 0..self.boxes.len() {
            let (a, b) = (&self.boxes[k], &o.boxes[k]);
            if if k == 0 { a.w != b.w || a.h != b.h } else { a != b } {
                return Some(format!("record +{k} box {a:?}, laid out {b:?}"));
            }
            // (…but for the basis its parent hands it anew each time it is laid out, `group_pct_h`)
            if !self.inputs[k].same(&Input { group_pct_h: self.inputs[k].group_pct_h, ..o.inputs[k] }) {
                return Some(format!("record +{k} written differently"));
            }
            if self.frags[k] != o.frags[k] {
                return Some(format!("record +{k} fragments {:?}, laid out {:?}", self.frags[k], o.frags[k]));
            }
        }
        if self.tracks != o.tracks {
            return Some(format!("grid tracks {:?}, laid out {:?}", self.tracks, o.tracks));
        }
        if self.columns != o.columns {
            return Some(format!("columns {:?}, laid out {:?}", self.columns, o.columns));
        }
        // (…WHETHER one was read, which is all the layout around it asks: a grid counts what its items' first measures read
        // once)
        ((self.indef > 0) != (o.indef > 0)).then(|| format!("indefinite percentage reads {} against {}", self.indef, o.indef))
    }
}
// Records `i..i + n` holding the grid tracks `tracks` (`(offset, tracks)`) and no others.
fn put_back_tracks(i: usize, n: usize, tracks: &[(usize, grid::UsedTracks)]) {
    for (off, _) in tracks_in(i..i + n) {
        store_tracks(i + off, None);
    }
    for (off, held) in tracks {
        store_tracks(i + off, Some(held.clone()));
    }
}
// …and the columns `columns`.
fn put_back_columns(i: usize, n: usize, columns: &[(usize, UsedColumns)]) {
    for (off, _) in columns_in(i..i + n) {
        store_columns(i + off, None);
    }
    for (off, held) in columns {
        store_columns(i + off, Some(held.clone()));
    }
}
fn frags_of(i: usize) -> Vec<FragRow> {
    FRAG_PASS.with(|m| m.borrow().as_ref().and_then(|p| p.rows.get(i).cloned()).unwrap_or_default())
}
fn texts_of(i: usize) -> Vec<TextRow> {
    FRAG_PASS.with(|m| m.borrow().as_ref().and_then(|p| p.texts.as_ref()).and_then(|t| t.get(i).cloned()).unwrap_or_default())
}

// ── The answers of a pass ────────────────────────────────────────────────────────────────────────────────────────────
// A container asks a box more than once: how tall it comes to by itself, then at the height its line or its area gives it
// — and is asked so itself. Laid out again each time, a box under `n` such containers is laid out 2^n times. So a pass
// keeps what each box with others in it came to under each set of conditions it was asked under (`Answer`), and lays it
// out again only where its CONTENTS are wanted and stand as laid out under other conditions: once a layout of its
// container, however many times it was asked about. A block in its container's flow is asked once anyway, and keeps none
// (`measure_flowed`).
//
// A box's own figures are an `Answer`'s to give; its contents' — their boxes, records and fragments — are kept nowhere
// but in place, as the last layout of it left them (`Answers::stands`). Only a layout of the box writes those, which
// ends what stood; what writes them past one — a cell's contents moved to its baseline, a kept measure put back over the
// boxes in it — says so (`contents_moved`, `measure_chunk`). What its parent writes in the box's OWN row (its place, its
// margins, a height it is stretched to) is none of them: an answer gives the box's figures anew.
//
// The conditions are all that a layout reads from outside the box: its width, the height imposed on it, the width a spanner
// takes there (`columns::spanner_room`), how tall a column it may be cut into is (`columns::column_bound`) and the record
// its parent resolved for it, every record inside it being written by the layout itself, on the way down. A box asked with
// floats around it, which are too many to key on, is laid out each time; any other is asked in a formatting context of
// its own, whose frame starts at it and whose floats nobody reads after.
#[derive(Clone, Copy, PartialEq)]
struct Asked {
    w: u64,
    imposed_h: u64,
    // …and, on the strip of a multi-column container, the width of a spanner in it and the height of a column.
    spanner: u64,
    column: u64,
}
struct Answer {
    record: Input,
    laid: Box,
    info: MInfo,
    // …how many indefinite percentage heights were read in it.
    indef: u64,
}
struct Answers {
    given: Vec<Answer>,
    // …what each was asked under, beside its record, and the answer given for the same box before it, as in `last` — apart
    // from the answers, as a box asked at many widths is looked for among all of its own.
    asked: Vec<(Asked, u32)>,
    // By record, in `given`, counted from 1: the last answer given for it, and the one its contents stand as — 0 for none.
    last: Vec<u32>,
    stands: Vec<u32>,
    laid_out: u64,
    // By record, how tall it is at the least (`least_height`), once one is asked.
    least: Vec<f64>,
    // …and how far from where its margin would put it among floats it was last found to be, once one is, a first descendant
    // keeping its own (`measure_among_floats!`).
    cuts: Vec<f64>,
}
// How many answers a pass keeps before it starts afresh: what it forgets it lays out again.
const ANSWERS_KEPT: usize = 1 << 15;
// …and among how many of a box's last ones an answer is looked for, which costs less than laying it out: a box nested beside
// floats is asked at more widths than that, and hardly at one of them twice.
const ASKED_LOOKED_AT: usize = 1 << 8;
impl Answers {
    fn of(records: usize) -> Answers {
        Answers { given: Vec::new(), asked: Vec::new(), last: vec![0; records], stands: vec![0; records], laid_out: 0, least: Vec::new(), cuts: Vec::new() }
    }
    // What box `i` came to where it was asked the same: its answer, and whether its contents stand as that one left them.
    fn find(&self, i: usize, asked: Asked, record: &Input) -> Option<(&Answer, bool)> {
        let mut at = self.last[i];
        for _ in 0..ASKED_LOOKED_AT {
            if at == 0 {
                break;
            }
            let (under, before) = self.asked[at as usize - 1];
            let answer = &self.given[at as usize - 1];
            if under == asked && answer.record.same(record) {
                return Some((answer, self.stands[i] == at));
            }
            at = before;
        }
        None
    }
    // …and the answer a layout of it has just given, which its contents stand as.
    fn give(&mut self, i: usize, asked: Asked, answer: Answer) {
        if self.given.len() >= ANSWERS_KEPT {
            self.given.clear();
            self.asked.clear();
            self.last.fill(0);
            self.stands.fill(0);
        }
        self.given.push(answer);
        self.asked.push((asked, self.last[i]));
        self.last[i] = self.given.len() as u32;
        self.stands[i] = self.last[i];
    }
    fn cut_of(&self, i: usize) -> f64 {
        self.cuts.get(i).copied().unwrap_or(0.0)
    }
    fn cut(&mut self, i: usize, by: f64) {
        self.cuts.resize(self.last.len(), 0.0);
        self.cuts[i] = by;
    }
}
// How tall a box's border box is at the least, whatever width it is laid out at: its borders and padding, and of the blocks
// and lines in it what their declarations say — a line for a block of text, as tall as the tallest box on one, a block's
// children one under the other, the tallest of a flex container's or a grid's items, or a table's cells — and nothing for what
// those don't tell (a percentage, a ratio, a grid whose rows are given, …). Reckoned for all the records at once, a child
// after its parent in them.
fn least_height(i: usize, inputs: &[Cell<Input>], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> f64 {
    with_answers(|a| {
        if a.least.is_empty() {
            a.least = least_heights(inputs, run_texts, grids, children);
        }
        a.least[i]
    })
    .unwrap_or(0.0)
}
fn least_heights(inputs: &[Cell<Input>], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Vec<f64> {
    let mut least = vec![0.0; inputs.len()];
    // …and how far up the negative margins in it may pull what follows it — its own alone where its contents' stay in it —
    // and the least the tallest float in it is that no box in it contains: the box that establishes its formatting context
    // does (CSS 2.2 §10.6.7).
    let mut pulls = vec![0.0f64; inputs.len()];
    let mut floats = vec![0.0f64; inputs.len()];
    for i in (0..inputs.len()).rev() {
        let n = inputs[i].get();
        let edge = |k: usize, v: f64| if n.edge_frac[k] == 0.0 && n.edge_math[k] == NO_MATH { Input::m(v) } else { f64::NAN };
        let pull = |k: usize, v: f64| match edge(k, v) {
            v if v.is_nan() => f64::INFINITY,
            v => (-v).max(0.0),
        };
        let within = children[i].iter().map(|&c| pulls[c]).sum::<f64>();
        pulls[i] = pull(0, n.mt) + pull(2, n.mb) + if n.starts_bfc { 0.0 } else { within };
        // (…an item of a flex container or a grid being no float, whatever it declares)
        let floated = |k: &Input| k.float_kind != 0 && !matches!(n.display, DISPLAY_FLEX | DISPLAY_GRID);
        for &c in children[i].iter() {
            let k = inputs[c].get();
            let held = if k.out_of_flow != 0 { 0.0 } else if floated(&k) { least[c] } else if k.starts_bfc { 0.0 } else { floats[c] };
            floats[i] = floats[i].max(held);
        }
        // (…of the boxes that are as tall as the tallest thing in them, at the least)
        let holds_tallest = match n.display {
            DISPLAY_FLEX => n.flex_main_is_x,
            DISPLAY_GRID => grid::rows_fit_items(&n, grids),
            DISPLAY_TABLE | DISPLAY_TABLE_ROW_GROUP | DISPLAY_TABLE_ROW => true,
            _ => false,
        };
        let block = if n.replaced { !is_auto(n.height) } else { holds_tallest || matches!(n.display, DISPLAY_BLOCK | DISPLAY_TEXT_BLOCK | DISPLAY_FLEX) };
        let block = block && !n.form_control;
        let told = n.height_kw == 0 && n.height_bound_kw == [0; 2] && !n.pct_size(1) && !n.pct_size(5) && is_auto(n.contain_size[1]);
        if !block || !told || n.orthogonal || n.multicol() || n.line_clamp > 0 || n.aspect > 0.0 {
            continue;
        }
        let edges = Input::m(edge(4, n.pt)) + Input::m(edge(6, n.pb)) + n.bt + n.bb;
        let sized = |h: f64| if n.border_box { h } else { h + edges };
        // (…a table's rows and their groups as tall as their cells, whatever they declare)
        let rows = matches!(n.display, DISPLAY_TABLE_ROW_GROUP | DISPLAY_TABLE_ROW);
        // (…an item of a flex container's column by its content where that is its size in it, not by its `flex-basis`)
        let shrinks = |k: Input| {
            let content_sized = k.auto_basis();
            n.display == DISPLAY_FLEX && !n.flex_main_is_x && !(content_sized && !k.scroll_container())
        };
        let height = |c: usize| if shrinks(inputs[c].get()) { 0.0 } else { least[c] };
        let in_flow = || children[i].iter().filter(|&&c| !floated(&inputs[c].get()) && inputs[c].get().out_of_flow == 0);
        let tallest = || in_flow().map(|&c| height(c) - pulls[c]).fold(0.0, f64::max);
        let flow = if !is_auto(n.height) && !rows {
            sized(n.height).max(edges)
        } else if holds_tallest {
            edges + tallest()
        } else if n.display == DISPLAY_TEXT_BLOCK {
            let lines = n.run_start.max(0) as usize..(n.run_start + n.run_count).max(0) as usize;
            let word = |c: &u16| char::from_u32(u32::from(*c)).is_some_and(char::is_alphanumeric);
            let text = run_texts.get(lines).is_some_and(|texts| texts.iter().flatten().any(|text| text.iter().any(word)));
            edges + if text && !n.ignores_strut { n.strut_lh } else { 0.0 }.max(tallest())
        } else {
            // (…of a flex container's column that wraps no more than its tallest item, which any of the others may be on a line with)
            let heights = in_flow().map(|&c| height(c));
            let stacked = if n.display == DISPLAY_FLEX && n.flex_wrap { heights.fold(0.0, f64::max) } else { heights.sum() };
            edges + (stacked - in_flow().map(|&c| pulls[c]).sum::<f64>()).max(0.0)
        };
        let contains = n.starts_bfc && is_auto(n.height);
        let content = if contains { flow.max(edges + floats[i] - within) } else { flow };
        least[i] = if is_auto(n.max_h) || rows { content } else { content.min(sized(n.max_h).max(edges)) };
    }
    least
}
fn with_answers<T>(f: impl FnOnce(&mut Answers) -> T) -> Option<T> {
    MEASURE_PASS.with(|m| m.borrow_mut().as_mut().map(|p| f(&mut p.answers)))
}
// Box `i` is laid out: what it was laid out as ends with it.
fn laying_out(i: usize) {
    with_answers(|a| {
        a.stands[i] = 0;
        a.laid_out += 1;
    });
}
// What moved inside box `i` since it was laid out: its contents stand as no answer.
fn contents_moved(i: usize) {
    with_answers(|a| a.stands[i] = 0);
}
// Box `i`'s answer to what it is asked, where the pass has one, written in its row: its margins, and whether its contents
// stand as that layout left them — which `contents` requires.
fn answered(i: usize, asked: Asked, record: &Input, contents: bool, boxes: &mut [Box]) -> Option<(MInfo, bool)> {
    with_answers(|a| {
        let (answer, stands) = a.find(i, asked, record).filter(|&(_, stands)| stands || !contents)?;
        boxes[i] = boxes[i].laid_out_as(answer.laid);
        INDEF_PCT_H_READS.with(|n| n.set(n.get() + answer.indef));
        Some((answer.info, stands))
    })
    .flatten()
}

// A LINE-CLAMP CONTAINER being laid out (CSS Overflow 4 §5.3.1, `Input::line_clamp`): the in-flow line boxes of its block
// formatting context counted in tree order — those of a box establishing an independent one skipped — to the CLAMP POINT,
// the first clamp opportunity after the Nth: between that line and the next one in its inline formatting context, or between
// the block-level box it ends and the in-flow one after it. A block container holding that point leaves everything after it
// out of its automatic height, the container included; the content after it is laid out where it would be all the same,
// and is visually suppressed: not painted and not hit, though still scrollable overflow, as Chrome and Firefox scroll it.
// One mark per box that counted lines or put the point before itself, by record — so a box measured again first takes its
// own and later records' marks back (`rewind`), and the count stays the one of the boxes laid out last, whatever order the
// measures asked them in.
struct LineClampPass {
    max: u32,
    marks: Vec<ClampMark>,
}
#[derive(Clone, Copy)]
struct ClampMark {
    record: usize,
    lines: u32,
    // …whether the point is in this box: after its `lines`th line (a text block's), or right BEFORE it (`before`, the box
    // after the one the Nth line ended).
    clamps: bool,
    before: bool,
}
impl LineClampPass {
    fn counted(&self) -> u32 {
        self.marks.iter().map(|m| m.lines).sum()
    }
    fn clamped(&self) -> bool {
        self.marks.iter().any(|m| m.clamps)
    }
    // (…the marks of records from `record` on — but where `own` is false, a mark that puts the point before `record`
    // itself, which its parent's flow made and its own measure must not take back)
    fn rewind(&mut self, record: usize, own: bool) {
        self.marks.retain(|m| m.record < record || (m.record == record && m.before && !own));
    }
}
thread_local! {
    static LINE_CLAMP: std::cell::RefCell<Option<LineClampPass>> = const { std::cell::RefCell::new(None) };
}
// How many line-clamp containers are being laid out, on any thread: the gate in front of the thread's count, so a page with
// none — nearly every one — pays a plain load per ask rather than a thread-local lookup.
static LINE_CLAMP_PASSES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn line_clamp_passes() -> bool {
    LINE_CLAMP_PASSES.load(std::sync::atomic::Ordering::Relaxed) > 0
}
fn line_clamping() -> bool {
    line_clamp_passes() && LINE_CLAMP.with(|l| l.borrow().is_some())
}
// The count, for the measure of record `i` (`n`), and what it was before, restored when the measure ends: a line-clamp
// container counts afresh, a box establishing an independent formatting context inside one counts nothing (its lines are
// not the container's: §5.2 "the contents of descendants that establish independent formatting contexts are skipped over"),
// and any other box takes its own marks back to count again.
enum LineClampScope {
    Within,
    Suspended(Option<LineClampPass>),
    Container(Option<LineClampPass>),
}
impl LineClampScope {
    fn enter(i: usize, n: &Input) -> Self {
        use std::sync::atomic::Ordering;
        if n.line_clamp > 0 {
            LINE_CLAMP_PASSES.fetch_add(1, Ordering::Relaxed);
            return LineClampScope::Container(LINE_CLAMP.with(|l| l.replace(Some(LineClampPass { max: n.line_clamp, marks: Vec::new() }))));
        }
        if !line_clamp_passes() {
            return LineClampScope::Within;
        }
        LINE_CLAMP.with(|l| {
            let mut l = l.borrow_mut();
            // (…one laid out again from its last lines on, those counted already: `TRIM_LAID`)
            let Some(pass) = l.as_mut().filter(|_| n.margin_trim & TRIM_LAID == 0) else {
                return LineClampScope::Within;
            };
            if n.starts_bfc || n.replaced || !matches!(n.display, DISPLAY_BLOCK | DISPLAY_TEXT_BLOCK) {
                return LineClampScope::Suspended(l.take());
            }
            pass.rewind(i, false);
            LineClampScope::Within
        })
    }
}
impl Drop for LineClampScope {
    fn drop(&mut self) {
        let saved = match self {
            LineClampScope::Within => return,
            LineClampScope::Suspended(saved) => saved.take(),
            LineClampScope::Container(saved) => {
                LINE_CLAMP_PASSES.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
                saved.take()
            }
        };
        LINE_CLAMP.with(|l| l.replace(saved));
    }
}
// A text block's `lines` counted: the line the point falls after, where it falls inside this block — past which the block's
// content height does not reach, and from which its last baseline is taken.
fn line_clamp_lines(i: usize, lines: usize) -> Option<usize> {
    if !line_clamp_passes() {
        return None;
    }
    LINE_CLAMP.with(|l| {
        let mut l = l.borrow_mut();
        let pass = l.as_mut()?;
        if pass.clamped() {
            return None;
        }
        let left = pass.max.saturating_sub(pass.counted());
        let lines = lines as u32;
        let clamps = lines > left;
        pass.marks.push(ClampMark { record: i, lines: lines.min(left), clamps, before: false });
        clamps.then_some(left as usize)
    })
}
// Where a block's flow stands before its in-flow child `c` (None after the last): whether the clamp point is behind it — in
// an earlier child of this block, or right here, before `c`, the Nth line having ended the child before it — where the block
// did not enter clamped (`entered`: a box after the point is laid out as it would be).
fn line_clamp_behind(c: Option<usize>, entered: bool) -> bool {
    if entered || !line_clamp_passes() {
        return false;
    }
    LINE_CLAMP.with(|l| {
        let mut l = l.borrow_mut();
        let Some(pass) = l.as_mut() else {
            return false;
        };
        if let Some(c) = c {
            pass.rewind(c, true);
        }
        if pass.clamped() {
            return true;
        }
        match c {
            Some(c) if pass.counted() >= pass.max => {
                if let Some(last) = pass.marks.iter().rev().find(|m| m.lines > 0) {
                    clamp_after(last.record, last.lines as usize - 1);
                }
                pass.marks.push(ClampMark { record: c, lines: 0, clamps: true, before: true });
                true
            }
            _ => false,
        }
    })
}
fn line_clamped() -> bool {
    line_clamp_passes() && LINE_CLAMP.with(|l| l.borrow().as_ref().is_some_and(LineClampPass::clamped))
}

// Measure node `i`: its box, and its contents laid out in it.
#[allow(clippy::too_many_arguments)]
fn measure(
    i: usize,
    w: f64,
    imposed_h: f64,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
    fc: &mut FloatCtx,
    bfc_x: f64,
    bfc_y: f64,
) -> MInfo {
    measure_as(true, i, w, imposed_h, inputs, runs, run_texts, grids, children, boxes, failed, fc, bfc_x, bfc_y).0
}
// …or its box alone, its contents wherever its last layout left them — for a container that may yet lay it out at another
// size — and whether that is where `measure` would: where it is not, and the size was the right one, `measure` is owed.
#[allow(clippy::too_many_arguments)]
fn measure_box(
    i: usize,
    w: f64,
    imposed_h: f64,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
) -> (MInfo, bool) {
    measure_as(false, i, w, imposed_h, inputs, runs, run_texts, grids, children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0)
}
#[allow(clippy::too_many_arguments)]
fn measure_as(
    contents: bool,
    i: usize,
    w: f64,
    imposed_h: f64,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
    fc: &mut FloatCtx,
    bfc_x: f64,
    bfc_y: f64,
) -> (MInfo, bool) {
    if inputs[i].get().orthogonal {
        return measure_orthogonal(contents, i, w, imposed_h, inputs, runs, run_texts, grids, children, boxes, failed);
    }
    measure_in_frame(contents, i, w, imposed_h, inputs, runs, run_texts, grids, children, boxes, failed, fc, bfc_x, bfc_y)
}
// An ORTHOGONAL FLOW ROOT (`Input::orthogonal`) asked by its parent for its box at the parent's `w` — the root's block
// size — and, where the parent imposes one, the parent's height, its inline size: laid out in its own frame at that inline
// size or at its own (`orthogonal_inline_size`), then at the parent's width where that is not the block size it came to
// (a stretch), and handed back the parent's way round. It establishes an independent formatting context (CSS Writing
// Modes 4 §7.3): no float around it reaches in, and no baseline of its lines is one along the parent's.
#[allow(clippy::too_many_arguments)]
fn measure_orthogonal(
    contents: bool,
    i: usize,
    w: f64,
    imposed_h: f64,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
) -> (MInfo, bool) {
    // (…a height its parent imposes being its inline size, held as its own frame's width while it is laid out)
    let mut held = Held::new(inputs);
    if imposed_h.is_finite() || imposed_h == MEASURE_AUTO_HEIGHT {
        held.hold(i, inputs[i].get().with_outer_height(imposed_h));
    }
    // (…its block size the width its parent hands it: a DEFINITE one where that is a flex row's main size or a grid
    // area's — what a percentage in it resolves against (CSS Flexbox 1 §9.8; Chrome: a `height: 50%` in a horizontal item
    // of a `vertical-rl` flex row is half the item), and what its ratio makes an automatic inline size of (Chrome's and
    // Firefox's `flex: 0 0 30px` vertical 16x16 picture in a row is 30x30) — and in block flow what its content came to,
    // imposed only where it differs)
    let parent = inputs[i].get().parent;
    let definite = parent >= 0 && {
        let p = inputs[parent as usize].get();
        (p.display == DISPLAY_FLEX && p.flex_main_is_x) || p.display == DISPLAY_GRID
    };
    // (…within its least and its most, as a height a flow imposes on a box of its own is: Chrome's and Firefox's stretched
    // `max-height: 10px` vertical picture in a 40px-tall row is 10 tall)
    let inline = if imposed_h.is_finite() {
        own_used_width(&inputs[i].get(), imposed_h)
    } else {
        let mut sized = Held::new(inputs);
        if definite && w.is_finite() {
            sized.hold(i, inputs[i].get().with_imposed_height(w));
        }
        match orthogonal_inline_size(i, inputs, runs, run_texts, grids, children) {
            Some(v) => v,
            None => {
                failed.set(true);
                0.0
            }
        }
    };
    let measure = |contents: bool, imposed: f64, boxes: &mut [Box]| measure_in_frame(contents, i, inline, imposed, inputs, runs, run_texts, grids, children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0);
    // (…its contents laid out once, at the block size it has in the end)
    let stretched = |boxes: &mut [Box]| {
        measure(false, f64::NAN, boxes);
        (boxes[i].h - w).abs() > LAYOUT_UNIT
    };
    let imposed = if definite || (w.is_finite() && stretched(boxes)) { w } else { f64::NAN };
    let answer = measure(contents, imposed, boxes);
    // (…a table's cell aligns its content across its own lines, in the width of its column: Chrome, Firefox)
    let n = inputs[i].get();
    if n.height_is_floor && parent >= 0 && inputs[parent as usize].get().display == DISPLAY_TABLE_ROW && w.is_finite() {
        // (…which its content may be wider than, a `max-width` having narrowed that)
        boxes[i].h = w;
    }
    let slack = boxes[i].natural_h.map_or(0.0, |content| boxes[i].h - content);
    let shift = cell_shift(&n, slack);
    if shift > 0.0 {
        shift_contents(i, shift, inputs, children, boxes);
        contents_moved(i);
    }
    boxes[i].turn();
    answer
}
// The used INLINE size of orthogonal flow root `i` (its own frame's width) where its parent imposes none: a declared one,
// else the shrink-to-fit size (§7.3.2: min(max-content, max(min-content, constraint))) in the space §7.3.1 makes
// available — its containing block's definite size along that axis (`orth_room`), else the initial containing block's —
// less its margins along it. (The spec's automatic multi-column flow past that constraint is at-risk; Chrome and Firefox
// lay the content out in the one column.)
fn orthogonal_inline_size(i: usize, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Option<f64> {
    let n = inputs[i].get();
    let room = n.orthogonal_fill();
    // (…a child of a root orthogonal to the initial containing block fills it: Chrome's horizontal body in a vertical html
    // is as wide as the html's column, 1008 in a 1024 viewport, whatever its content — but for an absolutely
    // positioned html fitted to that content itself: Chrome and Firefox — and so does a replaced box of a ratio alone)
    let fills = (n.parent == 0 && inputs[0].get().orthogonal && !inputs[0].get().fitted_root() && n.width_kw == 0) || (n.replaced && n.ratio_only && is_auto(n.width) && is_auto(n.height));
    let auto = if fills {
        room
    } else if !is_auto(n.width) && n.width_kw == 0 {
        0.0
    } else {
        let (imin, imax) = frame_widths(i, inputs, runs, run_texts, grids, children)?;
        keyword_width(if n.width_kw == 0 { 3 } else { n.width_kw }, imin, imax, room, n.pct_edges_x())
    };
    Some(own_ratio_floor(i, own_used_width(&n, auto), inputs, runs, run_texts, grids, children))
}
// …and what such a root contributes to its parent's intrinsic widths: its block size.
fn orthogonal_contribution(i: usize, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Widths {
    let block = orthogonal_box(i, inputs, runs, run_texts, grids, children)?.w;
    Some((block, block))
}
// …that is its box, its parent's way round, laid out at that inline size.
fn orthogonal_box(i: usize, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Option<Box> {
    // (…a percentage of its edges of nothing, as anyone's are in an intrinsic contribution: Chrome's and Firefox's
    // `padding-left: 10%` vertical item of an `auto` column sizes it 16, its text's, and is 17.6 wide in it — and a
    // percentage of its block size `auto`, whatever an earlier layout resolved it to: css-sizing-3 §5.2.1)
    let mut held = Held::new(inputs);
    held.hold(i, inputs[i].get().with_percent_edges(0.0).with_percent_heights(f64::NAN, f64::NAN));
    let failed = Cell::new(false);
    resolve_keyword_bounds(i, f64::NAN, inputs, runs, run_texts, grids, children, &failed);
    let inline = orthogonal_inline_size(i, inputs, runs, run_texts, grids, children)?;
    let laid = in_scratch(i, inputs, children, |boxes| {
        measure_in_frame(false, i, inline, f64::NAN, inputs, runs, run_texts, grids, children, boxes, &failed, &mut FloatCtx::new(), 0.0, 0.0);
        let mut laid = boxes[i];
        laid.turn();
        laid
    });
    (!failed.get()).then_some(laid)
}
// What `lay` says of a layout of box `i` of its own, its boxes discarded and all else it writes put back as it was: none of
// the boxes of the pass is written, no contents laid out in those stand for these, and the answers it leaves stand for none
// (`contents_moved`).
fn in_scratch<T>(i: usize, inputs: &[Cell<Input>], children: &[Vec<usize>], lay: impl FnOnce(&mut [Box]) -> T) -> T {
    // (…its subtree's boxes as the pass starts them: records are in tree order, so from it to the last of its last children)
    let end = std::iter::successors(Some(i), |&at| children[at].last().copied()).last().unwrap_or(i) + 1;
    let mut scratch = SCRATCH.with(|s| std::mem::take(&mut *s.borrow_mut()));
    scratch.resize(inputs.len(), Box::at(0.0, [0.0; 4]));
    (i..end).for_each(|at| scratch[at] = Box::of(&inputs[at].get()));
    let before = MeasureState::of(i, end - i, inputs, &scratch);
    (i..end).for_each(contents_moved);
    let answer = lay(&mut scratch);
    before.restore(i, inputs, &mut scratch);
    SCRATCH.with(|s| *s.borrow_mut() = scratch);
    (i..end).for_each(contents_moved);
    answer
}
thread_local! {
    // The initial containing block's size, `[width, height]`, for the pass (`IcbGuard`).
    static ICB: Cell<[f64; 2]> = const { Cell::new([f64::NAN; 2]) };
    // The boxes a layout to answer a question is laid out into (`in_scratch`), kept for the next one.
    static SCRATCH: std::cell::RefCell<Vec<Box>> = const { std::cell::RefCell::new(Vec::new()) };
}
struct IcbGuard([f64; 2]);
impl IcbGuard {
    fn install(size: [f64; 2]) -> Self {
        IcbGuard(ICB.with(|c| c.replace(size)))
    }
}
impl Drop for IcbGuard {
    fn drop(&mut self) {
        ICB.with(|c| c.set(self.0));
    }
}
#[allow(clippy::too_many_arguments)]
fn measure_in_frame(
    contents: bool,
    i: usize,
    w: f64,
    imposed_h: f64,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
    fc: &mut FloatCtx,
    bfc_x: f64,
    bfc_y: f64,
) -> (MInfo, bool) {
    // (…a box with no children has nothing in it to lay out over and over)
    // (…nor one counting a line-clamp container's lines, which no answer holds: `LineClampPass`)
    let answerable = fc.items.is_empty() && !children[i].is_empty() && !line_clamping();
    if !answerable {
        laying_out(i);
        return (measure_chunk(i, w, imposed_h, inputs, runs, run_texts, grids, children, boxes, failed, fc, bfc_x, bfc_y), true);
    }
    let (asked, record) = (Asked { w: w.to_bits(), imposed_h: imposed_h.to_bits(), spanner: spanner_room().to_bits(), column: column_bound().to_bits() }, inputs[i].get());
    debug_assert!(bfc_x == 0.0 && bfc_y == 0.0);
    if let Some(answer) = answered(i, asked, &record, contents, boxes) {
        return answer;
    }
    laying_out(i);
    let indef = INDEF_PCT_H_READS.with(|n| n.get());
    let info = measure_chunk(i, w, imposed_h, inputs, runs, run_texts, grids, children, boxes, failed, fc, bfc_x, bfc_y);
    with_answers(|a| {
        let indef = INDEF_PCT_H_READS.with(|n| n.get()) - indef;
        a.give(i, asked, Answer { record, laid: boxes[i], info, indef });
    });
    (info, true)
}
// …or a block in its container's flow, which is laid out once each time that is: no answer of it is kept.
#[allow(clippy::too_many_arguments)]
fn measure_flowed(
    i: usize,
    w: f64,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
    fc: &mut FloatCtx,
) -> MInfo {
    if inputs[i].get().orthogonal {
        return measure_orthogonal(true, i, w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed).0;
    }
    laying_out(i);
    measure_chunk(i, w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed, fc, 0.0, 0.0)
}

// The RENDERED LEGEND of box `i`, where it is a fieldset with one, laid out over its block-start border for a layout of it
// `w` wide — and the space that border takes with it, which the rest of that layout reads (`Input::legend_spill`): "the
// element's 'border-block-start-width' or the rendered legend's margin box size in the fieldset's block-flow direction,
// whichever is greater" (HTML §15.3.12). Its containing block is the fieldset's content box, "as if it had used its computed
// inline padding", its percentages of the height the fieldset declares, none of it spilled over yet: Chrome's and Firefox's
// `height: 50%` legend of a `height: 200px` fieldset is 100 tall.
// (…across, "as is normal for blocks"; down, "such that its border box is centered over the border": in the middle of a
// border its margin box fits in, else at its own margin, the border painted behind the middle of it. A taller box negative
// margins take back into the border's width reaches out of it by no more than they take, as WPT's legend-block-margins-2
// and Firefox have it, whose figures the margins' are; Chrome counts no block-start margin at all)
#[allow(clippy::too_many_arguments)]
fn lay_legend(
    i: usize,
    w: f64,
    imposed_h: f64,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
) {
    let Some(&c) = children[i].first().filter(|&&c| inputs[c].get().out_of_flow == OOF_LEGEND) else { return };
    let n = inputs[i].get();
    let (content_w, content_h) = (n.content_w(w), n.with_imposed_height(imposed_h).with_ratio_height(w).percentage_h());
    if inputs[c].get().pct_h_decl && content_h.is_nan() {
        INDEF_PCT_H_READS.with(|n| n.set(n.get() + 1));
    }
    let mut legend = inputs[c].get();
    n.tell_child(&mut legend, content_w, content_h);
    inputs[c].set(legend);
    resolve_keyword_bounds(c, content_w, inputs, runs, run_texts, grids, children, failed);
    let legend_w = block_child_width(c, content_w, inputs, runs, run_texts, grids, children, failed);
    measure(c, legend_w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0);
    let legend = inputs[c].get();
    let content_left = n.bl + n.pl;
    boxes[c].place_across(block_child_across(&n, &legend, content_left, content_left + content_w, boxes[c].w));
    let (margin, h) = (Input::m(legend.mt), boxes[c].h);
    let space = n.bt.max(margin + h + Input::m(legend.mb));
    boxes[c].y = if space > n.bt { margin } else { ((n.bt - h) / 2.0).min(n.bt - h - Input::m(legend.mb)).max(margin) };
    inputs[i].set(n.with_legend_spill(space - n.bt));
}

// Lay node `i` out — put back where it is a chunk's root measured under these conditions before (see above), laid out
// afresh (`measure_uncached`) otherwise, and kept — which one laid out inside a chunk whose measure is being kept never
// is (see `MEASURED_ROWS_PER_PASS_ROW`).
#[allow(clippy::too_many_arguments)]
fn measure_chunk(
    i: usize,
    w: f64,
    imposed_h: f64,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
    fc: &mut FloatCtx,
    bfc_x: f64,
    bfc_y: f64,
) -> MInfo {
    // (…and no chunk inside a line-clamp container is put back or kept: its layout depends on the lines counted before it —
    // nor one on the strip of a multi-column container, which reads the lines a layout of it leaves: columns.rs)
    let root = MEASURE_PASS.with(|m| m.borrow().as_ref().and_then(|p| *p.roots.get(i)?)).filter(|_| !line_clamping() && !on_strip());
    let Some(root) = root else {
        return measure_uncached(i, w, imposed_h, inputs, runs, run_texts, grids, children, boxes, failed, fc, bfc_x, bfc_y);
    };
    let at_entry = inputs[i].get();
    let at_rest = at_entry.at_rest(&root);
    let check = MEASURE_PASS.with(|m| m.borrow().as_ref().is_some_and(|p| p.check));
    let before = check.then(|| MeasureState::of(i, root.n, inputs, boxes));
    let (wb, hb, bfc) = (w.to_bits(), imposed_h.to_bits(), [bfc_x.to_bits(), bfc_y.to_bits()]);
    let floats_at = fc.items.len();
    // (…and whether one was kept under these conditions but among other floats: see `keeping` below)
    let beside = !fc.items.is_empty();
    let (lift, adjoining) = (fc.lift.to_bits(), floats_at - fc.adjoining);
    let here = |k: &Measured| k.w == wb && k.imposed_h == hb && k.bfc == bfc && k.beside == beside && k.lift == lift && k.adjoining == adjoining && k.root.same(&at_rest);
    let mut moved_floats = false;
    let hit = MEASURE_PASS.with(|m| {
        let pass = m.borrow();
        let cache = &pass.as_ref()?.cache;
        let k = cache.by_chunk.get(&root.id)?.iter().find(|k| {
            let here = here(k);
            let met = here && same_floats(&k.floats, floats_met(&fc.items, bfc_y, k.reaches_up));
            moved_floats |= here && !met;
            met
        })?;
        k.used.set(cache.pass);
        fc.items.extend_from_slice(&k.left);
        let (own, inside) = k.boxes.split_first()?;
        boxes[i] = boxes[i].laid_out_as(*own);
        boxes[i + 1..i + root.n].copy_from_slice(inside);
        for (off, kept_in) in k.inputs.iter().enumerate() {
            let c = &inputs[i + 1 + off];
            let now = c.get();
            c.set(Input {
                parent: now.parent,
                run_start: now.run_start,
                grid_start: now.grid_start,
                cb_index: now.cb_index,
                // (…an index into the pass's inline entries, as those of its fragment rows below)
                block_part: now.block_part,
                area_start: now.area_start,
                place_start: now.place_start,
                // (…of a grid the chunk holds, that one's as its measure left it)
                cb_rect: if now.area_start >= 0 && now.cb_index >= i as i32 { kept_in.cb_rect } else { now.cb_rect },
                ..*kept_in
            });
        }
        let shift = root.inl_at as f64 - k.inl_at as f64;
        for (off, rows) in &k.frags {
            store_frags(i + off, rows.iter().map(|r| { let mut r = *r; r[0] += shift; r }).collect());
        }
        let shift = root.runs_at as f64 - k.runs_at as f64;
        for (off, rows) in &k.texts {
            store_texts(i + off, rows.iter().map(|r| { let mut r = *r; r[0] += shift; r }).collect());
        }
        put_back_tracks(i, root.n, &k.tracks);
        put_back_columns(i, root.n, &k.columns);
        hand_again(&k.handed);
        INDEF_PCT_H_READS.with(|n| n.set(n.get() + k.indef));
        Some(k.info)
    });
    if hit.is_some() {
        MEASURE_PASS.with(|m| m.borrow_mut().as_mut().map(|p| {
            p.cache.put_back += 1;
            p.answers.stands[i + 1..i + root.n].fill(0);
        }));
    }
    if let Some(info) = hit {
        let Some(before) = before else { return info };
        // The CHECK (`CSIM_NL_REUSE_VERIFY`): the subtree laid out again from the state it was put back over, and
        // what the kept measure put back held against it — the first difference reported, the fresh answer used.
        // (…inside one being kept, as the measure put back stands for one: what it keeps of the chunks in it is the pass's
        // without the check)
        let kept = MeasureState::of(i, root.n, inputs, boxes);
        let kept_left = fc.items.split_off(floats_at);
        before.restore(i, inputs, boxes);
        let outer = MEASURE_PASS.with(|m| m.borrow_mut().as_mut().map(|p| std::mem::replace(&mut p.keeping, true)));
        let fresh = measure_uncached(i, w, imposed_h, inputs, runs, run_texts, grids, children, boxes, failed, fc, bfc_x, bfc_y);
        MEASURE_PASS.with(|m| m.borrow_mut().as_mut().zip(outer).map(|(p, outer)| p.keeping = outer));
        let left = &fc.items[floats_at..];
        let floats_differ = (!same_floats(left, &kept_left)).then(|| format!("floats left {} against {}", kept_left.len(), left.len()));
        if let Some(why) = kept.differs_from(&MeasureState::of(i, root.n, inputs, boxes)).or(floats_differ) {
            MEASURE_PASS.with(|m| {
                if let Some(p) = m.borrow_mut().as_mut() {
                    p.cache.mismatch.get_or_insert_with(|| format!("[csim] kept measure of chunk {} at record {}: {}", root.id, i, why));
                }
            });
        }
        return fresh;
    }
    // (…kept where it is not first placed, nor inside one being kept, and there is room for it — for what its last measure
    // held, or its records where it has none, before it is laid out, so one laid out as kept, nothing in it kept, is
    // seldom thrown away after; and for all it holds after. Nor where it was kept under these conditions among floats
    // that have since moved — a row below a block that grows, beside a sidebar that does not: such a one is laid out with
    // nothing kept around the chunks in it, which keep measures of their own, as a measure of it would move again. Its
    // measures among the old floats go, so it is kept again the pass after, if they have stayed where they went — those
    // this pass has not used: one pass meets a block beside floats twice, among its own in its container's probe
    // (`measure_box`) and among its context's too where the container is placed, and each finds its own measure.)
    if moved_floats {
        MEASURE_PASS.with(|m| {
            let mut pass = m.borrow_mut();
            let Some(p) = pass.as_mut() else { return };
            let now = p.cache.pass;
            p.cache.drop_where(root.id, |k| here(k) && k.used.get() != now);
        });
    }
    let keeping = !root.fresh && !moved_floats && MEASURE_PASS.with(|m| {
        let mut pass = m.borrow_mut();
        let Some(p) = pass.as_mut().filter(|p| !p.keeping) else { return false };
        let expected = p.cache.by_chunk.get(&root.id).and_then(|list| list.last()).map_or(root.n, Measured::rows);
        p.keeping = p.room_for(expected, inputs.len());
        p.keeping
    });
    let indef0 = INDEF_PCT_H_READS.with(|n| n.get());
    let info = measure_uncached(i, w, imposed_h, inputs, runs, run_texts, grids, children, boxes, failed, fc, bfc_x, bfc_y);
    if keeping {
        MEASURE_PASS.with(|m| m.borrow_mut().as_mut().map(|p| p.keeping = false));
    }
    // (…nor one that failed, which the pass declines)
    if !keeping || failed.get() {
        return info;
    }
    let reaches_up = reaches_up(i, inputs, children);
    let written: Vec<Input> = (i + 1..i + root.n).map(|c| inputs[c].get()).collect();
    let kept = Measured {
        root: at_rest,
        w: wb,
        imposed_h: hb,
        bfc,
        beside: floats_at > 0,
        lift,
        adjoining,
        reaches_up,
        floats: floats_met(&fc.items[..floats_at], bfc_y, reaches_up).cloned().collect(),
        left: fc.items[floats_at..].to_vec(),
        info,
        boxes: boxes[i..i + root.n].to_vec(),
        handed: handed_to(&written),
        inputs: written,
        frags: (0..root.n).filter_map(|off| {
            let rows = frags_of(i + off);
            (!rows.is_empty()).then_some((off, rows))
        }).collect(),
        inl_at: root.inl_at,
        texts: (0..root.n).filter_map(|off| {
            let rows = texts_of(i + off);
            (!rows.is_empty()).then_some((off, rows))
        }).collect(),
        runs_at: root.runs_at,
        tracks: tracks_in(i..i + root.n),
        columns: columns_in(i..i + root.n),
        indef: INDEF_PCT_H_READS.with(|n| n.get()) - indef0,
        used: std::cell::Cell::new(MEASURE_PASS.with(|m| m.borrow().as_ref().map_or(0, |p| p.cache.pass))),
    };
    MEASURE_PASS.with(|m| {
        if let Some(p) = m.borrow_mut().as_mut() {
            // (…less what the measure it replaces held, a chunk holding as many as it keeps: one that holds no more always
            // fits)
            let rows = kept.rows();
            let replaced = p.cache.by_chunk.get(&root.id).filter(|list| list.len() >= MEASURED_PER_CHUNK).map_or(0, |list| list[0].rows());
            if rows > replaced && !p.room_for(rows - replaced, inputs.len()) {
                return;
            }
            p.cache.kept += 1;
            p.cache.rows += rows;
            let list = p.cache.by_chunk.entry(root.id).or_default();
            if list.len() >= MEASURED_PER_CHUNK {
                p.cache.rows -= list.remove(0).rows();
            }
            list.push(kept);
        }
    });
    info
}

// Measure node `i` at border-box width `w`: lay its subtree out RELATIVE to `i`'s border-box top-left
// (children's boxes get relative x/y; `i`'s own x/y are left for the caller), set `i`'s box w/h, and
// return `i`'s collapsed margins. Implements block-flow margin collapsing: adjoining sibling margins
// collapse; a parent's top/bottom margin collapses with its first/last in-flow child's when that edge
// is "open" (no border, no padding — and, for the bottom, an auto height); an empty block collapses
// through. A fieldset's rendered legend goes first, which settles the space its block-start border takes (`lay_legend`).
#[allow(clippy::too_many_arguments)]
fn measure_uncached(
    i: usize,
    w: f64,
    imposed_h: f64,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
    fc: &mut FloatCtx,
    // This node's border-box origin in the frame of the float context `fc` (its owner's border-box).
    // Used only by the text-block branch to place its lines around the floats; 0 when `fc` is empty.
    bfc_x: f64,
    bfc_y: f64,
) -> MInfo {
    lay_legend(i, w, imposed_h, inputs, runs, run_texts, grids, children, boxes, failed);
    let info = on_deep_stack(|| measure_contents(i, w, imposed_h, inputs, runs, run_texts, grids, children, boxes, failed, fc, bfc_x, bfc_y));
    let n = inputs[i].get();
    boxes[i].legend_spill = n.legend_spill;
    if n.legend_spill != 0.0 {
        inputs[i].set(n.with_legend_spill(-n.legend_spill));
    }
    info
}
#[allow(clippy::too_many_arguments)]
fn measure_contents(
    i: usize,
    w: f64,
    imposed_h: f64,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
    fc: &mut FloatCtx,
    bfc_x: f64,
    bfc_y: f64,
) -> MInfo {
    // A replaced box that LAYS OUT CHILDREN (a list box showing rows): its own box is the control's chrome, from
    // the intrinsic data (`replaced_box` — this element's width / height / min / max and box-sizing applied to
    // it), and everything below lays its rows out INSIDE that box, in whatever formatting context the control
    // declares. The box is handed on as the width and the IMPOSED height, so the record keeps its declarations:
    // writing the resolved figures back turned the box into its own input, and a second measure of the same node
    // (a flex stretch, a float's two passes) then read a percentage width as a border box with no clamps left.
    // (…its WIDTH the one it is handed — the replaced width every caller resolved it to (`used_width`), or the one a flex
    // container's sizing gave it, a stretch included: re-deriving it here undid that, 27.7 where Chrome stretches a list
    // box across a 300px column)
    let (w, imposed_h) = if inputs[i].get().lays_out_children {
        (w, replaced_height(&inputs[i].get().with_imposed_height(imposed_h), w))
    } else {
        (w, imposed_h)
    };
    let mut n = inputs[i].get().with_imposed_height(imposed_h).with_ratio_height(w);
    if n.lays_out_children {
        // (…its bounds applied, those of its content's height being of the control's, not of the rows it holds)
        n.height_bound_kw = [0; 2];
    }
    let _line_clamp = LineClampScope::enter(i, &n);
    boxes[i].clamped_h = false; // (set by the arms below, where an auto height's clamp moves it)
    boxes[i].run_end = RunEnd::Held; // (…and where it is not)
    boxes[i].clamp_point = None; // (…and by a line-clamp container's, where it clamps)
    let content_top_rel = n.bt + n.pt;
    // (…a multi-column container's children in a column of it, but for the ones that span them all: columns.rs)
    let columns = n.column_plan(n.content_w(w));
    let content_w = columns.map_or(n.content_w(w), |c| c.width);
    let _strip = StripScope::enter(&n, columns.as_ref());
    // This box is its in-flow children's containing block: their percentage sizes resolve against its content
    // width and — where it is definite — its content height (a flex COLUMN's main size, floor included). Resolved
    // afresh on every measure, so a box measured again at
    // another width or under an imposed height hands them the box it has now.
    // …with ONE exception, and it is a table cell's first pass (§17.5.3). A cell holding a percentage-height
    // descendant is laid out TWICE — first to SIZE it, with those descendants treated as AUTO so they cannot
    // inflate the cell that is supposed to contain them, and again at the final ROW height, which is the only
    // figure they may resolve against. The cell's own declared height is a MINIMUM, not a basis, so it must not
    // become one here. `measure_table` marks the second pass by IMPOSING that row height: nothing else ever
    // imposes one on a cell, so the argument is the whole test and no field is needed for it.
    let cell_first_pass = n.cell_pct_h_child && is_auto(imposed_h);
    let pct_h_basis = if n.anon_group {
        n.group_pct_h
    } else if cell_first_pass {
        f64::NAN
    } else {
        n.percentage_h()
    };
    for &c in &children[i] {
        let mut k = inputs[c].get();
        if k.pct_h_decl && pct_h_basis.is_nan() && k.out_of_flow == 0 {
            INDEF_PCT_H_READS.with(|n| n.set(n.get() + 1));
        }
        if k.anon_group {
            inputs[c].set(Input { group_pct_h: pct_h_basis, past_h: n.past_h, ..k });
        } else if k.out_of_flow == 0 {
            let content_w = if k.spans() { spanner_room() } else { content_w };
            // (…a GRID's item's is its area's height, which `grid.rs` hands it)
            if n.display == DISPLAY_GRID {
                k.set_basis(content_w, f64::NAN);
            } else {
                n.tell_child(&mut k, content_w, pct_h_basis);
            }
            inputs[c].set(k);
            resolve_keyword_bounds(c, content_w, inputs, runs, run_texts, grids, children, failed);
        }
    }

    // A REPLACED leaf: its box comes from its intrinsic size (`replaced_box`) — the width the caller resolved
    // through `used_width` (or a flex size), the height derived here; no children, no baseline of its own
    // (a container synthesises its bottom edge), margins that never adjoin.
    if n.replaced && !n.lays_out_children {
        let h = replaced_height(&n, w);
        boxes[i].nid = n.nid;
        boxes[i].w = w;
        boxes[i].h = h;
        // A replaced box has TWO baselines that do not agree, so the two answers are kept apart. What a container's
        // baseline scan takes from it is the CHROME's baseline where the control draws text and NOTHING otherwise.
        // What it hands the line it sits on is its control baseline (`control_baseline`), which for a control that draws no
        // text is its border-box bottom (a checkbox, a radio, a range) — no other replaced box has one, and one that
        // SCROLLS is answered before this (a `<textarea>`).
        // (…counted from the block-start side, as a line's own is: from the over side of its line's font box, whichever that is)
        let (over, content_h) = (n.over_is_end(), (h - n.edges_y()).max(0.0));
        let ascent = if over { n.control_line_h - n.control_line_asc } else { n.control_line_asc };
        let chrome = match n.control_baseline {
            1 => Some(n.pt + n.bt + (content_h - n.control_line_h) / 2.0 + ascent),
            2 if over => Some(n.pt + n.bt),
            2 => Some((h - n.pb - n.bb).max(0.0)),
            4 | 5 => Some(n.pt + n.bt + ascent),
            6 if over => Some(n.pt + n.bt + n.control_line_asc),
            6 => Some(n.pt + n.bt + content_h.max(n.control_line_h) - n.control_line_asc),
            _ => None,
        };
        boxes[i].first_baseline = chrome;
        boxes[i].last_baseline = chrome;
        // …including what a PARENT's inline-block baseline scan takes from this box, which is the same
        // box-scan answer. The atomic's own contribution to its LINE is the other one, and only the
        // line site asks for it (see `line_layout`'s native-atomic loop).
        boxes[i].inline_block_baseline = chrome;
        // …and the text the control SHOWS, as lines inside it.
        if n.run_count > 0 {
            control_lines(i, &n, w, chrome, runs, run_texts, boxes, failed);
        } else if n.keeps_line != KEEPS_NO_LINE {
            let [left, top] = [n.bl + n.pl, n.bt + n.pt];
            boxes[i].line_rect = Some([left, top, left, top + n.strut_lh]);
        }
        let top = CMargin::of(Input::m(n.mt));
        return MInfo::apart(top, CMargin::of(Input::m(n.mb)));
    }

    // A flex container (§9.7): `measure_flex` sizes the items (resolving the flexible lengths) and places them —
    // main-axis distribution + cross-axis alignment.
    if n.display == DISPLAY_FLEX {
        return measure_flex(i, w, imposed_h, inputs, runs, run_texts, grids, children, boxes, failed);
    }

    // A TABLE (§17): native sizes the COLUMNS and the ROWS from the cells' own content, and positions every
    // cell / row / row-group and the table box.
    if n.display == DISPLAY_TABLE {
        return measure_table(i, w, imposed_h, inputs, runs, run_texts, grids, children, boxes, failed);
    }

    // A GRID (`grid.rs`). (A TABLE's own side-channel, `table_col_decls`, lives at the same index.)
    if n.display == DISPLAY_GRID {
        return measure_grid(i, w, imposed_h, inputs, runs, run_texts, grids, children, boxes, failed);
    }

    // A text block (inline formatting context): its content height is the greedy line layout over its
    // run sequence, measured natively (font.rs) with no per-run crossing. Its runs are
    // runs[run_start..run_start+run_count]; its only child records are the atomic inlines it lays out itself.
    // If it can't be measured, the pass fails (`failed`) and declines.
    if n.display == DISPLAY_TEXT_BLOCK {
        // The block's content edges and top in the float context's (owner's) frame — the lines route
        // around any floats that overlap them. `fc.items` is empty for the ordinary text block, and then
        // line_layout uses the full content width (bit-identical to the no-float path).
        let cl = bfc_x + n.bl + n.pl;
        let cr = cl + content_w;
        let bfc_top = bfc_y + content_top_rel;
        let (rs, re) = (n.run_start.max(0) as usize, (n.run_start + n.run_count).max(0) as usize);
        let content_h = if re <= runs.len() && rs <= re {
            // An ATOMIC inline native lays out itself (its run names a child record): SHRINK-TO-FIT wide (its
            // intrinsic widths clamped to the block's content width — a ratio-only box takes the width less its
            // margins; a declared width wins), laid out at that width, hanging from its own inline-block baseline
            // (its bottom margin edge when it has no line, or scrolls — halfway between its margin edges on a line whose
            // baseline is `central`, `Run::central`) plus its top margin, raised by the baseline SHIFT the run carries in
            // `asc` — or, aligned against the parent's font box, where that alignment puts its margin box.
            // The settled margin box, ascent and outer height ride a copy of the run stream (taken only when
            // there is such an atomic), which `line_layout` places like any other atomic.
            let has_native_atomic = runs[rs..re].iter().any(|r| r.kind == RUN_ATOMIC && r.font >= 0);
            let mut owned: Vec<Run> = if has_native_atomic { runs[rs..re].to_vec() } else { Vec::new() };
            for at in 0..owned.len() {
                if owned[at].kind != RUN_ATOMIC || owned[at].font < 0 {
                    continue;
                }
                let c = owned[at].font as usize;
                let k = inputs[c].get();
                if k.display == DISPLAY_RUBY {
                    continue; // (`ruby::Rubies`)
                }
                let r = &mut owned[at];
                let (ml, mr, mt, mb) = (Input::m(k.ml), Input::m(k.mr), Input::m(k.mt), Input::m(k.mb));
                let auto_w = if !is_auto(k.outer().width) {
                    0.0 // a declared width discards it — and asking would walk a subtree for nothing (see place_out_of_flow)
                } else {
                    // …else it shrink-to-fits in the block's own content width less its margins (CSS 2.2 §10.3.9) — and an
                    // intrinsic-size KEYWORD takes the figure it names. (For min / max-content that is the figure the
                    // shrink-to-fit width was already pinned to; `fit-content` clamps the shrink-to-fit width again.)
                    let room = (content_w - ml - mr).max(0.0);
                    let sized = shrink_to_fit_width(c, room, inputs, runs, run_texts, grids, children).and_then(|stf| {
                        if k.width_kw == 0 { Some(stf) } else { content_sized_width(c, stf, inputs, runs, run_texts, grids, children) }
                    });
                    match sized {
                        Some(w) => w,
                        None => {
                            failed.set(true);
                            0.0
                        }
                    }
                };
                let w = ratio_floor(c, used_width(&k, auto_w), inputs, runs, run_texts, grids, children);
                measure(c, w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0);
                let h = boxes[c].h;
                // The baseline the atomic hands its line: an inline-block that SCROLLS has no baseline of its own (CSS
                // Align §9 reads one off its border box; `hangs_by_edge`), nor one whose contents give it none, and
                // everything else hands over its own. For a REPLACED box `inline_block_baseline` is None for the ones
                // that have none (an image, a chromeless control) and the CHROME's baseline for the ones
                // that do. Refusing it here would hang a text-drawing control from its bottom margin edge and grow
                // every line it sat on by its descent.
                // (…nor is there one the line can read where its blocks stack the opposite way to the line's: Chrome and
                // Firefox synthesize it)
                let own = if hangs_by_edge(&k) || k.opposes(&n) {
                    None
                } else if k.replaced {
                    // The line takes the control baseline of a control: its border-box bottom where it draws no text
                    // (kind 3) or scrolls what it draws (kind 4) — not the box scan's answer — under layout containment
                    // too (Chrome and Firefox). One that is no control (kind 0) has no baseline at all, nor one that
                    // draws no text on a `central` line, which centres it between its margin edges as it does any box
                    // of no baseline (Chrome: a radio, a range, a checkbox).
                    match k.control_baseline {
                        0 => None,
                        3 if r.central => None,
                        // (…the side its line-under is on)
                        3 | 4 if n.over_is_end() => Some(0.0),
                        3 | 4 => Some(boxes[c].h),
                        _ => boxes[c].inline_block_baseline.filter(|_| !k.contained),
                    }
                } else {
                    // (…a button with no line of its own sits on the bottom of its CONTENT box — but one whose lines run across
                    // this line has no baseline in it at all: its margin box's bottom, CSS 2.2 §10.8.1 and Firefox, where
                    // Chrome's is on its content box's)
                    boxes[c].inline_block_baseline.filter(|_| !k.contained).or_else(|| (k.is_button && !k.orthogonal).then(|| boxes[c].h - k.pb - k.bb))
                };
                // The run's `line_height` / `metric` slots arrive as the alignment code and the parent-font figure
                // it reads (the walk's `vertical_align`), and leave as the box's outer height and advance.
                let outer = h + mt + mb;
                // (…its baseline's distance from its margin box's OVER side, its bottom one where the line's is)
                let ascent = |b: f64| if n.over_is_end() { outer - mt - b } else { mt + b };
                let parent_figure = r.metric;
                r.asc += match r.line_height as u8 {
                    VA_MIDDLE => outer / 2.0 + parent_figure,
                    VA_TEXT_TOP => parent_figure,
                    VA_TEXT_BOTTOM => outer - parent_figure,
                    VA_BASELINE_MIDDLE => outer / 2.0,
                    _ => own.map_or(if r.central { outer / 2.0 } else { outer }, ascent),
                };
                r.metric = outer_units(w, ml, mr);
                r.line_height = outer;
            }
            let pass = ruby::Pass { inputs, runs, run_texts, grids, children };
            let mut rubies = has_native_atomic.then(|| ruby::Rubies::among(&owned, &run_texts[rs..re], n.first_line_in(grids), pass)).flatten();
            if let Some(rubies) = &mut rubies {
                rubies.start(&mut owned, boxes, failed);
            }
            let mut local: &[Run] = if has_native_atomic { &owned } else { &runs[rs..re] };
            // A FLOAT written among the runs is measured up front — its box does not depend on where it lands —
            // and placed by the lines into this block's float context. A block that establishes its own
            // context CONTAINS those floats (its content reaches down to their bottom) and they go no further;
            // otherwise they stay in the context the siblings after this block route around.
            let inline_floats: Vec<FloatBox> = local
                .iter()
                .filter(|r| r.kind == RUN_FLOAT)
                .map(|r| measure_float(r.font as usize, content_w, inputs, runs, run_texts, grids, children, boxes, failed))
                .collect();
            let floats_before = fc.items.len();
            let lay = |runs: &[Run], first_rubies: &[(usize, Run)], floats: &mut Vec<FloatItem>| line_layout(runs, &run_texts[rs..re], n.strut_lh, n.strut_asc, content_w, floats, &inline_floats, cl, cr, bfc_top, LineStyle {ws_mode: n.ws_mode, align: n.text_align, rtl: n.from_right(), unicode_bidi: n.unicode_bidi, indent: (bounded(n.indent_px + n.indent_frac * content_w, n.indent_math, content_w), n.indent_hanging, n.indent_each_line, n.indent_spent), pct_h: pct_h_basis, over_is_end: n.over_is_end(), first: n.first_line_in(grids), first_rubies, marker: n.marker_line, ignores_strut: n.ignores_strut, cuts: n.cuts_lines || line_clamping()});
            let mut laid = lay(local, rubies.as_ref().map_or(&[], ruby::Rubies::on_first), &mut fc.items);
            // (…again where its rubies are of another height as they are on their lines, its floats with it)
            if let (Some(rubies), Some(ll)) = (&mut rubies, &laid) {
                if rubies.placed(&ll.atomics, &mut owned, boxes, failed) {
                    fc.items.truncate(floats_before);
                    laid = lay(&owned, rubies.on_first(), &mut fc.items);
                }
                local = &owned;
            }
            match laid {
                Some(mut ll) => {
                    if n.text_align.all >= ruby::ALIGN && ruby::spread(&mut ll, local, &run_texts[rs..re], n.first_line_in(grids), content_w, n.text_align.all, n.from_right()).is_none() {
                        failed.set(true);
                    }
                    let mut line_boxes = ll.lines.len();
                    if n.keeps_line != KEEPS_NO_LINE && (ll.last.is_none() || n.form_control) {
                        ll.add_line(&n);
                        line_boxes += usize::from(n.keeps_line == KEEPS_LINE_BOX);
                    }
                    // The inline boxes' fragments, into this box's border-box frame (`place` moves them on).
                    store_frags(i, ll.frags.iter().map(|&[idx, x, y, w, h, hang, first]| [idx, n.bl + n.pl + x, content_top_rel + y, w, h, hang, first]).collect());
                    // …and the text pieces, their runs numbered in the pass's stream.
                    store_texts(i, pieces_in(&ll.texts, rs, n.bl + n.pl, content_top_rel));
                    boxes[i].line_rect = ll.reach.map(|[l, r]| [n.bl + n.pl + l, content_top_rel, n.bl + n.pl + r, content_top_rel + ll.height]);
                    boxes[i].first_baseline = ll.first.map(|(top, base)| content_top_rel + top + base);
                    boxes[i].last_baseline = ll.last.map(|(top, base)| content_top_rel + top + base);
                    boxes[i].inline_block_baseline = boxes[i].last_baseline;
                    // Where a line-clamp container's clamp point falls after one of these lines, the content height ends there,
                    // a float it holds left out with the rest, the last baseline is that line's, the suppressed lines "not
                    // taken into account", and an atomic of a later line is suppressed (§5.3.1) — every one of a block
                    // entered past the point, whose own record has no node for the hit test to find (an anonymous one).
                    let entered = line_clamped();
                    let clamp = line_clamp_lines(i, line_boxes).and_then(|k| {
                        let last = k.checked_sub(1)?;
                        clamp_after(i, last);
                        ll.lines.get(last).map(|l| (l.baseline, l.bottom))
                    });
                    store_lines(i, content_top_rel, &ll.lines);
                    if let Some((baseline, _)) = clamp {
                        boxes[i].last_baseline = Some(content_top_rel + baseline);
                        boxes[i].inline_block_baseline = boxes[i].last_baseline;
                    }
                    if n.line_clamp > 0 {
                        boxes[i].clamp_point = clamp.map(|(_, bottom)| content_top_rel + bottom);
                    }
                    // Each native atomic drops from its line's top to where its own baseline meets the line's.
                    let (mut line, mut line_top) = (0, f64::NEG_INFINITY);
                    for a in ll.atomics {
                        if a.line_top > line_top {
                            (line, line_top) = (line + 1, a.line_top);
                        }
                        let r = local[a.run];
                        if r.font < 0 {
                            continue;
                        }
                        let c = r.font as usize;
                        let k = inputs[c].get();
                        // …by its own baseline, or — `vertical-align: top` / `bottom` — against the edge of the
                        // line box the close settled.
                        let over_is_end = n.over_is_end();
                        let dy = match r.line_mode {
                            1 | 2 if (r.line_mode == 1) != over_is_end => 0.0,
                            1 | 2 => a.line_h - r.line_height,
                            _ if over_is_end => a.line_base - (r.line_height - a.asc),
                            _ => a.line_base - a.asc,
                        };
                        boxes[c].x = n.bl + n.pl + a.x + Input::m(k.ml);
                        boxes[c].y = content_top_rel + a.line_top + dy + Input::m(k.mt);
                        boxes[c].line = line;
                        boxes[c].on_first_line = a.on_first_line;
                        if a.on_first_line && k.display == DISPLAY_RUBY {
                            ruby::on_first_line(c, &pass, boxes);
                        }
                        boxes[c].suppressed = entered || clamp.is_some_and(|(_, bottom)| a.line_top >= bottom);
                    }
                    if let Some(rubies) = &rubies {
                        rubies.contain(boxes);
                    }
                    // …and each OUT-OF-FLOW child records its STATIC POSITION, which is what the flow would
                    // have given it: the inline offset it interrupted and the top of that line (after
                    // `hello ` on a 200px block it is x = 57.6, y = 0; wrapped onto the
                    // second line, x = 153.6, y = 22; under `text-align: right`, the aligned offset). Same
                    // contract as block flow's `(content_left_rel, cursor)`, which `place_out_of_flow` reads
                    // once every box is final — and the height of the line, for one that aligns itself in it, with
                    // a width where the text runs the other way there.
                    for (ci, x, top, line_h, against) in ll.oofs {
                        boxes[ci].x = n.bl + n.pl + x;
                        boxes[ci].y = content_top_rel + top;
                        boxes[ci].h = line_h;
                        boxes[ci].w = f64::from(u8::from(against));
                    }
                    for (ci, x, y) in ll.floats {
                        boxes[ci].x = x - bfc_x;
                        boxes[ci].y = y - bfc_y;
                        // (…a float of a later line suppressed with it, as one placed below the point is taken for)
                        boxes[ci].suppressed = entered || clamp.is_some_and(|(_, bottom)| y - bfc_top >= bottom);
                    }
                    for ci in ll.on_first_line {
                        boxes[ci].on_first_line = true;
                    }
                    if n.starts_bfc && fc.items.len() > floats_before {
                        let own = fc.items.split_off(floats_before);
                        clamp.map_or_else(|| ll.height.max(floats_bottom(&own) - bfc_top), |(_, bottom)| bottom)
                    } else {
                        clamp.map_or(ll.height, |(_, bottom)| bottom)
                    }
                }
                None => {
                    failed.set(true);
                    0.0
                }
            }
        } else {
            failed.set(true);
            0.0
        };
        let content_h = match columns {
            Some(plan) => break_columns(i, &n, plan, content_top_rel + content_h, n.most_content_h(), inputs, children, boxes),
            // (…a text area's no shorter than its caret, however small the placeholder it shows)
            None => content_h.max(n.intrinsic_h),
        };
        // What the lines alone came to — the auto height, and a table cell's `natural_h` (whose declared height
        // is a FLOOR the content grows past, §17.5.3).
        let laid_h = content_top_rel + content_h + n.pb + n.bb;
        let flow_h = n.flow_height(laid_h);
        let box_h = if is_auto(n.height) {
            flow_h
        } else if n.height_is_floor {
            flow_h.max(n.border_height(n.height).max(n.least_height()))
        } else {
            n.border_height(n.height).max(n.least_height())   // a border box is never smaller than its border+padding (content ≥ 0)
        };
        // (A table CELL's block-axis min/max are none on the record — Chrome leaves a `min-height: 40px` cell at its
        // 20px line, and a `max-height: 5px` one uncapped: its height is a floor and its row decides the rest.)
        let flowed = box_h;
        let [least, most] = n.height_bounds(if n.height_is_floor { box_h } else { flow_h });
        // (…its border and padding a floor AFTER the clamp, as a width's are: `box-sizing: border-box; padding: 10px 0;
        // max-height: 5px` is 20 tall in Chrome)
        let box_h = clamp_min_max(box_h, least, most).max(n.least_height());
        boxes[i].nid = n.nid;
        boxes[i].w = w;
        boxes[i].h = box_h;
        boxes[i].clamped_h = is_auto(n.height) && box_h != flowed;
        boxes[i].natural_h = n.height_is_floor.then_some(flow_h);
        align_contents(i, &n, laid_h, inputs, children, boxes);
        let top = CMargin::of(Input::m(n.mt));
        // A text block whose stream put NOTHING on a line — only markers, an out-of-flow box's or a float's — holds
        // a line of nothing, which is zero-height and separates no margins (§9.4.2): with no edges or height of
        // its own it collapses THROUGH like an empty block (Chrome: a margined `<div>` holding only
        // `<span><abs/></span>` is 0 tall and its margins join). Otherwise its margins are its own.
        if boxes[i].first_baseline.is_none() && box_h == 0.0 && !n.starts_bfc && n.height_adjoins && n.minh_adjoins
            && n.bt == 0.0 && n.bb == 0.0 && n.pt == 0.0 && n.pb == 0.0
        {
            let mut run = top;
            run.merge(CMargin::of(Input::m(n.mb)));
            boxes[i].run_end = RunEnd::Through;
            return MInfo { top: run, top_only: top, bottom: run, collapse_through: true, cut: None };
        }
        return MInfo::apart(top, CMargin::of(Input::m(n.mb)));
    }

    let content_left_rel = n.bl + n.pl;
    // §8.3.1: a box that establishes a BLOCK FORMATTING CONTEXT (starts_bfc) keeps its children's
    // margins inside it — its own top/bottom edges never adjoin a child's margin, whatever the
    // border/padding/height. Otherwise the top edge is open with no border/padding, and the bottom edge
    // also needs an adjoining height (from the DECLARATION — `height:0` still adjoins).
    let top_open = !n.starts_bfc && n.bt == 0.0 && n.pt == 0.0;
    let bottom_open = !n.starts_bfc && n.bb == 0.0 && n.pb == 0.0 && n.bottom_adjoins;

    // Float context (owner frame = this measure frame): a block that establishes a BFC owns a FRESH one;
    // otherwise floats flow in from the context it inherits (`fc`). `cl`/`cr` are the content edges every
    // band query is measured against.
    let cl = content_left_rel;
    let cr = content_left_rel + content_w;
    let mut own = FloatCtx::new();
    let ctx: &mut FloatCtx = if n.starts_bfc { &mut own } else { fc };

    let mut top_m = CMargin::of(Input::m(n.mt));
    let mut cursor = content_top_rel; // relative border-box bottom of the last non-collapse-through child
    let mut pending = CMargin::new(); // the collapsible margin sitting at `cursor`
    let mut first = true;
    let mut has_child = false;
    let mut cut: Option<Cut> = None; // …what a clearance of the first of them keeps out of `top_m`
    let mut all_children_through = true; // every in-flow child so far collapsed through (empty when childless)
    // The border-box width an in-flow block child takes in `avail` of inline room — which is the content
    // width, or the band a float narrows it to (`block_child_width`). Asked per branch, because each knows
    // its own room and because the shrink-to-fit arm walks the child's subtree.
    let width_in = |c: usize, avail: f64| {
        block_child_width(c, avail, inputs, runs, run_texts, grids, children, failed)
    };
    // Where the flow stood at a line-clamp container's clamp point (`LineClampPass`), where this block holds it: its
    // automatic height ends there — the cursor, the margin open at it, and whether a child was in flow before it — and
    // the in-flow child it is in or right after (`clamp_holder`), past which every child is suppressed and none gives the
    // block a baseline.
    let clamp_entered = line_clamped();
    let mut clamp_at: Option<(f64, CMargin, bool)> = None;
    let mut last_in_flow: Option<usize> = None;
    let mut clamp_holder: Option<usize> = None;
    let mut after_spanner = false;
    // How far down the flow has come, the margin open after a box in it, where that is scrolled over (`Box::line_rect`).
    let scrolled = n.scroll_container() && columns.is_none();
    let mut flow_end = f64::NEG_INFINITY;
    // `margin-trim: block-end`: the run of margins the content ends with is only known at its end, and what is in it is laid out
    // again there without them (`trim_to_end`) — which is all there is to do in a box of that run, or in one laid out up to it.
    let trims_end = n.margin_trim & (TRIM_END | TRIM_RUN | TRIM_LAID) != 0;
    let mut end_run: Option<TrimmedRun> = None;
    let mut flow = if n.margin_trim & (TRIM_RUN | TRIM_LAID) == 0 { children[i].iter() } else { [].iter() };

    loop {
        let Some(&c) = flow.next() else {
            if !trims_end || end_run.is_some() || clamp_at.is_some() {
                break;
            }
            let (last, end, run) = trim_to_end(i, content_top_rel, inputs, runs, run_texts, grids, children, boxes, failed, ctx);
            (cursor, pending) = (end, CMargin::new());
            if last.is_none() {
                (top_m, cut, first, all_children_through) = (CMargin::of(Input::m(n.mt)), None, true, true);
            } else {
                (first, has_child) = (false, true);
            }
            let Some(run) = run else { break };
            flow = run.children.iter();
            end_run = Some(run);
            continue;
        };
        let cn = inputs[c].get();
        if cn.out_of_flow == OOF_LEGEND {
            continue;
        }
        if scrolled {
            flow_end = flow_end.max(cursor + pending.value());
        }
        if cn.placed_after() {
            // §4.1: an absolute/fixed child neither sizes nor shifts the flow. Positioned NATIVELY, it only records
            // its STATIC position here — where the flow has reached, the MARGIN still open above it included (the
            // content's right edge for an rtl flow) — and is sized and placed by `place_out_of_flow` once every
            // box is final. The margin counts because the static position is where the box WOULD have sat in
            // flow, and a box in flow there sits past it: the same `cursor + pending` a FLOAT is placed at a
            // few lines up. Measured: `<p>block</p><div abspos></div><p>tail</p>` puts the box at 50 in
            // Chrome and at 34 without this, the `<p>`'s 16px bottom margin missing.
            // It touches none of the cursor / margin / has_child state. A block-level box is at the content's start edge
            // (the right one in an rtl flow). The cursor an inline-level one records is a LINE cursor: it
            // starts in the band a float leaves at this y — at it alone, a line of nothing having no height (Chrome and
            // Firefox), as `line_layout` asks it — carries the block's FIRST-LINE
            // INDENT until an in-flow child spends it (an out-of-flow box is not a child that does), and stands where
            // the block's alignment puts a line of nothing.
            let at = cursor + pending.value();
            let rtl = n.from_right();
            boxes[c].x = if cn.block_level {
                content_left_rel + if rtl { content_w } else { 0.0 }
            } else {
                let indent = if !has_child != n.indent_hanging { bounded(n.indent_px + n.indent_frac * content_w, n.indent_math, content_w) } else { 0.0 };
                let (l, r) = line_band(&ctx.items, at, 0.0, cl, cr);
                line_left(&ctx.items, at, 0.0, cl, cr, rtl) + if rtl { 0.0 } else { indent } + align_shift(n.text_align.last, rtl, r - l - indent)
            };
            boxes[c].y = at;
            continue;
        }
        if cn.float_kind != 0 {
            // A FLOAT is placed where the flow has reached (top0) but does NOT advance the flow cursor and
            // never collapses margins (§9.5.1 / §8.3.1); the lines/blocks after it route around it instead.
            // Its subtree lays out in a fresh context (a float starts its own BFC).
            let f = measure_float(c, content_w, inputs, runs, run_texts, grids, children, boxes, failed);
            let (x, y) = place_float(&mut ctx.items, &f, cursor + pending.value(), cl, cr);
            boxes[c].x = x;
            boxes[c].y = y;
            continue; // the flow cursor / first / has_child are untouched
        }
        if clamp_at.is_none() && line_clamp_behind(Some(c), clamp_entered) {
            // (…and where its end is trimmed, the margin there is the one that is: what follows is suppressed)
            clamp_at = Some((cursor, if trims_end { CMargin::new() } else { pending }, has_child));
            clamp_holder = last_in_flow;
        }
        last_in_flow = Some(c);
        // A SPANNER, out of the columns: across the container's content box, its margins its own but for the ones it collapses
        // with of a spanner right before it (CSS Multi-column 1 §6.1). It takes its room on the strip, and moves from there.
        if cn.spans() {
            let room = spanner_room();
            let spanner_w = width_in(c, room);
            let cm = measure(c, spanner_w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0);
            boxes[c].place_across(block_child_across(&n, &cn, 0.0, room, boxes[c].w));
            if !after_spanner {
                cursor = (cursor + pending.value()).max(floats_bottom(&ctx.items));
                pending = CMargin::new();
            }
            pending.merge(cm.top);
            boxes[c].y = cursor + pending.value();
            cursor = boxes[c].y + boxes[c].h;
            pending = cm.bottom;
            (after_spanner, first, has_child, all_children_through) = (true, false, true, false);
            continue;
        }
        if std::mem::take(&mut after_spanner) {
            cursor += pending.value();
            pending = CMargin::new();
        }
        // `margin-trim: block-start` (css-box-4 §3.3.1): "the block-start margin of a block-level first child" is none, nor is
        // "any margin collapsed with" it — the whole run the content starts with, a first descendant's and an empty box's
        // before it among them. (…a spanner's margins stay: whether they are next to the edge is open, csswg-drafts#10761)
        let trimmed = n.margin_trim & TRIM_START != 0 && all_children_through;
        let mt = if trimmed { 0.0 } else { Input::m(cn.mt) };
        let settle = |cm: &mut MInfo| {
            if trimmed {
                cm.trim_top();
            }
        };
        // This child laid out among the floats of this block, read in its own frame, `$w` wide with its left edge at `$x`: where
        // `$at` puts it by its margin — `$alone`'s at first, what it came to with no float around it. A first descendant
        // that has clearance, or that a float pushes down, keeps its margin to itself, which only the floats tell: where
        // its margin among them puts it elsewhere it is laid out there, whether that one has any still asked of where it
        // was (`FloatCtx::lift`) — and where one layout found it, the next one starts (`Answers::cut`): asked at both by
        // each of `n` such boxes one in another, the innermost would be laid out 2^n times. (One that does not find it
        // there again is laid out as the first was: where the two places each send it to the other, it is at the one its
        // margin does not.)
        macro_rules! measure_among_floats {
            ($alone:expr, $x:expr, $w:expr, $at:expr) => {{
                let mut alone: MInfo = $alone;
                settle(&mut alone);
                let uncut = $at(&alone.uncut());
                let mut y = uncut + with_answers(|a| a.cut_of(c)).unwrap_or(0.0);
                let (mut remembered, mut again) = (y != uncut, true);
                loop {
                    let mut inner = FloatCtx { lift: uncut - y, ..ctx.around($x, y) };
                    let placed = inner.items.len();
                    let mut cm = measure(c, $w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed, &mut inner, 0.0, 0.0);
                    settle(&mut cm);
                    if boxes[c].w != $w {
                        failed.set(true);
                    }
                    let to = $at(&cm);
                    if (to - y).abs() <= 0.01 || !remembered && !std::mem::take(&mut again) {
                        break (y, cm, inner.items.split_off(placed));
                    }
                    y = if std::mem::take(&mut remembered) { uncut } else { to };
                    with_answers(|a| a.cut(c, y - uncut));
                }
            }};
        }
        // Where a box that starts its own context goes beside the floats `$floats` from `$cy` down (§9.5): the first y, of
        // that and the float bottoms below it, where the border box fits the band the floats leave over its whole height —
        // an auto width the band's. (The band can narrow over the height that width gives it, so it is asked again until it
        // holds.) Its margins are the content edges', not the floats' (`beside_floats`). The y, the band, the box as it has
        // it, its width and what it came to at that — only asked here (`measure_box`): laid out at each width it is tried at,
        // a box `n` such boxes deep would be laid out 2^n times.
        macro_rules! find_beside_floats {
            ($floats:expr, $cy:expr) => {{
                let mut y = $cy;
                // (…at least as tall as it is at any width: a band that narrows over that is not tried at its start, or a
                // nest of these is asked at each width twice, and `n` deep 2^n times)
                let least = least_height(c, inputs, run_texts, grids, children);
                let mut asked: Option<(f64, (MInfo, bool))> = None;
                'stops: loop {
                    let mut tall = least;
                    let mut band = band_beside($floats, y, tall, cl, cr);
                    // (…one as wide as its band of negative margins that come to more than the band is below it: Chrome and Firefox)
                    let pull = if is_auto(cn.width) && cn.width_kw == 0 && !cn.pct_size(0) { -Input::m(cn.ml) - Input::m(cn.mr) } else { 0.0 };
                    while let Some((bl, br)) = band.filter(|&(bl, br)| (bl, br) == (cl, cr) || br - bl >= pull) {
                        let beside = if bl == cl && br == cr { cn } else { beside_floats(&cn, bl, br, cl, cr) };
                        let w = width_in(c, (br - bl - Input::m(beside.ml) - Input::m(beside.mr)).max(0.0) + Input::m(cn.ml) + Input::m(cn.mr));
                        let answer = match asked {
                            Some((was, answer)) if was == w => answer,
                            _ => measure_box(c, w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed),
                        };
                        asked = Some((w, answer));
                        // (…its trailing margin may lie over a float, or past the content edge, as any block's may)
                        let lead = Input::m(if n.from_right() { beside.mr } else { beside.ml });
                        if (bl, br) != (cl, cr) && exceeds(outer_units(boxes[c].w, lead, 0.0), br - bl) {
                            break;
                        }
                        // (…each height it is asked at taking in the one before: the band only narrows)
                        band = band_beside($floats, y, boxes[c].h.max(tall), cl, cr);
                        if band == Some((bl, br)) {
                            break 'stops (y, bl, br, beside, w, answer);
                        }
                        tall = tall.max(boxes[c].h);
                    }
                    y = next_float_bottom($floats, y);
                }
            }};
        }
        // …and laid out where that `$found` it a place.
        macro_rules! place_beside_floats {
            ($found:expr) => {{
                let (y, bl, br, beside, w, (cm, stands)) = $found;
                if !stands {
                    measure(c, w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0);
                }
                let mut across = block_child_across(&n, &beside, bl, br, boxes[c].w);
                // (…what an auto margin does not take is reported as declared)
                if let Some(margins) = &mut across.margins {
                    if cn.auto_margins & 1 == 0 {
                        margins[3] = Input::m(cn.ml);
                    }
                    if cn.auto_margins & 2 == 0 {
                        margins[1] = Input::m(cn.mr);
                    }
                }
                boxes[c].place_across(across);
                (y, cm)
            }};
        }
        // A DIRECT text-block child coexisting with floats routes its lines around them (§9.5). Its
        // collapsed top is deterministic (a text block's top_only is of(mt), whether or not it collapses
        // through), so it can be placed BEFORE measuring — which the narrowing needs, to know each line's flow
        // position in the owner frame. A CLEARED box and a box that starts its own context are placed by their own rules
        // below; a plain block container falls through to the general path, which lays it out in this
        // context read in its own frame.
        if !ctx.items.is_empty() {
            // A child with CLEARANCE (§9.5.2): the floats it names reach below where it would be without its `clear` —
            // where its margin puts it, collapsed with those before it and with any a first descendant passes out of its
            // open top, which only a measure of it tells. It is even with their bottom, wherever that is, its margin no
            // part of its parent's (§8.3.1): a `clear: left; margin-top: 20px` first child after a 5px float is at 5,
            // and the parent at 0. One whose floats all end above it is laid out as any other child is, below.
            let hoists = first && top_open;
            let cleared = match cn.clear {
                0 => None,
                clear if hoists => ctx.clearance_of_first(content_top_rel, mt, clear),
                clear => {
                    let (mut alone, _) = measure_box(c, width_in(c, content_w), f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed);
                    settle(&mut alone);
                    let y = cursor + pending.peek(alone.top_only);
                    Some(clearance_y(&ctx.items, y, clear)).filter(|&line| line > y)
                }
            };
            if let Some(line) = cleared {
                has_child = true;
                first = false;
                all_children_through = false;
                // One that starts its own context meets the floats only as the band they leave there, as the arm below
                // places one from the flow.
                let (y, mut cm) = if cn.starts_bfc {
                    place_beside_floats!(find_beside_floats!(&ctx.items, line))
                } else {
                    // …and a plain block keeps its full width, the lines in it round the floats of a side it does not name.
                    // Past every float it still is not alone: a descendant a negative margin pulls above that line meets
                    // the floats there, and clears them or wraps round them.
                    let child_w = width_in(c, content_w);
                    let across = block_child_across(&n, &cn, content_left_rel, content_left_rel + content_w, child_w);
                    let mut inner = ctx.around(across.x, line);
                    let placed = inner.items.len();
                    let cm = measure(c, child_w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed, &mut inner, 0.0, 0.0);
                    if boxes[c].w != child_w {
                        failed.set(true);
                    }
                    boxes[c].place_across(across);
                    ctx.items.extend(inner.items[placed..].iter().map(|f| f.shifted(across.x, line)));
                    (line, cm)
                };
                settle(&mut cm);
                boxes[c].y = y;
                // (…the run before it ending there, but where only its own margin has it cleared)
                if cm.collapse_through && (hoists || line > cursor + pending.value()) {
                    boxes[c].run_end = RunEnd::Held;
                }
                cut = if hoists && cm.collapse_through { Some(Cut { run: cm.top, open: true }) } else { cut.map(|cut| cut.then(&cm)) };
                (cursor, pending) = if cm.collapse_through {
                    // (The clearfix `<div style="clear: both">`: its margins start another run, for whatever follows, the
                    // flow going on from its top margin's height over it — in this block, whose bottom margin that run is
                    // no part of, which is why a block holding floats and a clearfix is as tall as its floats.)
                    (y - cm.top_only.value(), CMargin { cleared: true, ..cm.top })
                } else {
                    (y + boxes[c].h, cm.bottom)
                };
                continue;
            }
            if cn.starts_bfc {
                // A child that ESTABLISHES a BFC does not OVERLAP the floats (§9.5): its whole border box is
                // placed in the band they leave and narrowed to it — the media-object shift, where a float and
                // a `flow-root` sibling read as two columns. The BFC barrier keeps its own top margin from
                // folding a descendant's through, so its collapsed top is deterministic.
                let t_top = CMargin::of(mt);
                let found = if hoists {
                    // (…a first child a float pushes down has clearance in effect: its margin is no part of the block's, and
                    // is spent on the way down — Chrome and Firefox both. Asked, as a `clear` is, of where its margin would
                    // have it.)
                    // (…asked before the place it takes, as which the box is to stand)
                    let pushed = (ctx.lift != 0.0).then(|| {
                        let top = content_top_rel + ctx.lift;
                        let uncut: Vec<FloatItem> = ctx.items.iter().enumerate().map(|(at, f)| f.shifted(0.0, if at < ctx.adjoining { 0.0 } else { ctx.lift })).collect();
                        find_beside_floats!(&uncut, top).0 > top
                    });
                    let found = find_beside_floats!(&ctx.items, content_top_rel);
                    if !pushed.unwrap_or(found.0 > content_top_rel) {
                        top_m.merge(t_top);
                    }
                    found
                } else {
                    pending.merge(t_top);
                    find_beside_floats!(&ctx.items, cursor + pending.value())
                };
                let (y, cm) = place_beside_floats!(found);
                boxes[c].y = y;
                cursor = y + boxes[c].h;
                pending = cm.bottom;
                cut = cut.map(|cut| cut.then(&cm));
                all_children_through = false;
                has_child = true;
                first = false;
                continue;
            } else if cn.display == DISPLAY_TEXT_BLOCK {
                // A DIRECT text-block child routes its lines around the floats. Its collapsed top is
                // deterministic (a text block's top_only is of(mt), whether or not it collapses through), so it
                // can be placed BEFORE measuring — which the narrowing needs, to know each line's owner-frame y.
                let t_top = CMargin::of(mt);
                let cy = if hoists {
                    top_m.merge(t_top);
                    content_top_rel
                } else {
                    pending.merge(t_top);
                    cursor + pending.value()
                };
                // In an rtl block a NARROWER text block sits at the inline-start = RIGHT (its right edge at
                // content_right - margin_right), as the no-float placement below puts it. A full-width one lands
                // back at content_left either way. `child_w` is its border box (`boxes[c].w` isn't set until the
                // measure below). Its lines still route around the floats through the shared `ctx`.
                let child_w = width_in(c, content_w);
                let across = block_child_across(&n, &cn, content_left_rel, content_left_rel + content_w, child_w);
                let cx = across.x;
                boxes[c].place_across(across);
                boxes[c].y = cy;
                let mut cm = measure(c, child_w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed, ctx, cx, cy);
                settle(&mut cm);
                cut = cut.map(|cut| cut.then(&cm));
                has_child = true;
                if cm.collapse_through {
                    // (…one that holds no line collapses through, as the general path below places such a
                    // child: its bottom joins the run it sits in, and the flow does not move.)
                    if hoists {
                        top_m.merge(cm.bottom);
                    } else {
                        pending.merge(cm.bottom);
                    }
                    continue;
                }
                cursor = cy + boxes[c].h;
                pending = cm.bottom;
                all_children_through = false;
                first = false;
                continue;
            }
            // …and a plain BLOCK CONTAINER beside a float falls through to the general path: §9.5 leaves it
            // its full width and lets the float OVERLAP it — only the lines inside it route around the float —
            // so all it needs is this block's context, read in its own frame.
        }
        has_child = true;
        // WHERE the child lands, and in WHICH context it is laid out, are one question: the floats of this
        // block reach into it in ITS frame (§9.5 leaves a block container its full width and lets a float
        // OVERLAP it — it is the LINES inside that route around the float), and its frame is where the flow
        // puts it. Under an OPEN top edge the FIRST in-flow child answers that for free: it sits at the
        // content top whatever its margin comes to, because the margin is hoisted into this block's own.
        // Anywhere else the position is the collapsed run, which folds in margins only the subtree knows —
        // so the child is measured once in an EMPTY context to learn them, and (where this block holds
        // floats at all) again in the context read in its own frame.
        //
        // Asked of the CONTEXT, never of the child's own top: a descendant pulled ABOVE that top by a
        // negative margin meets floats the child's border box never reaches (a `margin-top:-40px` pull-up
        // under a box starting below the float laid its text out full width where Chrome wraps it round).
        // Measured: one 1px float in a block costs ~3x over an 8191-node subtree under it, ~2.5x on a
        // page-shaped one. The factor
        // grows with nesting DEPTH, not with how far the float reaches — a translated context stays
        // non-empty all the way down, and a 1px float measures the same as a 3000px one — but only through
        // NON-first children: a chain of first children under open top edges needs no probe at all and
        // stays at ~1.4x however deep it runs. A block whose context holds no float — every block on a
        // float-free page — pays one `Vec::is_empty` and is measured once.
        let child_w = width_in(c, content_w);
        let mut sub = FloatCtx::new();
        // The throwaway measure: only a position comes out of it, and only where one isn't known already — and it is the
        // child's one layout where this block holds no float.
        let probe = if first && top_open {
            None
        } else if !ctx.items.is_empty() {
            Some(measure_box(c, child_w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed).0)
        } else {
            Some(measure_flowed(c, child_w, inputs, runs, run_texts, grids, children, boxes, failed, &mut sub))
        };
        // In an rtl block the in-flow children start at the RIGHT content edge (r1): the child's own right
        // edge sits at content_right - margin_right, so its left is that minus its width. A block that fills
        // the width lands back at content_left + margin_left, so this covers both.
        let across = block_child_across(&n, &cn, content_left_rel, content_left_rel + content_w, child_w);
        let cx = across.x;
        let mut among = None; // (…where it is among the floats: `measure_among_floats!`)
        let mut cm = if !ctx.items.is_empty() {
            let (y, cm, floats) = match probe {
                Some(alone) => measure_among_floats!(alone, cx, child_w, |cm: &MInfo| cursor + pending.peek(cm.top_only)),
                None => {
                    let mut inner = ctx.around_first(cx, content_top_rel);
                    let placed = inner.items.len();
                    let cm = measure(c, child_w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed, &mut inner, 0.0, 0.0);
                    (content_top_rel, cm, inner.items.split_off(placed))
                }
            };
            sub.items = floats;
            among = Some(y);
            cm
        } else {
            match probe {
                Some(p) => p,
                // The first child under an open top edge, with no float in the context: nothing was measured
                // for the position, so this is its one measure.
                None => measure_flowed(c, child_w, inputs, runs, run_texts, grids, children, boxes, failed, &mut sub),
            }
        };
        settle(&mut cm);
        // A box whose used width the measure settled for itself (a replaced leaf) would be placed against a
        // stale one — everything that reaches here with floats around it is a plain block container, whose
        // width is the one it was given, and this says so rather than assuming it.
        if boxes[c].w != child_w {
            boxes[c].place_across(block_child_across(&n, &cn, content_left_rel, content_left_rel + content_w, boxes[c].w));
            if !ctx.items.is_empty() {
                failed.set(true);
            }
        } else {
            boxes[c].place_across(across);
        }
        // A child that collapses THROUGH an open top edge leaves the run in this block's own top margin and
        // does not push the next sibling with it — which is also why the escaped floats below cannot wait for
        // the end of the loop body: this arm leaves it early.
        let hoisted_through = first && top_open && cm.collapse_through;
        all_children_through &= cm.collapse_through;
        cut = cut.map_or(cm.cut.filter(|_| first && top_open), |cut| Some(cut.then(&cm)));
        if first && top_open {
            // The first in-flow child's top margin collapses with this node's top margin (collapse-
            // through the open top edge): it propagates up, and the child sits AT the content top.
            top_m.merge(cm.top);
            boxes[c].y = content_top_rel;
            if cm.collapse_through {
                // …and a child that collapses THROUGH leaves the run where it put it — in the parent's own
                // top margin — without also pushing the next sibling with it, which would count it twice (a
                // `margin: 20px 0` empty box followed by a `margin: 15px 0` one would put the second at 40 where
                // Chrome says 20). The next sibling is still the FIRST whose top joins the parent's — the run
                // keeps joining while children come back through: leave `first` alone and `pending` empty.
            } else {
                cursor = content_top_rel + boxes[c].h;
                pending = cm.bottom;
            }
        } else {
            // Place at the run ABOVE the child's own bottom (top_only) — for a through child that is its
            // top margin only, so its bottom does not push it down; for a normal child top_only == top.
            pending.merge(cm.top_only);
            let y = among.unwrap_or(cursor + pending.value());
            boxes[c].y = y;
            if cm.collapse_through {
                pending.merge(cm.bottom); // then the child's bottom folds on to the next sibling
            } else {
                cursor = y + boxes[c].h;
                pending = cm.bottom;
            }
        }
        // …and now the child's origin is known, so what escaped it can be read in this block's frame.
        let (dx, dy) = (boxes[c].x, boxes[c].y);
        ctx.items.extend(sub.items.iter().map(|f| f.shifted(dx, dy)));
        if !hoisted_through {
            first = false;
        }
    }

    drop(end_run); // (its boxes' margins as declared from here on)
    if after_spanner {
        cursor += pending.value();
        pending = CMargin::new();
    }
    if clamp_at.is_none() && line_clamp_behind(None, clamp_entered) {
        clamp_at = Some((cursor, pending, has_child));
        clamp_holder = last_in_flow;
    }
    let (cursor, pending, has_child) = clamp_at.unwrap_or((cursor, pending, has_child));
    if n.line_clamp > 0 {
        boxes[i].clamp_point = clamp_at.map(|_| cursor + pending.value());
    }
    // (…and the boxes past its holder are suppressed — "any in-flow or floating boxes that follow the clamp point", not an
    // out-of-flow box, whose containing block decides it. Asked only where a line-clamp container counts, as every box in
    // its flow is measured afresh; a flag a container that no longer clamps leaves behind is read as none, hit_test.rs
    // `suppressed_at`)
    let kept = match (clamp_at, clamp_holder) {
        (None, _) => children[i].len(),
        (Some(_), Some(h)) => children[i].iter().position(|&c| c == h).map_or(0, |at| at + 1),
        (Some(_), None) => 0,
    };
    if line_clamping() {
        for (at, &c) in children[i].iter().enumerate() {
            boxes[c].suppressed = at >= kept && inputs[c].get().out_of_flow == 0;
        }
    }

    // The block's baselines: the first / last in-flow, non-floated child that has one (`child_baselines`) — of the
    // children before the clamp point, the boxes it suppresses "not taken into account" (CSS Overflow 4 §5.3.1).
    let (fb, lb, ib) = child_baselines(&n, children[i][..kept].iter().copied(), inputs, boxes);
    boxes[i].first_baseline = fb;
    boxes[i].last_baseline = lb;
    boxes[i].inline_block_baseline = ib;

    // (…a multi-column container's floats and last margin in its columns with the rest)
    let (cursor, pending) = match columns {
        Some(plan) => {
            let flow = (cursor + pending.value()).max(floats_bottom(&ctx.items));
            (content_top_rel + break_columns(i, &n, plan, flow, n.most_content_h(), inputs, children, boxes), CMargin::new())
        }
        None => (cursor, pending),
    };

    let mut bottom_m = CMargin::of(Input::m(n.mb));
    // What the flow alone came to: the auto height, a table cell's `natural_h`, what a keyword `min-height` or `max-height`
    // of a declared height stands for (`height_bounds`), and what `align-content` places in that height — `laid_h` before
    // size containment has its say.
    let laid_h = if is_auto(n.height) || n.height_is_floor || n.block_align != 0 || n.content_height_bound(0) || n.content_height_bound(1) {
        let flow_bottom = if !has_child && columns.is_none() {
            content_top_rel // empty block: just its own vertical edges (0 when all open)
        } else if bottom_open && !pending.cleared {
            // The last child's trailing margin collapses with this node's bottom margin (open bottom
            // edge, auto height): it propagates up rather than adding to the height.
            bottom_m.merge(pending);
            cursor
        } else {
            cursor + pending.value() // closed bottom, or a run of its own: the trailing margin is contained
        };
        // A block that OWNS a float context CONTAINS its floats: its auto height grows to the lowest of
        // them (§9.5 — the `overflow:hidden` / `flow-root` clearfix). Only the owner grows; -inf else.
        // (…but for a clamp point it holds: a float before it is clipped at the content edge, one after it suppressed, §5.3.1)
        let floats_to = if n.starts_bfc && clamp_at.is_none() && columns.is_none() { floats_bottom(&ctx.items) } else { f64::NEG_INFINITY };
        // The CONTENT height is what floors at zero — a net-negative run of collapse-through children can
        // leave the flow ABOVE the content top, and the block is then zero-content-tall, not zero-tall: its
        // own padding and borders still take their room.
        content_top_rel + (flow_bottom.max(floats_to) - content_top_rel).max(0.0) + n.pb + n.bb
    } else {
        f64::NAN
    };
    // (…the spanners in it, which are out of the columns it is in, no part of the height it asks for: columns.rs)
    let (spanned, below) = if columns.is_none() { columns::spanned(i, inputs, children, boxes) } else { (0.0, 0.0) };
    let flow_h = if laid_h.is_nan() { laid_h } else { n.flow_height(laid_h - spanned) };
    let box_h = if is_auto(n.height) {
        flow_h
    } else if n.height_is_floor {
        // A TABLE CELL: the declared height is a floor the content grows past (§17.5.3).
        flow_h.max(n.border_height(n.height).max(n.least_height()))
    } else {
        n.border_height(n.height).max(n.least_height())   // a border box is never smaller than its border+padding (content ≥ 0)
    };
    // (A table CELL's block-axis min/max are none on the record — see the text arm.)
    let flowed = box_h;
    let [least, most] = n.height_bounds(if n.height_is_floor { box_h } else { flow_h });
    let box_h = clamp_min_max(box_h, least, most).max(n.least_height());   // (…the edges a floor after it, as in the text arm)
    // …and a `min-height` or `max-height` that MOVED that auto height keeps the last child's trailing margin from the
    // bottom edge after all: it stays inside, and takes no room there (Chrome and Firefox: a body of `min-height: 60px`
    // around a 50px child with a 20px bottom margin is 60 tall, and the root 76 — 78 had the margin passed out). CSS 2.1
    // §8.3.1 asks a `min-height` of zero, which the engines read as one that leaves the height be; `max-height` it does
    // not name.
    let cut = cut.map(|cut| Cut { open: cut.open && bottom_open && n.height_adjoins && n.minh_adjoins, ..cut });
    let clamped_h = is_auto(n.height) && box_h != flowed;
    if clamped_h && bottom_open && has_child {
        bottom_m = CMargin::of(Input::m(n.mb));
    }

    let box_h = if spanned > 0.0 { (box_h + spanned).max(below) } else { box_h };
    boxes[i].nid = n.nid;
    boxes[i].w = w;
    boxes[i].h = box_h;
    boxes[i].clamped_h = clamped_h;
    boxes[i].natural_h = n.height_is_floor.then_some(flow_h);
    if scrolled && has_child {
        let left = n.bl + n.pl;
        boxes[i].line_rect = Some([left, content_top_rel, left, flow_end.max(cursor + pending.value())]);
    }
    align_contents(i, &n, laid_h, inputs, children, boxes);

    // §8.3.1: a block collapses THROUGH — its top and bottom margins are one adjoining set that passes
    // to its neighbours — when it has no border/padding, an adjoining height and min-height (auto or
    // zero, per the DECLARATION), a zero box, and every in-flow child itself collapses through (so a
    // childless empty block, and a wrapper whose children are all empty, both collapse; a text-block or
    // sized child stops it).
    let collapse_through = !n.starts_bfc
        && n.height_adjoins
        && n.minh_adjoins
        && all_children_through
        && n.bt == 0.0
        && n.bb == 0.0
        && n.pt == 0.0
        && n.pb == 0.0
        && box_h == 0.0;
    if collapse_through {
        let top_only = top_m; // the top run alone — where this box is placed
        top_m.merge(bottom_m); // the run it hands up and down is top and bottom joined
        boxes[i].run_end = RunEnd::Through;
        return MInfo { top: top_m, top_only, bottom: top_m, collapse_through: true, cut: None };
    }
    // (…the margins of a run that all went out of its top being no part of its end)
    if bottom_open && !clamped_h && !trims_end && !pending.cleared && clamp_at.is_none() && !(first && top_open) {
        boxes[i].run_end = RunEnd::Passed;
    }
    MInfo { cut, ..MInfo::apart(top_m, bottom_m) }
}

// `Input::margin_trim`: the content box's block-start and block-end edge — and, of a box that is handed to be laid out again
// for the edge of one around it (`trim_to_end`), that all in it is of the run there, or that it is laid out up to that run.
pub(crate) const TRIM_START: u8 = 1;
pub(crate) const TRIM_END: u8 = 2;
const TRIM_RUN: u8 = 4;
const TRIM_LAID: u8 = 8;
// Boxes in the run of margins at a trimmed edge, with no margins for as long as this lasts, and then the declared ones again.
struct TrimmedRun<'a> {
    inputs: &'a [Cell<Input>],
    children: &'a [usize],
    // …each one in flow, with its `mt`, `mb` and `margin_trim`.
    declared: Vec<(usize, f64, f64, u8)>,
}
impl<'a> TrimmedRun<'a> {
    fn of(children: &'a [usize], inputs: &'a [Cell<Input>]) -> Self {
        let mut declared = Vec::with_capacity(children.len());
        for &c in children {
            let k = inputs[c].get();
            if k.in_flow() {
                declared.push((c, k.mt, k.mb, k.margin_trim));
                inputs[c].set(Input { mt: 0.0, mb: 0.0, margin_trim: TRIM_RUN, ..k });
            }
        }
        TrimmedRun { inputs, children, declared }
    }
}
impl Drop for TrimmedRun<'_> {
    fn drop(&mut self) {
        for &(c, mt, mb, margin_trim) in &self.declared {
            self.inputs[c].set(Input { mt, mb, margin_trim, ..self.inputs[c].get() });
        }
    }
}
// Block container `i`'s content, laid out from `top` down, ended without the margins it ends with (css-box-4 §3.3.1: "the
// block-end margin of a block-level last child" and "any margin collapsed with these margins"): the last child that the run
// does not go through, where it ends — the content with it — and the children after it, all empty. With no float around, those
// are just where it ends, and so are the ones that end it in turn; with one, a `clear` or a float among them may put them
// elsewhere, and they are handed back to be laid out again from there, the last child's own laid out again here.
#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn trim_to_end<'a>(
    i: usize,
    top: f64,
    inputs: &'a [Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &'a [Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
    ctx: &mut FloatCtx,
) -> (Option<usize>, f64, Option<TrimmedRun<'a>>) {
    let handed = inputs[i].get().margin_trim;
    if handed & TRIM_RUN != 0 {
        return (None, top, Some(TrimmedRun::of(&children[i], inputs)));
    }
    // The last child and the ones after it, in box `i` and in each last child whose own margins go out of its bottom.
    let mut run: Vec<(usize, Option<usize>, &'a [usize])> = Vec::new();
    let mut within = Some(i);
    while let Some(at) = within {
        let last = children[at].iter().rposition(|&c| inputs[c].get().in_flow() && boxes[c].run_end != RunEnd::Through);
        let (last, after) = (last.map(|k| children[at][k]), &children[at][last.map_or(0, |k| k + 1)..]);
        run.push((at, last, after));
        within = last.filter(|&c| boxes[c].run_end == RunEnd::Passed);
    }
    let end_of = |at: usize, last: Option<usize>, boxes: &[Box]| match last {
        Some(c) => boxes[c].y + boxes[c].h,
        None if at == i => top,
        None => inputs[at].get().bt + inputs[at].get().pt,
    };
    let (_, last, after) = run[0];
    if handed & TRIM_LAID == 0 {
        if ctx.items.is_empty() {
            for (at, last, after) in run {
                let end = end_of(at, last, boxes);
                for &c in after.iter().filter(|&&c| inputs[c].get().out_of_flow != OOF_LEGEND) {
                    boxes[c].y = end;
                }
                contents_moved(at);
            }
            return (last, end_of(i, last, boxes), None);
        }
        // (…past a clamp point there is no end of the content to lay out)
        if run.iter().all(|(.., after)| after.is_empty()) || line_clamped() {
            return (last, end_of(i, last, boxes), None);
        }
        let floats: usize = run.iter().map(|(.., after)| floats_among(after, inputs, children)).sum();
        ctx.items.truncate(ctx.items.len() - floats);
    }
    if let Some(c) = last.filter(|_| run[1..].iter().any(|(.., after)| !after.is_empty())) {
        let (k, Box { x, y, w, .. }) = (inputs[c].get(), boxes[c]);
        inputs[c].set(Input { margin_trim: TRIM_LAID, ..k });
        let mut inner = ctx.around(x, y);
        let placed = inner.items.len();
        measure_uncached(c, w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed, &mut inner, 0.0, 0.0);
        ctx.items.extend(inner.items[placed..].iter().map(|f| f.shifted(x, y)));
        inputs[c].set(Input { margin_trim: k.margin_trim, ..inputs[c].get() });
        contents_moved(c);
    }
    (last, end_of(i, last, boxes), Some(TrimmedRun::of(after, inputs)))
}

// `Input::block_align`: the contents centred in the content box or at its end — `BLOCK_UNSAFE` also where they are taller than
// it, and otherwise at its start then ("If no <overflow-position> is specified […] then alignment is safe").
pub(crate) const BLOCK_CENTER: u8 = 1;
pub(crate) const BLOCK_END: u8 = 2;
pub(crate) const BLOCK_UNSAFE: u8 = 4;
// The contents of block container `i`, just laid out from the top of its content box and come to a border box `laid_h` tall,
// where its `align-content` puts them in the height it has, its baselines with them — a scrolling button's, which are its
// contents' where another scroll container's are its edges, no further than its border edges (§9.1: "clamped to the border
// edge").
fn align_contents(i: usize, n: &Input, laid_h: f64, inputs: &[Cell<Input>], children: &[Vec<usize>], boxes: &mut [Box]) {
    if n.block_align != 0 {
        let room = boxes[i].h - laid_h;
        let room = if n.block_align & BLOCK_UNSAFE != 0 { room } else { room.max(0.0) };
        let shift = if n.block_align & BLOCK_CENTER != 0 { room / 2.0 } else { room };
        if shift != 0.0 {
            shift_contents(i, shift, inputs, children, boxes);
            let b = &mut boxes[i];
            for at in [&mut b.first_baseline, &mut b.last_baseline, &mut b.inline_block_baseline, &mut b.clamp_point].into_iter().flatten() {
                *at += shift;
            }
        }
    }
    if n.is_button && n.scrolls_y {
        let b = &mut boxes[i];
        for at in [&mut b.first_baseline, &mut b.last_baseline, &mut b.inline_block_baseline].into_iter().flatten() {
            *at = at.clamp(0.0, b.h);
        }
    }
}
// What box `i` holds, moved down it: its children — an out-of-flow one's static position is in its flow too — and its own
// lines, with the fragments and the text on them. (…not a fieldset's rendered legend, which is out of the box its contents
// are in: HTML §15.3.13) A multi-column container's are on its strip, and its columns move.
fn shift_contents(i: usize, shift: f64, inputs: &[Cell<Input>], children: &[Vec<usize>], boxes: &mut [Box]) {
    if inputs[i].get().multicol() {
        return shift_columns(i, shift);
    }
    for &c in children[i].iter().filter(|&&c| inputs[c].get().legend_align == 0) {
        boxes[c].y += shift;
    }
    if let Some([_, top, _, bottom]) = &mut boxes[i].line_rect {
        *top += shift;
        *bottom += shift;
    }
    shift_frags(i, 0.0, shift);
}

// Flex layout for a `row` OR `column` (§9.7), nowrap or wrap, main axis forward or reversed, in any writing
// mode — `flex_main_is_x` is the PLAN's answer (the walk's `FlexPlan`), so a vertical row arrives here as a
// main-Y layout and needs no mode of its own.
// `measure_flex` SIZES the items (`flex_row_sizes` / `flex_column_sizes`: flex base, clamps, line breaking,
// grow / shrink), DISTRIBUTES them on the MAIN axis (justify-content + gap + main-axis auto margins) and ALIGNS
// them on the CROSS axis (align-items/self + cross-axis auto margins), then sizes the container's own box
// (a ROW's auto height its content's clamped by min/max-height, the line its items align in — §9.4 step 15). Each item's subtree is laid out by the ordinary `measure` at its resolved border box, in a
// fresh float context (an item is its own formatting context).
// CSS Flexbox §9.7, "resolve the flexible lengths": the line's free
// space goes to (or comes from) the items in proportion to their factors, each result clamped by that item's
// own minimum and maximum (`clamp_of`). Which way the line flexes is decided ONCE, from the HYPOTHETICAL sizes
// (each base already clamped). An item that cannot flex that way, or whose base already violates its clamp in
// that direction, is frozen at its hypothetical size; §9.7.4's scaled shrink factor weights by the INNER base;
// factors summing below 1 hand out only that fraction of the INITIAL free space; after each round the items
// that violated in the direction of the total violation freeze and the rest flex again against what those
// gave up. An indefinite main size (`available` None — an auto-height column) has no free space either way.
fn resolve_flexible_lengths(bases: &[f64], inner: &[f64], grow: &[f64], shrink: &[f64], available: Option<f64>, clamp_of: &dyn Fn(usize, f64) -> f64) -> Vec<f64> {
    let n = bases.len();
    let mut sizes: Vec<f64> = bases.to_vec();
    let hypothetical: Vec<f64> = (0..n).map(|i| clamp_of(i, bases[i])).collect();
    let wanted: f64 = hypothetical.iter().sum();
    let room = available.unwrap_or(wanted);
    let growing = room >= wanted;
    let factor_of = |i: usize| if growing { grow[i] } else { shrink[i] * inner[i] };
    let flex_factor_of = |i: usize| if growing { grow[i] } else { shrink[i] };
    let mut frozen = vec![false; n];
    for i in 0..n {
        frozen[i] = flex_factor_of(i) <= 0.0 || if growing { hypothetical[i] < bases[i] } else { hypothetical[i] > bases[i] };
        if frozen[i] {
            sizes[i] = hypothetical[i];
        }
    }
    let mut raw = vec![0.0f64; n];
    let mut initial: Option<f64> = None;
    for _round in 0..=n {
        let (mut free, mut weight, mut factors) = (room, 0.0f64, 0.0f64);
        for i in 0..n {
            if frozen[i] {
                free -= sizes[i];
                continue;
            }
            free -= bases[i];
            weight += factor_of(i);
            factors += flex_factor_of(i);
        }
        if weight <= 0.0 {
            break;
        }
        let init = *initial.get_or_insert(free);
        let mut space = free;
        if factors < 1.0 {
            let part = init * factors;
            if part.abs() < free.abs() {
                space = part;
            }
        }
        let mut violation = 0.0f64;
        for i in 0..n {
            if frozen[i] {
                continue;
            }
            raw[i] = bases[i] + (space * factor_of(i)) / weight;
            sizes[i] = clamp_of(i, raw[i]);
            violation += sizes[i] - raw[i];
        }
        if violation == 0.0 {
            break;
        }
        for i in 0..n {
            if !frozen[i] && (if violation > 0.0 { sizes[i] > raw[i] } else { sizes[i] < raw[i] }) {
                frozen[i] = true;
            }
        }
    }
    sizes
}

// A flex ROW's item widths, per line. `flow` indexes the in-flow items (positions into `kids`); `lines` groups them.
// Each item's flex BASE is, in the spec's order, its `flex-basis` (a length, or an intrinsic keyword answered from its
// content), else its declared width (unless the basis is `content`), else its content's max-content
// (`intrinsic_widths`) — and whether that base came FROM the content, in which case it is its own minimum and no floor
// can bind. The automatic minimum (`min-width: auto`) is the item's min-content — zero when it scrolls in the main axis
// — applied only where it can bind; a declared min/max-width clamps on top (max first, §4.5). What an item's lines have
// left is shared by `resolve_flexible_lengths` — an item that measured nothing being 0 wide, as in Chrome and Firefox.
// Returns the per-position width, or None when an item's content can't be measured (the caller then fails the pass).
fn flex_row_sizes(
    kids: &[usize],
    flow: &[usize],
    lines: &mut Vec<Vec<usize>>,
    content_w: f64,
    gap: f64,
    breaking: Breaking,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
) -> Option<Vec<f64>> {
    let cnt = kids.len();
    // (…an item read the way the row runs, an orthogonal one's block size its main size: `Input::outer`)
    let item = |p: usize| inputs[kids[p]].get().outer();
    let mut base = vec![0.0f64; cnt];
    let mut content_based = vec![false; cnt];
    let mut min_auto: Vec<Option<f64>> = vec![None; cnt]; // memoised automatic minimum
    for &p in flow {
        let c = kids[p];
        let k = item(p);
        let edges = k.edges_x();
        let extra = if k.border_box { 0.0 } else { edges };
        let basis = k.flex_basis_at(content_w);
        // (…no less than its edges, whatever `box-sizing` counts in it)
        base[p] = if !is_auto(basis) {
            (basis + extra).max(edges)
        } else if matches!(k.flex_basis_kw, 2 | 3 | 4) {
            content_based[p] = true;
            let kw = k.flex_basis_kw - 1;
            let (min, max) = undeclared_widths(c, kw, inputs, runs, run_texts, grids, children)?;
            keyword_width(kw, min, max, content_w - Input::m(k.ml) - Input::m(k.mr), edges - k.decl_edges_x)
        } else if k.flex_basis_kw != 1 && !is_auto(k.width) {
            (k.width + extra).max(edges)
        } else if k.replaced {
            content_based[p] = true;
            let room = (content_w - Input::m(k.ml) - Input::m(k.mr)).max(0.0);
            replaced_own_width(&k, Some(if k.ratio_only { inputs[c].get().ratio_room(room) } else { room }))?
        } else {
            content_based[p] = true;
            // What the item's CONTENT wants, its BASIS-LESS edges corrected to the real ones: a percentage
            // padding resolves against nothing in an intrinsic measure but against this container's content width
            // in the item's box. `flex-basis: content` looks PAST a declared width, which only `undeclared_widths` does
            // (`intrinsic_widths` would pin the base to it).
            // (…its min and max set aside, which clamp its hypothetical size alone; and through its preferred aspect ratio
            // where its height is definite, §9.2 step 3 B — but a table's, no narrower than its columns)
            let bounded = !is_auto(k.max_w) || k.min_w > 0.0 || k.bound_kw != [0; 2];
            let ratio = ratio_width(&k).filter(|_| k.flex_basis_kw == 1 || (bounded && k.display != DISPLAY_TABLE));
            if let Some(w) = ratio {
                content_based[p] = false;
                w
            } else if k.flex_basis_kw == 1 {
                undeclared_widths(c, 0, inputs, runs, run_texts, grids, children)?.1 + edges - k.decl_edges_x
            } else {
                let (min, max) = if bounded {
                    undeclared_widths(c, k.width_kw, inputs, runs, run_texts, grids, children)?
                } else {
                    intrinsic_widths(c, inputs, runs, run_texts, grids, children)?
                };
                let pct = edges - k.decl_edges_x;
                if k.width_kw == 3 { keyword_width(3, min, max, (content_w - Input::m(k.ml) - Input::m(k.mr)).max(0.0), pct) } else { max + pct }
            }
        };
    }
    // The automatic minimum (`min-width: auto`), measured at most once per item and only where the clamp can
    // ask for it. A content-based item's base is its own maximum, so its floor is asked only once its line SHRINKS; every
    // other auto-minimum item's floor is asked by its hypothetical size.
    // (…a vertical item's `min-width: min-content`, a keyword of its block size, being what its ratio makes that)
    let floor_of = |p: usize, inputs: &[Cell<Input>]| -> Option<f64> {
        let (c, k) = (kids[p], inputs[kids[p]].get().outer());
        if let Some(w) = ratio_width(&k).filter(|_| k.bound_kw[0] != 0) {
            return Some(w);
        }
        Some(if k.scrolls_x { k.edges_x() } else { automatic_min_width(c, &k, inputs, runs, run_texts, grids, children)? })
    };
    for &p in flow {
        if is_auto(item(p).min_w) && !content_based[p] {
            min_auto[p] = Some(floor_of(p, inputs)?);
        }
    }
    let clamp_with = |floors: &Vec<Option<f64>>, p: usize, size: f64| -> f64 {
        let k = item(p);
        let extra = if k.border_box { 0.0 } else { k.edges_x() };
        let mut out = size;
        if is_auto(k.min_w) && !(content_based[p] && size >= base[p]) {
            out = out.max(floors[p].unwrap_or(0.0));
        }
        if !is_auto(k.max_w) && k.max_w >= 0.0 {
            out = out.min(k.max_w + extra);
        }
        if !is_auto(k.min_w) && k.min_w >= 0.0 {
            out = out.max(k.min_w + extra);
        }
        out.max(k.edges_x())
    };
    // Lines are broken on the HYPOTHETICAL outer sizes (each base clamped). A content-based
    // item's hypothetical size is at least its base, so no unmeasured floor is consulted here.
    let clamp_of = |p: usize, size: f64| clamp_with(&min_auto, p, size);
    let outer = |p: usize| outer_units(clamp_of(p, base[p]), Input::m(item(p).ml), Input::m(item(p).mr));
    *lines = breaking.lines(flow, outer, gap, content_w);
    let mut widths = vec![0.0f64; cnt];
    for line in lines.iter() {
        let n = line.len();
        let mut taken = gap * n.saturating_sub(1) as f64;
        for &p in line {
            let k = item(p);
            taken += Input::m(k.ml) + Input::m(k.mr);
        }
        let avail = (content_w - taken).max(0.0);
        let bases: Vec<f64> = line.iter().map(|&p| base[p]).collect();
        // A line that SHRINKS (its hypothetical sizes exceed the room) may take a content-based item below its
        // base, where its floor binds — measure those floors now, before the resolution asks for them.
        let wanted: f64 = line.iter().map(|&p| clamp_of(p, base[p])).sum();
        let mut floors = min_auto.clone();
        if wanted > avail {
            for &p in line {
                if is_auto(item(p).min_w) && floors[p].is_none() {
                    floors[p] = Some(floor_of(p, inputs)?);
                }
            }
        }
        let inner: Vec<f64> = line.iter().map(|&p| (base[p] - item(p).edges_x()).max(0.0)).collect();
        let grow: Vec<f64> = line.iter().map(|&p| item(p).flex_grow).collect();
        let shrink: Vec<f64> = line.iter().map(|&p| item(p).flex_shrink).collect();
        let line_clamp = |j: usize, size: f64| clamp_with(&floors, line[j], size);
        let sizes = resolve_flexible_lengths(&bases, &inner, &grow, &shrink, Some(avail), &line_clamp);
        for (j, &p) in line.iter().enumerate() {
            widths[p] = sizes[j];
        }
    }
    Some(widths)
}

// What an item of a flex column is still to be laid out at, its size settled…
#[derive(Clone, Copy)]
enum Relaid {
    // …at its auto height: that is what it came to, its contents standing as laid out otherwise;
    AtAuto,
    // …at its flex base size, its own — a table's within its bounds, its caption on top;
    AtBase { h: f64, own: bool },
    // …at the size it flexed to, its wrapper's, which may be its content's (`Input::height_is_own`);
    Flexed { h: f64, own: bool },
    // …as tall as that, its height indefinite all the same: what its content came to, flexed in a column that has none.
    AsTall(f64),
}
// An item's auto-height measure: the width it was asked at and its height there, whether that is no answer to a DEFINITE
// question of the same height — its own min/max clamp moved it (`Box::clamped_h`), or a percentage height in it read the
// indefinite basis as nothing (`INDEF_PCT_H_READS`: a flexed item's size is definite, §9.8) — whether its contents
// stand as that measure lays them out, and what of a table's height is its captions', which its min and max leave out.
#[derive(Clone, Copy)]
struct Measure {
    w: f64,
    h: f64,
    stale: bool,
    stands: bool,
    captions: f64,
}

// A flex COLUMN's main size: its content height where that is `definite` — a declared or imposed one, not that of a column
// measured for its content height (`item_auto_height`), whose main size is its content whatever it declares — else a
// min-height FLOOR (NaN = none) and a max-height `cap` (NaN = none), never below the min-height: where the two conflict the
// minimum wins, CSS 2.2 §10.7. Its lines break against the definite height or the cap. (A definite one its ratio makes is
// no less than its automatic minimum, `floored`: for a column that wraps, its tallest item — CSS Sizing 4 §4.3.)
#[derive(Clone, Copy)]
struct ColumnMain {
    size: f64,
    definite: bool,
    floored: bool,
    cap: f64,
}
impl ColumnMain {
    fn of(n: &Input) -> ColumnMain {
        let content = |h: f64| (n.border_height(h) - n.edges_y()).max(0.0);
        let least = if is_auto(n.min_h) || n.min_h < 0.0 { 0.0 } else { content(n.min_h) };
        ColumnMain {
            size:     n.content_h_or_floor(),
            definite: n.definite_content_h().is_some(),
            floored:  n.height_is_floor,
            cap:      if is_auto(n.max_h) || n.max_h < 0.0 { f64::NAN } else { content(n.max_h).max(least) },
        }
    }
}

// A flex COLUMN's item sizes, everything up to placement. The CROSS axis
// first: an item's width is its declared width, else the container's room when it stretches (a single-line
// column's line IS the container) or its shrink-to-fit width (`intrinsic_widths` clamped to the room), clamped by
// its min/max-width. Its flex BASE is its `flex-basis` (a length against the main size, content-box per
// `box-sizing`), else its declared height, else its content height MEASURED at that width; the automatic minimum
// (`min-height: auto`) is that same measure (zero when the item scrolls), asked only where it can bind, and the
// declared min/max-height clamp on top. A WRAPPING column breaks against a DEFINITE main size (the height, or a
// `max-height` cap), each line as wide as its widest item, `align-content` growing the lines, and a stretched item
// is then widened to its line (`restretched`). Each line's heights are shared by `resolve_flexible_lengths`
// against the definite main size, or re-resolved against a `min-height` floor the items underrun or a
// `max-height` cap they overrun. Returns per position the width and what the item is still to be laid out at (`Relaid`),
// None where it stands as it was measured.
fn flex_column_sizes(
    kids: &[usize],
    flow: &[usize],
    lines: &mut Vec<Vec<usize>>,
    line_crosses: &mut Vec<f64>,
    content_w: f64,
    ColumnMain { size, definite: height_definite, floored, cap }: ColumnMain,
    percentage_h: f64,
    gap: f64,
    cross_gap: f64,
    breaking: Breaking,
    align_content_code: u8,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
) -> Option<Vec<(f64, f64, Option<Relaid>)>> {
    let cnt = kids.len();
    // (…an item read the way the column runs, an orthogonal one's inline size its main size: `Input::outer`)
    let item = |p: usize| inputs[kids[p]].get().outer();
    let floor = if height_definite { f64::NAN } else { size };
    // A MULTI-LINE container is one that SAYS `wrap` (its items shrink to fit and its line is as wide as its
    // widest item, `align-content` placing it); it BREAKS only against a definite capacity with more than one item.
    let multiline = breaking.wraps;
    // (…an item that is not stretched to the container having the part of it that is a line's)
    let line_w = breaking.line_room(content_w, cross_gap);
    let mut width = vec![0.0f64; cnt];
    let mut decl_h = vec![f64::NAN; cnt]; // the declared border-box height, NaN = auto
    for &p in flow {
        let c = kids[p];
        let k = item(p);
        let stretches = k.flex_stretch && !multiline;
        let avail_w = (if stretches { content_w } else { line_w } - Input::m(k.ml) - Input::m(k.mr)).max(0.0);
        width[p] = if stretches {
            // A stretched item fills its line, the container, whatever size it has of its own or its ratio makes of a
            // height it declares.
            stretched_width(&k, avail_w)
        } else {
            // …where a multi-line column's line is only as wide as its widest item, so the item starts at its
            // shrink-to-fit width and is re-stretched once the line has a size — except a replaced box of a ratio, whose two
            // axes are derived from each other: it takes the container's width either way.
            let auto_w = if k.replaced && k.flex_stretch && k.ratio {
                avail_w
            } else {
                shrink_to_fit_width(c, avail_w, inputs, runs, run_texts, grids, children)?
            };
            ratio_floor(c, used_width(&k, auto_w), inputs, runs, run_texts, grids, children)
        };
        if k.replaced {
            decl_h[p] = replaced_height(&k, width[p]); // a replaced item's height is definite (its size, at that width)
        } else if !is_auto(k.height) {
            let h = k.border_height(k.height).max(k.least_height());
            decl_h[p] = clamp_min_max(h, k.border_height(k.min_h), k.border_height(k.max_h)).max(0.0);
        }
    }
    // The width a replaced item or one of a preferred aspect ratio has whatever height it declares: the one it is stretched
    // to or declares, else the one its content gives it…
    let own_width = |p: usize, k: Input, width: &Vec<f64>| -> Option<f64> {
        let c = kids[p];
        if k.flex_stretch && !multiline || !k.replaced && !is_auto(k.width) {
            return Some(width[p]);
        }
        let own = k.with_imposed_height(MEASURE_AUTO_HEIGHT);
        let room = (line_w - Input::m(k.ml) - Input::m(k.mr)).max(0.0);
        if k.replaced {
            return Some(used_width(&own, replaced_own_width(&own, Some(room))?));
        }
        let mut held = Held::new(inputs);
        held.hold(c, inputs[c].get().with_outer_height(MEASURE_AUTO_HEIGHT));
        Some(used_width(&own, shrink_to_fit_width(c, room, inputs, runs, run_texts, grids, children)?))
    };
    // …and its height at that, by its ratio (§9.2 step 3 B) — each as the record `k` has it, the item's or one with its bounds
    // set aside.
    let own_height = |p: usize, k: Input, width: &Vec<f64>| -> Option<f64> {
        let own = k.with_imposed_height(MEASURE_AUTO_HEIGHT);
        let w = own_width(p, k, width)?;
        if own.replaced { Some(replaced_height(&own, w)) } else { own.ratio_height(w) }
    };
    // Whether the column may flex its items, so that what their base sizes are past their bounds tells (…where it has no room
    // to share, an item is as tall as those leave its content, which it is laid out at once as).
    let flexes = height_definite || !is_auto(floor) || !is_auto(cap);
    // The content height of item `p` at its current width, measured at most once (its auto height, the
    // declared one set aside — MEASURE_AUTO_HEIGHT — and its bounds, which clamp its hypothetical size alone, §9.2 step 3),
    // memoised in `measured`.
    let mut measured: Vec<Option<Measure>> = vec![None; cnt];
    let measure_of = |p: usize, width: &Vec<f64>, measured: &mut Vec<Option<Measure>>, boxes: &mut [Box]| -> Option<f64> {
        if measured[p].is_none() {
            let c = kids[p];
            let k = item(p);
            let w = if k.aspect > 0.0 && (!k.flex_stretch || multiline) { own_width(p, k, width)? } else { width[p] };
            let reads = INDEF_PCT_H_READS.with(|n| n.get());
            let mut held = Held::new(inputs);
            if flexes && k.height_bounded() && !(k.aspect > 0.0) {
                held.hold(c, inputs[c].get().through_outer(Input::without_height_bounds));
            }
            let (_, stands) = measure_box(c, w, MEASURE_AUTO_HEIGHT, inputs, runs, run_texts, grids, children, boxes, failed);
            // (…except a table's, whose cells' percentages are of the rows it came to by itself)
            let read_indefinite = INDEF_PCT_H_READS.with(|n| n.get()) != reads && k.display != DISPLAY_TABLE;
            let captions = if k.display == DISPLAY_TABLE { table_captions(c, inputs, children).map(|cap| caption_height(cap, inputs, boxes)).sum() } else { 0.0 };
            measured[p] = Some(Measure { w, h: boxes[c].h, stale: boxes[c].clamped_h || read_indefinite, stands, captions });
        }
        measured[p].map(|m| m.h)
    };
    // The min-content and max-content INLINE sizes of an item whose lines run down the column, whatever its height and bounds —
    // or the ones its ratio makes of the width it is stretched to, which one of a multi-line column has only with its line.
    let inline_sizes = |p: usize, width: &Vec<f64>| -> Widths {
        let (c, n) = (kids[p], inputs[kids[p]].get());
        let across = if n.aspect > 0.0 && item(p).flex_stretch && !multiline { n.with_imposed_height(width[p]) } else { n };
        let mut held = Held::new(inputs);
        // (…a least size it declares its automatic minimum's end all the same: one a ratio makes is no wider for its content)
        let floored = is_auto(across.min_w);
        let asked = Input { min_w: if floored { f64::NAN } else { 0.0 }, ..across.undeclared(0) };
        held.hold(c, asked);
        let key = IwMemo::key(&asked).wrapping_add(10 + floored as u64);
        let (min, max) = remembered_widths(c, key, || intrinsic_widths_of(c, inputs, runs, run_texts, grids, children))?;
        Some((min + n.pct_edges_x(), max + n.pct_edges_x()))
    };
    // …and the keyword its flex basis takes of those, coded as `width_kw` and 0 for `content`.
    let basis_keyword = |p: usize| match inputs[kids[p]].get() {
        n if n.flex_basis_kw != 0 => n.flex_basis_kw - 1,
        n if n.flex_basis_frac.is_nan() => n.width_kw,
        _ => 0,
    };
    // …and the width of one that is as wide as its lines come to, at the main size `h` (§9.4 step 7) — None for any other.
    let width_at = |p: usize, h: f64| -> Option<Option<f64>> {
        let (c, k) = (kids[p], item(p));
        if !inputs[c].get().orthogonal || k.replaced || !is_auto(k.width) || (k.flex_stretch && !multiline) {
            return Some(None);
        }
        let room = (content_w - Input::m(k.ml) - Input::m(k.mr)).max(0.0);
        let mut held = Held::new(inputs);
        let at = inputs[c].get().with_outer_height(h);
        held.hold(c, at);
        let mut w = shrink_to_fit_width(c, room, inputs, runs, run_texts, grids, children)?;
        // (…no narrower than its lines where a ratio makes it of that size: the automatic minimum, CSS Sizing 4 §4.3)
        if at.aspect > 0.0 && !at.scroll_container() && is_auto(k.min_w) {
            held.hold(c, Input { aspect: 0.0, ..at });
            w = w.max(shrink_to_fit_width(c, room, inputs, runs, run_texts, grids, children)?);
        }
        Some(Some(used_width(&k, w)))
    };
    let mut base = vec![0.0f64; cnt];
    let mut base_measured = vec![false; cnt];
    for &p in flow {
        let k = item(p);
        let extra = if k.border_box { 0.0 } else { k.sized_edges_y() };
        let own = inputs[kids[p]].get();
        let basis = k.flex_basis_at(if own.orthogonal && !k.replaced && is_auto(percentage_h) { own.orthogonal_room(own.orth_room) } else { percentage_h });
        // (…an item whose lines run down the column has room there, whatever the column has: Chrome and Firefox)
        // (…a percentage of an indefinite size is `content`, not `auto`, whatever height the item declares, §7.2.3 — and
        // `auto` in an inline size, which is of its content only to become definite)
        // (…no less than its edges, whatever `box-sizing` counts in it)
        base[p] = if k.flex_basis_kw == 0 && !is_auto(basis) {
            (basis + extra).max(k.least_height())
        } else if !is_auto(decl_h[p]) && k.flex_basis_kw == 0 && k.flex_basis_frac.is_nan() && !(k.replaced && is_auto(k.height) && k.height_bounded()) {
            // (…its min and max set aside)
            if is_auto(k.height) { decl_h[p] } else { k.border_height(k.height).max(k.least_height()) }
        } else if inputs[kids[p]].get().orthogonal && !k.replaced && basis_keyword(p) != 3 {
            // (…§9.2 step 3 E: "treating a value of content as max-content", whatever room the column has)
            let (min, max) = inline_sizes(p, &width)?;
            if basis_keyword(p) == 1 { min } else { max }
        } else if k.replaced || k.aspect > 0.0 {
            own_height(p, if k.replaced { k.without_height_bounds() } else { k }, &width)?
        } else {
            base_measured[p] = true;
            measure_of(p, &width, &mut measured, boxes)?
        };
    }
    // The height an item declares, as its automatic minimum is no more than that — but that of a ratio's `min-height:
    // min-content`, whose height is the one the ratio makes (Chrome and the text; Firefox caps it where the height is a length).
    // (…nor that of a table, no shorter than its rows whatever it declares)
    let table = |p: usize| item(p).display == DISPLAY_TABLE && !inputs[kids[p]].get().orthogonal;
    let caps_min = |p: usize| if table(p) || matches!(item(p).height_bound_kw[0], 1..=3) { f64::NAN } else { decl_h[p] };
    let has_floor = |p: usize| table(p) || item(p).has_automatic_min_h();
    // The automatic minimum: the item's min-content height (zero when it scrolls down), memoised in `auto_min`.
    let mut auto_min: Vec<Option<f64>> = vec![None; cnt];
    let auto_min_of = |p: usize, width: &Vec<f64>, measured: &mut Vec<Option<Measure>>, auto_min: &mut Vec<Option<f64>>, boxes: &mut [Box]| -> Option<f64> {
        if auto_min[p].is_none() {
            let k = item(p);
            auto_min[p] = Some(if k.scrolls_y {
                0.0
            } else if k.compressible[1] && k.form_control {
                // (…a control's is that of its percentage against zero alone, as along a row)
                compressed_height(&k, 0.0) + k.edges_y()
            } else {
                let m = if inputs[kids[p]].get().orthogonal && !k.replaced {
                    inline_sizes(p, width)?.0
                } else if !k.replaced {
                    // (…within what its ratio makes of its `min-width` and `max-width`, §4.5)
                    let own = k.with_imposed_height(MEASURE_AUTO_HEIGHT);
                    let (least, most) = own.width_bounds();
                    let height_of = |w: f64| if w >= 0.0 { own.ratio_height(w).unwrap_or(f64::NAN) } else { f64::NAN };
                    clamp_min_max(measure_of(p, width, measured, boxes)?, height_of(least), height_of(most))
                } else if k.flex_stretch {
                    // (…at the container's width where it is to be stretched to its line's, whatever that comes to)
                    replaced_height(&k.with_imposed_height(MEASURE_AUTO_HEIGHT), width[p])
                } else {
                    own_height(p, k, width)?
                };
                // (…of a declared height, a compressible one's percentage against zero)
                let declared = if k.compressible[1] && !is_auto(decl_h[p]) { compressed_height(&k, decl_h[p] - k.edges_y()) + k.edges_y() } else { caps_min(p) };
                if is_auto(declared) { m } else { declared.min(m) }
            });
        }
        auto_min[p]
    };
    // The floor is asked wherever the clamp can bind AT THE BASE already — it is measured when nothing is known
    // or the size is below what is known, that being the measure (an item whose base was measured already holds
    // it) or the declared height: an auto-height item with a basis has no other minimum, and a basis BELOW a
    // declared height binds on any line. Only a declared-height item at or above its declaration is measured
    // lazily, where a line SHRINKS it, so a column of fixed-height rows costs one layout per item.
    for &p in flow {
        // (…and by a bound that is its content's height, whatever its base is)
        let k = item(p);
        if [k.min_h, k.max_h].into_iter().enumerate().any(|(side, v)| is_auto(v) && k.content_height_bound(side)) {
            measure_of(p, &width, &mut measured, boxes)?;
        }
        if has_floor(p) {
            let known = if base_measured[p] { measured[p].map(|m| m.h) } else { Some(caps_min(p)).filter(|&h| !is_auto(h)) };
            if known.map_or(true, |kn| base[p] < kn) {
                auto_min_of(p, &width, &mut measured, &mut auto_min, boxes)?;
            }
        }
    }
    let clamp_with = |floors: &Vec<Option<f64>>, measured: &Vec<Option<Measure>>, p: usize, size: f64| -> f64 {
        let k = item(p);
        let mut out = size;
        let mut rows = 0.0;
        if has_floor(p) {
            let known = if base_measured[p] { measured[p].map(|m| m.h) } else { Some(caps_min(p)).filter(|&h| !is_auto(h)) };
            if known.map_or(true, |kn| size < kn) {
                out = out.max(floors[p].unwrap_or(0.0));
            }
            if table(p) {
                rows = known.or(floors[p]).unwrap_or(0.0);
            }
        }
        // (…a content keyword's the height it was measured at, but the one its lines' lengths have made of it already; and a
        // table's `min-height` its grid's alone, its captions beside it: Firefox, and what the table is laid out at)
        let extra = if k.border_box { 0.0 } else { k.sized_edges_y() };
        let bound = |side: usize, v: f64, beside: f64| match measured[p] {
            Some(m) if is_auto(v) && k.content_height_bound(side) => m.h,
            _ => v + extra + beside,
        };
        let least = bound(0, k.min_h, measured[p].map_or(0.0, |m| m.captions.max(0.0)));
        let most = bound(1, k.max_h, 0.0);
        if most >= 0.0 {
            out = out.min(most);
        }
        if least >= 0.0 {
            out = out.max(least);
        }
        // (…and a table no shorter than its rows, whatever its `max-height`)
        out.max(k.least_height()).max(rows)
    };
    // A base-measured item's hypothetical size is at least its base, a declared one's is its declaration:
    // no unmeasured floor is consulted by the line breaker.
    let hypothetical = |p: usize| {
        let k = item(p);
        clamp_with(&auto_min, &measured, p, base[p]) + Input::m(k.mt) + Input::m(k.mb)
    };
    let main = if height_definite && floored {
        let tallest = flow.iter().map(|&p| hypothetical(p)).fold(size, f64::max);
        if is_auto(cap) { tallest } else { tallest.min(cap) }
    } else {
        size
    };
    let capacity = if height_definite { size } else { cap };
    // §9.3 down the block axis: lines broken on the hypothetical outer heights against the capacity — of a height an aspect
    // ratio gave, that one, whatever an item taller than it makes of the container (Chrome and Firefox).
    *lines = breaking.lines(flow, |p| units(hypothetical(p)), gap, capacity);
    // …and the main size of a container of several, where it has no definite one: the longest of them between its
    // `min-height` and its `max-height`, which each flexes to (§9.2 step 4; Chrome and Firefox).
    let main = if !height_definite && lines.len() > 1 {
        let longest = lines.iter().map(|line| line.iter().map(|&p| hypothetical(p)).sum::<f64>() + gap * (line.len() - 1) as f64).fold(0.0, f64::max);
        Some(clamp_min_max(longest, floor, cap))
    } else {
        height_definite.then_some(main)
    };
    // The main sizes of a line's items (§9.7).
    let main_sizes = |line: &[usize], width: &Vec<f64>, measured: &mut Vec<Option<Measure>>, auto_min: &mut Vec<Option<f64>>, boxes: &mut [Box]| -> Option<Vec<f64>> {
        let k_n = line.len();
        let mut taken = gap * k_n.saturating_sub(1) as f64;
        for &p in line {
            let k = item(p);
            taken += Input::m(k.mt) + Input::m(k.mb);
        }
        let bases: Vec<f64> = line.iter().map(|&p| base[p]).collect();
        let inner: Vec<f64> = line.iter().map(|&p| (base[p] - item(p).edges_y()).max(0.0)).collect();
        let grow_f: Vec<f64> = line.iter().map(|&p| item(p).flex_grow).collect();
        let shrink_f: Vec<f64> = line.iter().map(|&p| item(p).flex_shrink).collect();
        let available = main.map(|main| (main - taken).max(0.0));
        // A line that SHRINKS (its hypothetical sizes exceed the room — the definite height, or the cap the
        // items overrun) may take an item below its declaration, where its floor binds: measure those now.
        let wanted: f64 = line.iter().map(|&p| clamp_with(auto_min, measured, p, base[p])).sum();
        let shrinks = available.map_or(false, |a| wanted > a) || (!height_definite && !is_auto(cap) && taken + wanted > cap);
        let mut floors = auto_min.clone();
        if shrinks {
            for &p in line {
                if has_floor(p) && floors[p].is_none() {
                    floors[p] = Some(auto_min_of(p, width, measured, auto_min, boxes)?);
                }
            }
        }
        let line_clamp = |j: usize, size: f64| clamp_with(&floors, measured, line[j], size);
        let mut heights = resolve_flexible_lengths(&bases, &inner, &grow_f, &shrink_f, available, &line_clamp);
        let mut used = taken + heights.iter().sum::<f64>();
        if !is_auto(floor) && used < floor {
            heights = resolve_flexible_lengths(&bases, &inner, &grow_f, &shrink_f, Some((floor - taken).max(0.0)), &line_clamp);
            used = taken + heights.iter().sum::<f64>();
        }
        if !height_definite && !is_auto(cap) && used > cap {
            heights = resolve_flexible_lengths(&bases, &inner, &grow_f, &shrink_f, Some((cap - taken).max(0.0)), &line_clamp);
        }
        Some(heights)
    };
    // An item neither stretched nor of a width of its own is as wide as its ratio makes of the height it flexed to (Chrome and
    // Firefox: a `flex: 1; align-self: start` 20x10 canvas is 120 wide in a 60px column) — and as it is of itself at the
    // height that makes, or a table at the one its caption and rows do, where that is no size it has of its own (`sized`) and
    // no more than its `max-height` (Chrome: past that it has the width of it) — that width, and whether the height makes it.
    let of_ratio = |p: usize| {
        let k = item(p);
        is_auto(k.width) && (k.aspect > 0.0 || (k.replaced && k.ratio))
    };
    // Whether an item has a main size of its own: a height it declares — a length only where its flex basis is `auto` — or a
    // flex basis past 0 (Firefox; Chrome has a table of any the width of its ratio).
    let sized = |p: usize| {
        let k = item(p);
        let basis = k.flex_basis_at(percentage_h);
        let basis_auto = k.flex_basis_kw == 0 && k.flex_basis_frac.is_nan() && is_auto(basis);
        k.height_kw != 0 || k.pct_h_decl || (basis_auto && !is_auto(k.height)) || (k.flex_basis_kw == 0 && basis > 0.0)
    };
    let reshaped = |p: usize, h: f64, width: &Vec<f64>, measured: &[Option<Measure>]| -> Option<Option<(f64, bool)>> {
        let (c, k) = (kids[p], item(p));
        if !of_ratio(p) || h == decl_h[p] {
            return Some(None);
        }
        let table = measured[p].filter(|_| k.display == DISPLAY_TABLE);
        let as_is = table.is_some_and(|m| m.h == h && !(h > k.border_height(k.max_h)) && !sized(p));
        // (…a table's captions beside the grid the ratio is of, and beside that of its `min-height` — but in the height of one
        // that declares a percentage: Chrome and Firefox)
        let captions = table.filter(|_| !k.pct_h_decl).map_or(0.0, |m| m.captions.max(0.0));
        if as_is || own_height(p, k, width)? + captions == h {
            return Some(Some((ratio_floor(c, own_width(p, k, width)?, inputs, runs, run_texts, grids, children), false)));
        }
        let beside = if h == k.border_height(k.min_h) + captions { captions } else { 0.0 };
        let mut held = Held::new(inputs);
        held.hold(c, inputs[c].get().with_outer_height(h - beside));
        // (…a keyword bound being of the widths that height gives it)
        resolve_keyword_bounds(c, content_w, inputs, runs, run_texts, grids, children, failed);
        Some(Some((ratio_floor(c, used_width(&inputs[c].get(), width[p]), inputs, runs, run_texts, grids, children), true)))
    };
    // §9.6 across it: each line as wide as its widest item (its NATURAL cross, handed back in `line_crosses` for
    // the placement to stack by `align-content`), the lines grown by `align-content`; a stretched item is then
    // widened to its grown line, clamped by its min/max-width (`restretched`).
    let mut restretched = vec![false; cnt];
    if multiline {
        // (…a vertical item's width being of the main size it comes to, and that of one of a ratio)
        for line in lines.iter().filter(|line| line.iter().any(|&p| inputs[kids[p]].get().orthogonal || of_ratio(p))) {
            let heights = main_sizes(line, &width, &mut measured, &mut auto_min, boxes)?;
            for (&p, h) in line.iter().zip(heights) {
                if let Some(w) = width_at(p, h)?.or(reshaped(p, h, &width, &measured)?.map(|(w, _)| w)) {
                    width[p] = w;
                }
            }
        }
        let nl = lines.len();
        let crosses: Vec<f64> = lines.iter().map(|line| line.iter().map(|&p| {
            let k = item(p);
            width[p] + Input::m(k.ml) + Input::m(k.mr)
        }).fold(0.0, f64::max)).collect();
        let stacked: f64 = crosses.iter().sum::<f64>() + cross_gap * nl.saturating_sub(1) as f64;
        // …only the GROW, which is how much each line gains and so is the same whichever way they stack.
        let (_, _, grow) = align_content(align_content_code, content_w - stacked, nl, false, false);
        *line_crosses = crosses.clone();
        for (li, line) in lines.iter().enumerate() {
            let line_cross = crosses[li] + grow;
            for &p in line {
                let k = item(p);
                if k.flex_stretch {
                    let room = (line_cross - Input::m(k.ml) - Input::m(k.mr)).max(0.0);
                    let w = stretched_width(&k, room);
                    if w != width[p] {
                        width[p] = w;
                        restretched[p] = true;
                    }
                }
            }
        }
    }
    // The items' boxes, per line.
    let mut out = vec![(0.0f64, 0.0f64, None); cnt];
    for line in lines.iter() {
        let heights = main_sizes(line, &width, &mut measured, &mut auto_min, boxes)?;
        for (j, &p) in line.iter().enumerate() {
            let h = heights[j];
            let (c, k) = (kids[p], item(p));
            let own_line = if restretched[p] { None } else { width_at(p, h)? };
            let shape = if own_line.is_some() || multiline || k.flex_stretch { None } else { reshaped(p, h, &width, &measured)? };
            if let Some(w) = own_line.or(shape.map(|(w, _)| w)) {
                width[p] = w;
            }
            // An item that ended up at EXACTLY the height its own measure produced keeps that auto-height layout,
            // definite column or not — unless that measure is no answer to a definite question (its own min/max-height
            // CLAMPED it, or a percentage height in it read the indefinite basis as nothing), in a definite column: the
            // height is imposed there and the content is laid out again against the height it came to — a `height: 50%`
            // inside a `min-height: 60%` item resolves against the 90 it was floored to (Chrome 45), and a `height: 40%`
            // image in a flexed item against its flexed height. (A DECLARED height imposes itself only where the base came
            // from it: a `flex-basis: content` / keyword item's base is its content's, the declaration set aside, and one
            // that comes to exactly that is laid out at auto like any measured item — Chrome: a `height: 50%` child of a
            // `flex: 1 1 content; height: 200px` item that flexed to its 50px content is 0 tall, not 25.)
            // (…and an INLINE size is definite always: the main size of an item whose inline axis runs along it, an orthogonal
            // flow root, csswg-drafts #1679; and so is the main size of an item of a definite `flex-basis`, §9.8)
            let definite = !percentage_h.is_nan() || inputs[c].get().orthogonal || (k.flex_basis_kw == 0 && !is_auto(k.flex_basis_at(percentage_h)));
            let imposed = restretched[p] || shape.is_some_and(|(_, reshaped)| reshaped) || (!is_auto(decl_h[p]) && !base_measured[p]) ||
                          measured[p].map_or(true, |m| m.w != width[p] || m.h != h || (definite && m.stale));
            // (…a table never `AsTall`: that holds the box between bounds, and the bounds of a table are its grid's, its
            // caption not in them)
            let relaid = if !imposed {
                (!measured[p].is_some_and(|m| m.stands)).then_some(Relaid::AtAuto)
            } else if !base_measured[p] && h == base[p] && !(k.display == DISPLAY_TABLE && h > k.border_height(k.max_h)) {
                // (…a height it declares is none for a `stretch` in it where the column has none: Chrome's and Firefox's)
                Some(Relaid::AtBase { h, own: !definite })
            } else if base_measured[p] && !definite && k.display != DISPLAY_TABLE {
                Some(Relaid::AsTall(h))
            } else {
                Some(Relaid::Flexed { h, own: !k.stretch_sizes[4] && measured[p].is_some_and(|m| m.h == h) })
            };
            out[p] = (width[p], h, relaid);
        }
    }
    Some(out)
}

// Records written for a QUESTION — a width, asked as if a height were settled — and put back as they were once it is
// answered: what a record holds outside one is its last layout's.
struct Held<'a> {
    inputs: &'a [Cell<Input>],
    held: Vec<(usize, Input)>,
}
impl<'a> Held<'a> {
    fn new(inputs: &'a [Cell<Input>]) -> Self {
        Held { inputs, held: Vec::new() }
    }
    fn hold(&mut self, c: usize, record: Input) {
        self.held.push((c, self.inputs[c].replace(record)));
    }
    // The cross size of a flex ROW's stretched items while their widths are asked, which may be that height's through a ratio
    // — theirs, or one of something in them: in a single line of a definite cross size it is definite, the line's (§9.8) —
    // Chrome and Firefox make a 100x50 canvas 160 wide in an 80px-tall row, and the row that wide where its own width is its
    // content's.
    fn cross(n: &Input, items: &[usize], inputs: &'a [Cell<Input>]) -> Self {
        let mut held = Held::new(inputs);
        if let Some(cross) = n.definite_content_h().filter(|_| n.flex_main_is_x && !n.flex_wrap) {
            for &c in items {
                let k = inputs[c].get();
                if k.out_of_flow == 0 && k.flex_stretch {
                    held.hold(c, k.with_outer_height((cross - Input::m(k.mt) - Input::m(k.mb)).max(0.0)));
                }
            }
        }
        held
    }
}
impl Drop for Held<'_> {
    fn drop(&mut self) {
        for (c, k) in self.held.drain(..).rev() {
            self.inputs[c].set(k);
        }
    }
}

fn measure_flex(
    i: usize,
    w: f64,
    imposed_h: f64,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
) -> MInfo {
    let sized = inputs[i].get().with_imposed_height(imposed_h).with_ratio_height(w);
    let n = sized.with_contained_height();
    // (…the height size containment gives is one its lines are laid out in, and no definite one: a percentage, a ratio and a
    // flexed item's contents read `own`)
    let own = sized;
    let content_w = n.content_w(w);
    let content_left_rel = n.bl + n.pl;
    let content_top_rel = n.bt + n.pt;
    let edges_y = n.edges_y();
    let main_is_x = n.flex_main_is_x; // row: main = X/width; column: main = Y/height
    // The gaps' percentage parts resolve here: the MAIN gap against a row's content width or a column's main size
    // (nothing where that is indefinite), the CROSS gap against a row's definite content height or a column's width.
    let main_basis = if main_is_x { content_w } else { own.percentage_h() };
    let cross_basis = if main_is_x { own.definite_content_h().unwrap_or(0.0) } else { content_w };
    let [gap, cross_gap] = n.flex_gaps(if is_auto(main_basis) { 0.0 } else { main_basis }, cross_basis);
    // (…a percentage of its height that finds none is one read, as a child's is, and so is the width a ratio makes of an
    // item stretched to its one line: the box is laid out again where it is given the height it came to)
    let finds_none = own.percentage_h().is_nan() && if !main_is_x {
        n.flex_main_gap_frac != 0.0 || n.flex_main_gap_math != NO_MATH || children[i].iter().any(|&c| !inputs[c].get().flex_basis_frac.is_nan())
    } else if n.flex_wrap {
        n.flex_cross_gap_frac != 0.0 || n.flex_cross_gap_math != NO_MATH
    } else {
        children[i].iter().any(|&c| inputs[c].get().takes_width_of_cross())
    };
    if finds_none {
        INDEF_PCT_H_READS.with(|n| n.set(n.get() + 1));
    }
    let cnt = children[i].len();
    // An item stretched to the one line of a row whose height is known before its items are: a definite one, or one as tall
    // as its ratio makes it, which only an item that is not stretched makes taller (see `line_cross`). Its height is the
    // line's whatever it comes to by itself, so it is laid out at that alone (§9.4 step 11) — unless its `min-height` is a
    // keyword, its content's height, which makes the row taller (Chrome: 80 for a `min-height: min-content` item of 80 in a
    // 100px row of `aspect-ratio: 2`).
    let definite_row = main_is_x && !(is_auto(n.height) || n.item_auto_height || n.height_is_floor);
    let stretched_to_line = |k: &Input| main_is_x && !n.flex_wrap && k.flex_stretch && !k.content_height_bound(0) && (n.height_is_floor || definite_row);

    let kids: Vec<usize> = children[i].clone();
    // In-flow item positions (into `kids`). OUT-OF-FLOW children (abspos/fixed, §4.1) are removed from flex
    // sizing and line breaking, and placed separately.
    let flow: Vec<usize> = (0..cnt).filter(|&p| inputs[kids[p]].get().out_of_flow == 0).collect();
    // Each in-flow item's main size is resolved here (`flex_row_sizes` / `flex_column_sizes` — base, clamps, line
    // breaking on the hypothetical sizes, grow/shrink), and its subtree laid out at it; record order == flex order
    // (the walk sorts the items by `order`), each item in a fresh float context. Its out-of-flow children are sized
    // and placed by `place_out_of_flow`.
    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut col_line_crosses: Vec<f64> = Vec::new(); // a multi-line column's NATURAL line crosses
    // Which row items' measures read a percentage height against the indefinite basis (`INDEF_PCT_H_READS`): a stretched
    // one's height is DEFINITE (§9.8), so it is laid out again at it even where it comes to the height it measured.
    let mut read_indefinite = vec![false; cnt];
    // …and the width each whose contents do not stand as it was measured is still to be laid out at.
    let mut owed: Vec<Option<f64>> = vec![None; cnt];
    // …and the main size of each item laid out at another, which the items after it are placed by: a fieldset in a column, as
    // tall as its legend at least, and a table whose collapsed rows or columns are taken out of it (Chrome and Firefox).
    let mut flexed: Vec<Option<f64>> = vec![None; cnt];
    let placed_main = |p: usize, main: f64, boxes: &[Box]| {
        let b = &boxes[kids[p]];
        let (axis, laid) = if main_is_x { (0, b.w) } else { (1, b.h) };
        Some(main.max(b.placed_size()[axis])).filter(|&main| main > laid && inputs[kids[p]].get().display == DISPLAY_TABLE)
    };
    if !main_is_x {
        let sizes = match flex_column_sizes(&kids, &flow, &mut lines, &mut col_line_crosses, content_w, ColumnMain::of(&n), main_basis, gap, cross_gap, Breaking::of(&n), n.flex_align_content, inputs, runs, run_texts, grids, children, boxes, failed) {
            Some(sz) => sz,
            None => {
                failed.set(true);
                return MInfo::apart(CMargin::new(), CMargin::new());
            }
        };
        for &p in &flow {
            let (w_p, main_p, h_p) = sizes[p];
            let lay = |h: f64, boxes: &mut [Box]| {
                measure(kids[p], w_p, h, inputs, runs, run_texts, grids, children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0);
            };
            // An item whose measure already produced its height keeps that layout; the rest are laid out at
            // their resolved height, definite.
            match h_p {
                None => {}
                Some(Relaid::Flexed { h, own }) => measure_stretched(kids[p], w_p, h, own, inputs, runs, run_texts, grids, children, boxes, failed),
                Some(Relaid::AtAuto) => lay(MEASURE_AUTO_HEIGHT, boxes),
                Some(Relaid::AtBase { h, own }) => {
                    let mut held = Held::new(inputs);
                    held.hold(kids[p], Input { height_is_own: own || n.height_is_own, ..inputs[kids[p]].get() });
                    lay(h, boxes);
                }
                Some(Relaid::AsTall(h)) => {
                    let k = inputs[kids[p]].get();
                    let h = k.declared_height(h);
                    let mut held = Held::new(inputs);
                    held.hold(kids[p], k.with_height_bounds(h, h));
                    lay(MEASURE_AUTO_HEIGHT, boxes);
                }
            }
            // (…itself no shorter than the padding and the border it declares)
            let main_p = main_p.max(inputs[kids[p]].get().outer().sized_edges_y());
            let b = &boxes[kids[p]];
            flexed[p] = if main_p < b.h && b.legend_spill != 0.0 { Some(main_p) } else { placed_main(p, main_p, boxes) };
        }
    } else {
        // (…held for the sizing alone, the line each is then in stretching it)
        let held = Held::cross(&own, &kids, inputs);
        let widths = flex_row_sizes(&kids, &flow, &mut lines, content_w, gap, Breaking::of(&n), inputs, runs, run_texts, grids, children);
        drop(held);
        let widths = match widths {
            Some(ws) => ws,
            None => {
                failed.set(true);
                return MInfo::apart(CMargin::new(), CMargin::new());
            }
        };
        for &p in &flow {
            // (…but one the line will stretch whatever it comes to, laid out once at that height, below)
            if stretched_to_line(&inputs[kids[p]].get()) {
                boxes[kids[p]].w = widths[p];
                boxes[kids[p]].h = f64::NAN;
                continue;
            }
            let reads = INDEF_PCT_H_READS.with(|n| n.get());
            let (_, stands) = measure_box(kids[p], widths[p], f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed);
            owed[p] = (!stands).then_some(widths[p]);
            flexed[p] = placed_main(p, widths[p], boxes);
            read_indefinite[p] = INDEF_PCT_H_READS.with(|n| n.get()) != reads;
        }
    }

    // Per-item OUTER extents (size + the two margins) along the main and cross axes, plus the leading
    // main/cross margin, parallel to `children[i]` (so the line logic never re-borrows `boxes`). These are the
    // sizes the items were just laid out at: a column's items already widened to their grown lines, a row's
    // stretched below, once its lines have a cross size.
    let main_reverse = n.flex_main_reverse;
    let (mut mo, mut co, mut ml_lead, mut cl_lead) = (Vec::with_capacity(cnt), Vec::with_capacity(cnt), Vec::with_capacity(cnt), Vec::with_capacity(cnt));
    for (p, &c) in kids.iter().enumerate() {
        let cn = inputs[c].get();
        // The LEADING main margin is the one on the main-START side, which a reversed axis puts on the far
        // physical side (a row-reverse item's leading margin is its right margin). The cross is forward here,
        // so the leading cross margin is the ordinary near-side one.
        if main_is_x {
            mo.push(flexed[p].unwrap_or(boxes[c].w) + Input::m(cn.ml) + Input::m(cn.mr));
            co.push(boxes[c].placed_size()[1] + Input::m(cn.mt) + Input::m(cn.mb));
            ml_lead.push(Input::m(if main_reverse { cn.mr } else { cn.ml }));
            cl_lead.push(Input::m(cn.mt));
        } else {
            mo.push(flexed[p].unwrap_or(boxes[c].h) + Input::m(cn.mt) + Input::m(cn.mb));
            co.push(boxes[c].placed_size()[0] + Input::m(cn.ml) + Input::m(cn.mr));
            ml_lead.push(Input::m(if main_reverse { cn.mb } else { cn.mt }));
            cl_lead.push(Input::m(cn.ml));
        }
    }

    // min/max-height (content-box in CSS unless border-box) as a border-box figure, for the clamps below.

    // The container's MAIN content extent (the wrap capacity + the per-line justify basis): a row's is its
    // content width; a column's is its declared content height (clamped by min/max-height), or (auto) the
    // extent its items are justified within.
    let line_main = |line: &[usize]| line.iter().map(|&p| mo[p]).sum::<f64>() + gap * line.len().saturating_sub(1) as f64;
    // An AUTO-height column's main extent for a run of items `used` tall: a max-height CAPACITY the content overruns
    // (the items overflow it), else the content floored by min-height. A wrapping column broken against a max-height is as
    // tall as its TALLEST line, and every line justifies within that.
    let col_floor = if is_auto(n.min_h) { 0.0 } else { (n.border_height(n.min_h) - edges_y).max(0.0) };
    let col_cap = if is_auto(n.max_h) { f64::INFINITY } else { (n.border_height(n.max_h) - edges_y).max(0.0).max(col_floor) }; // (min wins, §10.7)
    let col_extent = |used: f64| if used > col_cap { col_cap } else { used.max(col_floor) };
    // …the items being sized, their grow and shrink resolved.
    let longest_line = if main_is_x { 0.0 } else { lines.iter().map(|line| line_main(line)).fold(0.0f64, f64::max) };
    let content_main = if main_is_x {
        content_w
    } else {
        // (…a min-height the items underflow IS a main size for justify to distribute — `min-h-screen` on a page shell)
        n.definite_content_h().unwrap_or_else(|| col_extent(longest_line))
    };

    let nlines = lines.len();
    // A line's natural cross size is the deepest of its PLAIN items' outers and its first-baseline GROUP's
    // extent. Baseline-aligned items (flex_cross_align == CROSS_BASELINE) share a baseline, so the group is
    // ONE thing: its extent is max(ascent) + max(outer - ascent) over its members, not the items taken singly
    // (a 32px word 29 above its baseline beside a text-less 60px box, whose baseline is its own bottom edge,
    // makes a 68px line, where max(37, 60) alone says 60). near_asc is the shared baseline the group
    // hangs from, reused at placement.
    // There are up to two baseline GROUPS on a line: `baseline` items share a FIRST baseline anchored at the side their
    // blocks start from, `last baseline` items a LAST baseline anchored at the side they end at (measured in an 80px
    // line: a 37px item sits at 0 for `baseline`, at 43 for `last baseline`) — one group at the line's near side, one at
    // its far one (`far_group`), the sides `wrap-reverse` turns round (CSS Align 3 §9.2; Chrome and Firefox). Each group's extent is
    // max(ascent) + max(outer - ascent) over its members; the line's natural cross is the deepest of the plain
    // outers and the two group extents. near_asc / far_asc + far_extent feed placement.
    let mut line_cross = vec![0.0f64; nlines];
    let mut near_asc = vec![0.0f64; nlines];
    let mut far_asc = vec![0.0f64; nlines];
    let mut far_extent = vec![0.0f64; nlines];
    // Each item's baseline ASCENT within its margin box: its own first (or, for a `last baseline` item, last) baseline
    // (`own_baseline`), the bottom of its border box where it has none to give, plus its top margin.
    // …asked only where a member actually hangs from a baseline, which almost no page does: the scan below
    // reads two `Box` fields per item and allocates a vector per container, on a path every flex container
    // takes (rule 3: gate the work on a constant-time question first). One pass over the aligns answers it.
    let any_baseline = kids
        .iter()
        .any(|&c| matches!(inputs[c].get().flex_cross_align, CROSS_BASELINE | CROSS_BASELINE_LAST));
    let cross_axis = usize::from(main_is_x);
    let bl_asc: Vec<f64> = if !any_baseline { Vec::new() } else { (0..cnt).map(|p| {
        let c = kids[p];
        let k = inputs[c].get();
        // (…of those alone: one that stretches may be laid out only once its line has a height, `owed`, and has none yet)
        if !matches!(k.flex_cross_align, CROSS_BASELINE | CROSS_BASELINE_LAST) {
            return 0.0;
        }
        item_baseline(&n, &k, &boxes[c], cross_axis, k.flex_cross_align == CROSS_BASELINE_LAST) + Input::m(if main_is_x { k.mt } else { k.ml })
    }).collect() };
    // …so the table is EMPTY when no item hangs from a baseline, and the readers say so themselves rather than
    // leaning on that (an index would panic if the two ever disagreed): every arm that uses an ascent is an
    // arm a baseline align reached, where the table is filled.
    let asc_of = |p: usize| bl_asc.get(p).copied().unwrap_or(0.0);
    let far_group = |p: usize| {
        let k = inputs[kids[p]].get();
        let last = k.flex_cross_align == CROSS_BASELINE_LAST;
        (crate::writing_modes::blocks_from_far(k.baseline_mode(&n, cross_axis), n.wm) != last) != n.flex_cross_flip
    };
    for (li, line) in lines.iter().enumerate() {
        // (…what a group's items hold above and below its baseline, which may be past the top or the bottom of them all)
        let mut plain = 0.0f64;
        let [mut fa, mut fb, mut la, mut lb] = [f64::NEG_INFINITY; 4];
        for &p in line {
            let asc = asc_of(p);
            match inputs[kids[p]].get().flex_cross_align {
                CROSS_BASELINE | CROSS_BASELINE_LAST if far_group(p) => { la = la.max(asc); lb = lb.max(co[p] - asc); }
                CROSS_BASELINE | CROSS_BASELINE_LAST => { fa = fa.max(asc); fb = fb.max(co[p] - asc); }
                // (…one stretched to the one line of a row as tall as its ratio makes it is as tall as that, and only another
                // item's height makes the row grow: Chrome's and Firefox's 10px wide `aspect-ratio: 1` row of a 22px line is
                // 10 tall)
                _ if n.height_is_floor && stretched_to_line(&inputs[kids[p]].get()) => {
                    let k = inputs[kids[p]].get();
                    let least = k.with_imposed_height(0.0).definite_content_h().unwrap_or(0.0) + k.edges_y();
                    plain = plain.max(least + Input::m(k.mt) + Input::m(k.mb));
                }
                _ => plain = plain.max(co[p]),
            }
        }
        // A multi-line COLUMN's line cross is its NATURAL one (the widest item before any stretch widened it to the
        // grown line) — `align-content` below grows it; the final item widths already fill the grown line, so
        // measuring from them would grow it twice.
        line_cross[li] = if !main_is_x && li < col_line_crosses.len() {
            col_line_crosses[li]
        } else {
            plain
        }
        .max(fa + fb)
        .max(la + lb);
        near_asc[li] = fa;
        far_asc[li] = la;
        far_extent[li] = la + lb;
    }

    // The container's CROSS content extent + its own box. The cross is a row's height (auto = the stacked
    // lines, else the declared content height) and a column's content width (always definite here).
    let lines_cross_sum: f64 = line_cross.iter().sum::<f64>() + cross_gap * nlines.saturating_sub(1) as f64;
    let mut clamped = false;
    let (box_w, box_h, container_cross, definite_cross) = if main_is_x {
        // A ROW's cross is its HEIGHT, clamped by min/max-height. A DECLARED height is clamped BEFORE layout, so the
        // items align in the clamped cross (definite). An AUTO one is the lines' content height CLAMPED by the
        // container's min/max cross size (§9.4 step 15), which the lines then align and stretch in: a `min-height:
        // 100px` row centres a 18px item at 41 and stretches one to 100, its `align-content` has the room left to place
        // its lines in, and a max-height CAP its taller content overflows (Chrome and Firefox). A row measured for its
        // content height (`item_auto_height`, `MEASURE_AUTO_HEIGHT`) takes this SAME auto path whatever it declares, and
        // so does a height its preferred aspect ratio gave it, a FLOOR the content grows past (`height_is_floor`). A
        // genuinely DEFINITE height (declared, or imposed by a stretch or an inset box) takes the else branch below.
        if !definite_row {
            let floor = if n.height_is_floor { n.border_height(n.height) } else { 0.0 };
            let flowed = (lines_cross_sum + edges_y).max(floor);
            let bh = clamp_min_max(flowed, n.border_height(n.min_h), n.border_height(n.max_h)).max(n.least_height());
            clamped = bh != flowed;
            (w, bh, (bh - edges_y).max(0.0), false)
        } else {
            // A declared height is never smaller than the box's own border+padding (the border-box floor).
            let bh = clamp_min_max(n.border_height(n.height), n.border_height(n.min_h), n.border_height(n.max_h)).max(n.least_height()).max(0.0);
            (w, bh, (bh - edges_y).max(0.0), true)
        }
    } else {
        let bh = if is_auto(n.height) || n.height_is_floor {
            // The box wraps what the items consumed OR the extent a min-height floored under them, then the
            // OUTER min/max-height clamp (a max-height the content overruns caps the box at it while the
            // items overflow).
            let flowed = (content_main.max(longest_line) + edges_y).max(if n.height_is_floor { n.border_height(n.height) } else { 0.0 });
            let bh = clamp_min_max(flowed, n.border_height(n.min_h), n.border_height(n.max_h)).max(n.least_height());
            clamped = bh != flowed;
            bh
        } else {
            clamp_min_max(n.border_height(n.height), n.border_height(n.min_h), n.border_height(n.max_h)).max(n.least_height()).max(0.0)
        };
        (w, bh, content_w, true) // a column's cross (width) is always definite
    };

    // Per-line cross SIZE and cross-START. A NOWRAP line takes the whole container cross (§9.6 — a definite
    // cross fills it, an auto one is the line's own); a WRAP container stacks its lines by align-content
    // (the stretch GROW is already in the item sizes, so only the lead/between positioning is applied).
    let cross_start_base = if main_is_x { content_top_rel } else { content_left_rel };
    // Does the cross axis run back from the far physical edge? An rtl COLUMN, a `*-rl` mode's ROW, and
    // anything under `wrap-reverse`. The item keywords arrive resolved onto the physical cross already, and
    // each line still runs cross-start to cross-end inside itself; what reverses here is the STACK.
    let cross_far = n.flex_cross_far;
    let mut line_lc = vec![0.0f64; nlines];
    let mut line_cs = vec![0.0f64; nlines];
    if !n.flex_wrap {
        // (…a single line's cross size is the container's inner cross size — an auto one's content clamped by its min/max
        // cross size, §9.4 step 15 — whatever its items come to: a `max-height: 20px` row centres a 30px item at -5)
        line_lc[0] = if main_is_x { container_cross } else if definite_cross { container_cross } else { line_cross[0].max(container_cross) };
        line_cs[0] = cross_start_base;
    } else {
        // free is measured from the FINAL line crosses: for align-content:stretch a line whose
        // items already fill it (align-items stretch on an auto cross size) contributes its grown cross, so
        // free is 0 there and no grow is double-applied; a line of explicit-size items contributes its
        // natural cross, so the leftover grows the lines to position the later ones (§9.6).
        let free = container_cross - lines_cross_sum;
        // `align_content` answers a lead already measured from the container's NEAR PHYSICAL edge, reversal
        // and all — the stretch case is not the same mirror as the others, so it is made there and not here.
        let (ac_lead, ac_between, ac_grow) = align_content(n.flex_align_content, free, nlines, cross_far, n.flex_cross_flip);
        // …and the lines themselves stack from the far edge: a `wrap-reverse` row's FIRST line is lowest, an
        // rtl column's rightmost, while `ac_grow` still hands each of them the same share. Walked by index
        // rather than through a reversed vector — this runs per wrapping flex container per pass (rule 3).
        let placed = |k: usize| if cross_far { nlines - 1 - k } else { k };
        let mut cross_at = cross_start_base + ac_lead;
        for k in 0..nlines {
            let li = placed(k);
            line_lc[li] = line_cross[li] + ac_grow;
            line_cs[li] = cross_at;
            cross_at += line_lc[li] + cross_gap + ac_between;
        }
        // Lines that STRETCH fill the cross size exactly, so the last one PLACED is closed against the
        // container's far edge rather than left where an equal share of the free space accumulated to.
        if ac_grow > 0.0 && nlines > 0 {
            let last = placed(nlines - 1);
            line_lc[last] = (cross_start_base + container_cross - line_cs[last]).max(0.0);
        }
    }

    // A row STRETCHES its stretching items to their line now that the lines have a cross size
    // (§9.4 step 11): the item is laid out again at the line's cross less its margins as an IMPOSED height
    // (its min/max-height still clamp), so its own contents see the taller box. The line's cross was measured
    // from the items' natural (hypothetical) heights, before the lines were stacked.
    // …and where the item's measure read a percentage height against the indefinite basis it is laid out again even at
    // the height it came to: the stretched size is definite (§9.8), and that percentage resolves against it (Chrome: a
    // `height: 10%` child of an item stretched to its own 22 is 2.19, overflowing it).
    if main_is_x {
        for (li, line) in lines.iter().enumerate() {
            for &p in line {
                let c = kids[p];
                let mut cn = inputs[c].get();
                // (…and one whose `stretch` height filled the container fills a line that is taller: Chrome and Firefox)
                if n.flex_wrap && definite_cross && line_lc[li] > container_cross && cn.stretch_sizes != [false; 6] {
                    let filled = cn.stretched_to(f64::NAN, line_lc[li]);
                    cn = if cn.orthogonal { Input { width: filled.width, ..cn } } else { cn.with_heights(filled) };
                    inputs[c].set(cn);
                    owed[p] = Some(flexed[p].unwrap_or(boxes[c].w));
                }
                let room = line_lc[li] - Input::m(cn.mt) - Input::m(cn.mb);
                let laid = boxes[c].placed_size()[1];
                if cn.flex_stretch && (laid != room || read_indefinite[p]) {
                    let w = flexed[p].unwrap_or(boxes[c].w);
                    // (…one laid out at its line's height alone in a row of its own height is of its own height too)
                    let own = if laid.is_nan() { n.height_is_own } else { cn.outer().height_at(room) == laid };
                    measure_stretched(c, w, room, own, inputs, runs, run_texts, grids, children, boxes, failed);
                    flexed[p] = placed_main(p, w, boxes);
                    co[p] = boxes[c].placed_size()[1] + Input::m(cn.mt) + Input::m(cn.mb);
                } else if let Some(w) = owed[p] {
                    measure(c, w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0);
                    co[p] = boxes[c].placed_size()[1] + Input::m(cn.mt) + Input::m(cn.mb);
                }
            }
        }
    }

    // Place each line's items: MAIN axis by justify-content within the main extent (per line), CROSS axis by
    // align-items/self within the line's cross size.
    let main_start = if main_is_x { content_left_rel } else { content_top_rel };
    for (li, line) in lines.iter().enumerate() {
        let lc = line_lc[li];
        let cs = line_cs[li];
        let free = content_main - line_main(line);
        // Auto main-axis margins take the line's free space (free/autos each) BEFORE justify-content, which
        // then yields — but only when there IS free space; with none they resolve to 0 and justify runs.
        let line_autos: usize = line.iter().map(|&p| (inputs[kids[p]].get().flex_item_auto & 1) as usize + ((inputs[kids[p]].get().flex_item_auto >> 1) & 1) as usize).sum();
        let each_auto = if line_autos > 0 && free > 0.0 { free / line_autos as f64 } else { 0.0 };
        let (m_lead, m_between) = if line_autos > 0 && free > 0.0 { (0.0, 0.0) } else { flex_distribution(n.flex_justify, free, line.len()) };
        let mut at = m_lead;
        for (k, &p) in line.iter().enumerate() {
            let c = kids[p];
            let auto = inputs[c].get().flex_item_auto;
            if k > 0 {
                at += gap + m_between;
            }
            if auto & 1 != 0 {
                at += each_auto; // auto main-start margin
            }
            at += ml_lead[p];
            let m_size = flexed[p].unwrap_or(if main_is_x { boxes[c].w } else { boxes[c].h });
            // `at` is the item's abstract border-box start (from main-start). A forward axis maps it
            // straight off the near edge; a reversed axis mirrors it within the main extent (main-start is
            // the far physical edge).
            let main_pos = if main_reverse { main_start + (content_main - at - m_size) } else { main_start + at };
            at += mo[p] - ml_lead[p]; // advance past the item's main size + its trailing margin
            if auto & 2 != 0 {
                at += each_auto; // auto main-end margin
            }
            // A CROSS-axis auto margin (§8.1) eats the line's leftover and WINS over align-self, which
            // then has no free space left to place the item with (bit2 = cross-start-side auto, bit3 =
            // cross-end-side). `auto_margin_split`: both auto centre, one auto pushes to the other edge, and
            // an over-constrained item (leftover <= 0) sits flush at the cross-start with a negative trail.
            let cross_margins = (auto & 0b1100 != 0).then(|| {
                let cross_box = boxes[c].placed_size()[usize::from(main_is_x)];
                let lead_m = cl_lead[p];
                auto_margin_split(auto & 4 != 0, auto & 8 != 0, lead_m, co[p] - cross_box - lead_m, lc, cross_box)
            });
            let cross_pos = if let Some((lead, _)) = cross_margins {
                cs + lead
            } else {
                let off = match inputs[c].get().flex_cross_align {
                    1 => (lc - co[p]) / 2.0, // center
                    2 => lc - co[p],         // end
                    // baseline: hang from the group's shared baseline (its deepest ascent), so every
                    // member's own baseline coincides there.
                    CROSS_BASELINE | CROSS_BASELINE_LAST if far_group(p) => lc - far_extent[li] + far_asc[li] - asc_of(p),
                    CROSS_BASELINE | CROSS_BASELINE_LAST => near_asc[li] - asc_of(p),
                    _ => 0.0,                // start / stretch
                };
                cs + off + cl_lead[p]
            };
            if main_is_x {
                boxes[c].x = main_pos;
                boxes[c].y = cross_pos;
            } else {
                boxes[c].y = main_pos;
                boxes[c].x = cross_pos;
            }
            boxes[c].line = li as u32 + 1;
            // …and the margins an `auto` one resolved to (`Box::used_margins`): its share of the free space on
            // the main axis, the slack across — each on its PHYSICAL side, the main-start one being the far side
            // of a reversed axis.
            if auto != 0 {
                let cn = inputs[c].get();
                let share = |bit: u8| if auto & bit != 0 { each_auto } else { 0.0 };
                let (near_m, far_m) = if main_is_x { (cn.ml, cn.mr) } else { (cn.mt, cn.mb) };
                let (near_share, far_share) = if main_reverse { (share(2), share(1)) } else { (share(1), share(2)) };
                let (near, far) = (Input::m(near_m) + near_share, Input::m(far_m) + far_share);
                let (cross_near, cross_far_m) = cross_margins.unwrap_or(if main_is_x {
                    (Input::m(cn.mt), Input::m(cn.mb))
                } else {
                    (Input::m(cn.ml), Input::m(cn.mr))
                });
                boxes[c].used_margins = Some(if main_is_x {
                    [cross_near, far, cross_far_m, near]
                } else {
                    [near, cross_far_m, far, cross_near]
                });
            }
        }
    }

    // OUT-OF-FLOW children (§4.1): removed from the flow above. Each box is reset to the container's origin, and
    // positioned from there by `place_out_of_flow`.
    for &c in &kids {
        if inputs[c].get().placed_after() {
            boxes[c].x = 0.0;
            boxes[c].y = 0.0;
        }
    }

    // The container's baselines (CSS Flexbox 1 §8.5): its first and its last line's — the topmost and the lowest where
    // `wrap-reverse` stacks them upwards (Chrome and Firefox) — by the items aligned by theirs on it, else by the first
    // and the last item of it, in FLEX order: record order, reversed for a `*-reverse` direction (an rtl row is not
    // reversed: its order is the flex order, only its axis runs backwards).
    let aligned = |c: usize, last: bool| main_is_x && any_baseline && inputs[c].get().flex_cross_align == if last { CROSS_BASELINE_LAST } else { CROSS_BASELINE };
    let baseline = |last: bool| {
        let line = if last != n.flex_cross_flip { lines.last()? } else { lines.first()? };
        let end = if last != n.flex_dir_reverse { line.last()? } else { line.first()? };
        items_baseline(&n, line.iter().map(|&p| kids[p]), kids[*end], last, aligned, inputs, boxes)
    };
    let (first, last) = (baseline(false), baseline(true));

    boxes[i].nid = n.nid;
    boxes[i].w = box_w;
    boxes[i].h = box_h.max(0.0);
    set_item_baselines(&n, &mut boxes[i], first, last);
    boxes[i].clamped_h = clamped;
    let top = CMargin::of(Input::m(n.mt));
    MInfo::apart(top, CMargin::of(Input::m(n.mb)))
}

// An item laid out as tall as its line or its area stretches it: that is the WRAPPER's height, not a declared one — a table
// holds its caption inside it, where a main-axis size stacks that on top. `own` for the height it came to by itself.
#[allow(clippy::too_many_arguments)]
fn measure_stretched(c: usize, w: f64, h: f64, own: bool, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>], boxes: &mut [Box], failed: &Cell<bool>) {
    inputs[c].set(Input { height_from_outside: true, height_is_own: own, ..inputs[c].get() });
    measure(c, w, h, inputs, runs, run_texts, grids, children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0);
    inputs[c].set(Input { height_from_outside: false, height_is_own: false, ..inputs[c].get() });
}

// How the LINES of a wrap container sit in its cross size (§9.6): (lead, between, grow). `stretch` (the
// default) hands the free space to the lines as GROW and positions them tight; the other keywords position
// with lead/between and don't grow. A stretch line whose items already fill it contributes 0 free (see the
// caller), so the grow is never double-applied.
//
// `cross_far` says the cross axis runs back from the far physical edge, which the returned LEAD is already
// measured against. The ORDER of its three steps matters, because each sees a different keyword.
fn align_content(code: u8, free: f64, count: usize, cross_far: bool, cross_flip: bool) -> (f64, f64, f64) {
    if code == 6 {
        // Growing lines fill the container, so where the stack STARTS matters only when they OVERFLOW it —
        // and a reversed axis then starts past the container's near edge rather than at it.
        let lead = if cross_far { free.min(0.0) } else { 0.0 };
        return (lead, 0.0, if free > 0.0 && count > 0 { free / count as f64 } else { 0.0 }); // stretch
    }
    let mut c = code;
    // A DISTRIBUTION with no free space falls back to its own alignment, and the two fall back DIFFERENTLY:
    // `space-between` to `flex-start`, which follows the axis, and `space-around` / `space-evenly` to safe
    // `center`, which under overflow is flow `start` and does not. Measured in a 40px `wrap-reverse` row of
    // three 20px lines: 20/0/-20 against 40/20/0.
    if free < 0.0 {
        if c == 3 {
            c = 0;
        } else if c == 4 || c == 5 {
            c = 7;
        }
    }
    // …then the flow-relative pair is resolved onto the axis. It swaps for the WRAP REVERSAL and not for
    // the axis's physical direction: `start` / `end` are writing-mode relative, so a vertical mode carries
    // them round with everything else, and only `wrap-reverse` moves them against their `flex-*` twins.
    c = match (c, cross_flip) {
        (7, true) | (8, false) => 2,
        (8, true) | (7, false) => 0,
        _ => c,
    };
    let (lead, between) = flex_distribution(c, free, count);
    // …and the axis-relative offset turned into a distance from the near physical edge: a reversed axis is
    // the mirror image of itself, so what the lines leave BEYOND the stack in axis terms sits before it.
    let lead = if cross_far { free - lead - between * (count as f64 - 1.0) } else { lead };
    (lead, between, 0.0)
}

// Main-axis free-space distribution → (leading offset before the first item, extra space between items).
// center/end apply even when free is negative (overflow);
// space-* collapse to 0 (start) when free is non-positive.
fn flex_distribution(code: u8, free: f64, n: usize) -> (f64, f64) {
    if n == 0 {
        return (0.0, 0.0);
    }
    match code {
        1 => (free / 2.0, 0.0), // center
        2 => (free, 0.0),       // end
        3 if free > 0.0 && n > 1 => (0.0, free / (n as f64 - 1.0)), // space-between
        4 if free > 0.0 => (free / n as f64 / 2.0, free / n as f64), // space-around
        5 if free > 0.0 => {
            let s = free / (n as f64 + 1.0); // space-evenly
            (s, s)
        }
        _ => (0.0, 0.0), // start (and space-* under non-positive free)
    }
}

// ── Tables (§17 / CSS Tables 3) ───────────────────────────────────────────────────────────────────────
// A table in normal flow — `table > (row-group | row)* > cell*`, plus a caption. Native COMPUTES the COLUMN
// tracks (`table_columns` from every cell's own min/max-content, `distribute_columns` / `fixed_column_widths`
// sharing out the width) and the table's own width (declared, or shrink-to-fit its columns), lays each cell out
// at its column width, then sizes every ROW from the cells' own content — a declared cell height a floor, a
// spanning cell topping up the last row it touches, a declared row height a minimum, and a declared TABLE
// height's surplus shared over the body group's auto rows — and prefix-sums both tracks with border-spacing to
// position every cell and DERIVE every row, row-group and the table's OWN box. All boxes are written in their
// immediate parent's
// border-box frame; `place` composes the origins table → group → row → cell → content. Spans, captions,
// colgroup, thead/tfoot reorder, fixed layout, rtl AND border-collapse are all IN scope (the walk folds the
// collapsed borders into the records' edges, `collapse_borders`, so a collapse table sizes here exactly like a
// separate one). The walk declines a row group interleaved with another and a HALF-empty table — columns with
// no rows under them. A wholly EMPTY one is in scope: no grid at all, just the table's edges, its declaration
// and its caption.
// A table's ROW / COLUMN structure, recovered from the record tree the walk emitted (the walk's `table_grid`
// resolved the anonymous boxes and the render order): every row in render order with the row GROUP it belongs
// to, the captions (the table's other children, its columns apart), and the column count: `decls`' (the
// walk's, which a `<col>` / `<colgroup span>` raises past the cells' own reach) or the last column any cell
// reaches, whichever is larger. `None` for a table that can't be read (no columns over rows that have cells, a
// malformed span).
struct TableGrid {
    rows: Vec<usize>,
    row_group: Vec<Option<usize>>,
    // …and its CAPTIONS, in document order: each is stacked above the grid or below it by its own `caption-side`.
    captions: Vec<usize>,
    c_count: usize,
    // …and which of those columns are one with a column beside them (`merged_columns`): no width of their own, and no
    // spacing — as one that collapsed has neither, once the columns are sized (`collapse_columns`).
    merged: Vec<bool>,
    // …and the rows and the columns of `visibility: collapse`, their groups' among them: none of either where none is.
    collapsed_rows: Vec<bool>,
    collapsed_columns: Vec<bool>,
}
impl TableGrid {
    // How many columns of `from..to` stand on their own, and how much spacing `sp` leaves between those.
    fn columns(&self, from: usize, to: usize) -> usize {
        self.merged[from..to].iter().filter(|&&m| !m).count()
    }
    fn spacing_within(&self, from: usize, to: usize, sp: f64) -> f64 {
        self.columns(from, to).saturating_sub(1) as f64 * sp
    }
    // …and all of it, around and between the table's.
    fn gaps(&self, sp: f64) -> f64 {
        table_gaps(self.columns(0, self.c_count).max(self.c_count.min(1)), sp)
    }
    fn row_collapsed(&self, ri: usize) -> bool {
        self.collapsed_rows.get(ri).is_some_and(|&c| c)
    }
    // Whether the cell `k` of row `ri` spans a row or a column that collapsed.
    fn cut(&self, ri: usize, k: &Input) -> bool {
        self.collapsed_rows.get(ri..ri + k.cell_rowspan).is_some_and(|rows| rows.contains(&true))
            || self.collapsed_columns.get(k.cell_col..k.cell_col + k.cell_colspan).is_some_and(|columns| columns.contains(&true))
    }
    // The collapsed columns taken out, each with its spacing, once they have their `widths`.
    fn collapse_columns(&mut self, widths: &mut [f64]) {
        for ci in (0..self.c_count).filter(|&ci| self.collapsed_columns[ci]) {
            widths[ci] = 0.0;
            self.merged[ci] = true;
        }
    }
}
// The columns no cell starts in, which only the ones that span reach, and no `<col>` gives a width: each is one with the
// column before it (Chrome and Firefox; CSS Tables 3 §3.3.2 "Track merging" merges the ones spanned by the same cells alone,
// which leaves one apart that a cell of another row ends before).
// `<td colspan="3">` alone in its row is one column wide, with no spacing inside it. Not under `table-layout: fixed`, which
// shares its width over every column.
fn merged_columns(i: usize, rows: &[usize], c_count: usize, decls: Option<&TableColumnDecls>, inputs: &[Cell<Input>], children: &[Vec<usize>]) -> Vec<bool> {
    let n = inputs[i].get();
    if n.columns_fixed() {
        return vec![false; c_count];
    }
    let mut merged: Vec<bool> = (0..c_count).map(|ci| decls.is_none_or(|d| ci >= d.count || is_auto(d.spec[ci]) && !(d.pct[ci] > 0.0))).collect();
    for &c in rows.iter().flat_map(|&r| &children[r]) {
        merged[inputs[c].get().cell_col] = false;
    }
    merged
}
// The captions of table `i` — the children of it in the flow that are no part of its grid — and the height one takes of the
// table's wrapper: its margin box's.
fn table_captions<'a>(i: usize, inputs: &'a [Cell<Input>], children: &'a [Vec<usize>]) -> impl Iterator<Item = usize> + 'a {
    children[i].iter().copied().filter(|&ch| {
        let k = inputs[ch].get();
        k.out_of_flow == 0 && !matches!(k.display, DISPLAY_TABLE_ROW_GROUP | DISPLAY_TABLE_ROW | DISPLAY_TABLE_COLUMN)
    })
}
fn caption_height(cap: usize, inputs: &[Cell<Input>], boxes: &[Box]) -> f64 {
    let k = inputs[cap].get();
    Input::m(k.mt) + boxes[cap].h + Input::m(k.mb)
}
fn table_grid(i: usize, inputs: &[Cell<Input>], children: &[Vec<usize>], decls: Option<&TableColumnDecls>) -> Option<TableGrid> {
    let mut rows: Vec<usize> = Vec::new();
    let mut row_group: Vec<Option<usize>> = Vec::new();
    let captions = table_captions(i, inputs, children).collect();
    let (mut collapsed_rows, mut collapsed_columns) = (Vec::new(), Vec::new());
    let collapse = |tracks: &mut Vec<bool>, range: std::ops::Range<usize>| {
        tracks.resize(tracks.len().max(range.end), false);
        tracks[range].fill(true);
    };
    for &ch in &children[i] {
        // An OUT-OF-FLOW child is no part of the table's structure (§9.7) — not a row, not a caption. The walk
        // emits every one of them under the table, whichever table part it was written in.
        if inputs[ch].get().out_of_flow != 0 {
            continue;
        }
        match inputs[ch].get().display {
            DISPLAY_TABLE_ROW_GROUP => {
                let from = rows.len();
                for &r in &children[ch] {
                    if inputs[r].get().track_collapsed {
                        collapse(&mut collapsed_rows, rows.len()..rows.len() + 1);
                    }
                    rows.push(r);
                    row_group.push(Some(ch));
                }
                // (…all of them, one of `visibility: visible` too: Chrome and Firefox)
                if inputs[ch].get().track_collapsed {
                    collapse(&mut collapsed_rows, from..rows.len());
                }
            }
            DISPLAY_TABLE_ROW => {
                if inputs[ch].get().track_collapsed {
                    collapse(&mut collapsed_rows, rows.len()..rows.len() + 1);
                }
                rows.push(ch);
                row_group.push(None);
            }
            DISPLAY_TABLE_COLUMN => {
                let k = inputs[ch].get();
                if k.track_collapsed {
                    collapse(&mut collapsed_columns, k.cell_col..k.cell_col + k.cell_colspan);
                }
            }
            _ => {}
        }
    }
    let mut c_count = decls.map_or(0, |d| d.count);
    for &r in &rows {
        for &c in &children[r] {
            let k = inputs[c].get();
            if k.cell_colspan == 0 || k.cell_rowspan == 0 {
                return None;
            }
            c_count = c_count.max(k.cell_col + k.cell_colspan);
        }
    }
    // An EMPTY table — no rows AND no columns — is a grid of nothing, which `measure_table` sizes from the
    // table's own edges, its declaration and its caption alone (§17.5.3 still floors that empty region at an
    // imposed height: Chrome makes an empty `height: 100px` table 100 tall). A HALF-empty one is not: columns
    // with no rows under them the walk declines (`table-half-empty`), and cells that reach no column are `None`.
    // (…rows of no cell at all are no half: they are as tall as they declare, and as wide as nothing; nor are columns over
    // no row, which are as wide as they declare and of no height)
    if c_count == 0 && !rows.iter().all(|&r| children[r].is_empty()) {
        return None;
    }
    for (ri, &r) in rows.iter().enumerate() {
        for &c in &children[r] {
            let k = inputs[c].get();
            if k.cell_col + k.cell_colspan > c_count || ri + k.cell_rowspan > rows.len() {
                return None;
            }
        }
    }
    let merged = merged_columns(i, &rows, c_count, decls, inputs, children);
    if !collapsed_rows.is_empty() {
        collapsed_rows.resize(rows.len(), false);
    }
    if !collapsed_columns.is_empty() {
        collapsed_columns.resize(c_count, false);
    }
    Some(TableGrid { rows, row_group, captions, c_count, merged, collapsed_rows, collapsed_columns })
}
// The border-spacing gaps around and between the columns / rows — (count + 1) of them. Zero for a
// border-COLLAPSE table (its shared edges are the cells' own halved borders, the outer ones the table's).
fn table_gaps(count: usize, sp: f64) -> f64 {
    if count == 0 { 0.0 } else { (count as f64 + 1.0) * sp }
}
// Each column's sizing inputs. `min` / `max` are the widest its cells NEED and WANT (their own `intrinsic_widths`, so a
// cell's min/max-width already speaks there; a width it declares is what it wants), `pct` the fraction a `%` gave it, 0 for
// none; `given` whether a LENGTH gave it its `max`, a zero one too — either makes the column "constrained", sharing out
// space beyond max-content only after the columns that are not; `cells` whether any cell ORIGINATES in it. A cell that
// SPANS columns sizes none of them on its own: it only tops up whatever the ones it covers are short of, the spacing it
// swallows discounted.
#[derive(Clone)]
struct TableCols {
    min: Vec<f64>,
    max: Vec<f64>,
    pct: Vec<f64>,
    given: Vec<bool>,
    cells: Vec<bool>,
}
impl TableCols {
    // …of the columns `range` alone.
    fn of(&self, range: std::ops::Range<usize>) -> TableCols {
        TableCols {
            min: self.min[range.clone()].to_vec(),
            max: self.max[range.clone()].to_vec(),
            pct: self.pct[range.clone()].to_vec(),
            given: self.given[range.clone()].to_vec(),
            cells: self.cells[range].to_vec(),
        }
    }
}
// A table's COLUMNS as the walk marshalled them on its side-channel (`grid_start`): how many there are — a
// count a `<col>` / `<colgroup span>` raises past the cells' own reach — and what each one was
// DECLARED, as the px length (NaN for none) and the `%` fraction (0 for none) a `<col>` gave it. `None` for a
// table with no channel (one built without a walk — the unit tests): the caller then counts the columns the
// cells reach and takes no `<col>` declaration.
struct TableColumnDecls {
    count: usize,
    spec: Vec<f64>,
    pct: Vec<f64>,
}
fn table_col_decls(n: &Input, grids: &[f64]) -> Option<TableColumnDecls> {
    if n.grid_start < 0 {
        return None;
    }
    let at = n.grid_start as usize;
    if at >= grids.len() {
        return None;
    }
    let count = grids[at] as usize;
    if count == 0 || at + 1 + 2 * count > grids.len() {
        return None;
    }
    let mut spec = Vec::with_capacity(count);
    let mut pct = Vec::with_capacity(count);
    for ci in 0..count {
        spec.push(grids[at + 1 + 2 * ci]);
        pct.push(grids[at + 2 + 2 * ci]);
    }
    Some(TableColumnDecls { count, spec, pct })
}
fn table_columns(
    g: &TableGrid,
    sp_x: f64,
    col_decls: Option<&TableColumnDecls>,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
) -> Option<TableCols> {
    let n = g.c_count;
    let mut cols = TableCols { min: vec![0.0; n], max: vec![0.0; n], pct: vec![0.0; n], given: vec![false; n], cells: vec![false; n] };
    let mut lengths = vec![0.0f64; n]; // (…what the ones GIVEN a length were given)
    let mut spans: Vec<(usize, usize, f64, f64, f64, bool)> = Vec::new(); // (col, colspan, min, max, percentage, given a length)
    for &r in &g.rows {
        for &c in &children[r] {
            let k = inputs[c].get().outer();
            let (imin, imax) = intrinsic_widths(c, inputs, runs, run_texts, grids, children)?;
            // A cell's declared width is what its column WANTS, not what it needs: a column can be squeezed to the cell's
            // min-content whatever width it declares (CSS Tables 3 §3.8.2: the outer min-content width has no `width` in
            // it), and is no narrower than that — Chrome makes `<td style="width: 1px; white-space: nowrap">` as wide as its
            // line, the idiom a table's shrink-to-content column is written in.
            // (…the floor clamped by the cell's own min / max-width, as its contribution is: Chrome makes a `width: 10px;
            // max-width: 5px` cell around a long word 7 wide)
            let to_border = |v: f64| if is_auto(v) || k.decl_border_box { v } else { v + k.decl_edges_x };
            let (imin, imax) = if is_auto(k.decl_w) {
                (imin, imax)
            } else {
                let content = undeclared_widths(c, 0, inputs, runs, run_texts, grids, children)?.0;
                let floor = clamp_min_max(content, to_border(k.decl_min_w), to_border(k.decl_max_w));
                (floor, imax.max(floor))
            };
            // (…an orthogonal cell's block size within its bounds, of which its record says nothing: walk.rs)
            let bounded = |v: f64| if inputs[c].get().orthogonal { clamp_min_max(v, to_border(k.decl_min_w), to_border(k.decl_max_w)) } else { v };
            let (imin, imax) = (bounded(imin), bounded(imax));
            if k.cell_col < n && !g.merged[k.cell_col] {
                cols.cells[k.cell_col] = true;
            }
            if k.cell_colspan > 1 {
                spans.push((k.cell_col, k.cell_colspan, imin, imax, k.cell_pct, !is_auto(k.decl_w)));
                continue;
            }
            let col = k.cell_col;
            cols.min[col] = cols.min[col].max(imin);
            cols.max[col] = cols.max[col].max(imax);
            if !is_auto(k.cell_pct) {
                cols.pct[col] = cols.pct[col].max(k.cell_pct);
            } else if !is_auto(k.decl_w) {
                lengths[col] = lengths[col].max(imax);
                cols.given[col] = true;
            }
        }
    }
    // A `<col>` names the column instead of a cell, so it carries no padding of its own: its length / fraction
    // constrains the column just as a cell's declaration does.
    if let Some(d) = col_decls {
        for ci in (0..n.min(d.count)).filter(|&ci| !g.merged[ci]) {
            if !is_auto(d.spec[ci]) {
                lengths[ci] = lengths[ci].max(d.spec[ci]);
                cols.given[ci] = true;
            }
            if d.pct[ci] > 0.0 {
                cols.pct[ci] = cols.pct[ci].max(d.pct[ci]);
            }
        }
    }
    // …and a column GIVEN a length wants that, or what it needs, and nothing its other cells want past it (CSS Tables 3
    // §3.8.2: the max-content width of a constrained column is of its constrained cells).
    for ci in 0..n {
        if cols.given[ci] {
            cols.max[ci] = cols.min[ci].max(lengths[ci]);
        }
    }
    cap_percentages(&mut cols.pct);
    // …the narrower spans first, each of whose columns the wider ones then share out as they stand (CSS Tables 3 §3.8.3,
    // "based on cells of span up to N").
    spans.sort_by_key(|s| s.1);
    for spans in spans.chunk_by(|a, b| a.1 == b.1) {
        // (…each cell of a span by the columns as the narrower ones left them, whichever comes first, and a column taking the
        // most of what they give it)
        let before = cols.clone();
        // …a spanning cell's percentage is its columns' together: what the ones that have one leave of it goes to the
        // others, by what they want (or alike, where they want nothing).
        for &(col, span, _, _, pct, _) in spans {
            let own: f64 = before.pct[col..col + span].iter().sum();
            if pct > own {
                let free: Vec<usize> = (col..col + span).filter(|&ci| !g.merged[ci] && !(before.pct[ci] > 0.0)).collect();
                let wants: f64 = free.iter().map(|&ci| before.max[ci]).sum();
                for &ci in &free {
                    let share = (pct - own) * if wants > 0.0 { before.max[ci] / wants } else { 1.0 / free.len() as f64 };
                    cols.pct[ci] = cols.pct[ci].max(share);
                }
            }
        }
        cap_percentages(&mut cols.pct);
        // …and what it needs or wants past what they do is shared as a table's own room is, over them alone.
        for &(col, span, smin, smax, _, given) in spans {
            let range = col..col + span;
            let inner = g.spacing_within(col, col + span, sp_x); // the spacing a span covers is width it doesn't need
            let give = |to: &mut [f64], width: f64| {
                for (to, share) in to[range.clone()].iter_mut().zip(distribute_columns(&before.of(range.clone()), width)) {
                    *to = to.max(share);
                }
            };
            if smin - inner > before.min[range.clone()].iter().sum() {
                give(&mut cols.min, smin - inner);
            }
            // (…but columns each GIVEN a length want no more than that for a cell that was given none: Chrome and Firefox, two
            // 60px columns over a `<td colspan="2">` of a sentence)
            let settled = !given && range.clone().all(|ci| g.merged[ci] || cols.given[ci]);
            if !settled && smax - inner > before.max[range.clone()].iter().sum() {
                give(&mut cols.max, smax - inner);
            }
        }
        for (max, &min) in cols.max.iter_mut().zip(&cols.min) {
            *max = max.max(min);
        }
    }
    Some(cols)
}
// The columns' percentages are no more than all of the table together, each cut to what the ones before it leave.
fn cap_percentages(pct: &mut [f64]) {
    let mut left = 1.0;
    for pct in pct {
        *pct = pct.min(left);
        left -= *pct;
    }
}
// CSS Tables 3 §"Distributing width to columns" — a ladder of guesses, each a wider table than the last, with
// the assignable width interpolated between whichever two it falls between: min-content (every column at its
// minimum), min-content-percentage (…and the columns given a percentage raised to it), min-content-specified (…and
// the columns GIVEN a width to that), max-content (…and every remaining column raised to its maximum), beyond (the
// surplus shared, in this order, over: the columns given neither, by their max-content where any wants width, else
// EQUALLY among those a cell originates in; the columns given a length, by their max-content; the columns given a
// percentage, by it; every column, equally). Chrome 158 and Firefox 162 alike, measured 2026-12-11 on 700px tables: an
// empty column beside a `width: 300px` one 400, not 0 — none for a `<col>` no cell is in; `width: 100px` + `width: 20%`
// 560 + 140; a `width: 0` column its min-content (a length all the same). Chrome-exact on every branch, and Firefox but
// for the percentages' share (Chrome's, the spec's: 20% + 10% at 460 + 240, where Firefox has 451.7 + 248.3).
fn distribute_columns(cols: &TableCols, assignable: f64) -> Vec<f64> {
    let n = cols.min.len();
    if n == 0 {
        return Vec::new();
    }
    let min_sum: f64 = cols.min.iter().sum();
    if assignable <= min_sum {
        return cols.min.clone();
    }
    // A percentage column is only now resolvable: its basis is the width being shared out, not the table's own
    // box (Chrome: `width: 25%` of a 400px table is 98.5 — a quarter of the 394 left after border-spacing).
    let shares: Vec<f64> = (0..n).map(|i| cols.min[i].max(cols.pct[i] * assignable)).collect();
    let maxes: Vec<f64> = (0..n).map(|i| if cols.pct[i] > 0.0 { shares[i] } else { cols.max[i].max(cols.min[i]) }).collect();
    let specified: Vec<f64> = (0..n).map(|i| if cols.given[i] { maxes[i] } else { shares[i] }).collect();
    let mut least = &cols.min;
    let mut least_sum = min_sum;
    for guess in [&shares, &specified, &maxes] {
        let sum: f64 = guess.iter().sum();
        if assignable <= sum {
            let ratio = (assignable - least_sum) / (sum - least_sum);
            return (0..n).map(|i| least[i] + (guess[i] - least[i]) * ratio).collect();
        }
        (least, least_sum) = (guess, sum);
    }
    let surplus = assignable - least_sum;
    let pct = |i: usize| cols.pct[i] > 0.0;
    let free = |i: usize| !cols.given[i] && !pct(i);
    // (…each rung's columns weighted; the first rung with any weight takes the surplus)
    let rungs: [&dyn Fn(usize) -> f64; 4] = [
        &|i| if free(i) { maxes[i] } else { 0.0 },
        &|i| if free(i) && cols.cells[i] { 1.0 } else { 0.0 },
        &|i| if cols.given[i] && !pct(i) { maxes[i] } else { 0.0 },
        &|i| cols.pct[i],
    ];
    for weight in rungs {
        let weights: Vec<f64> = (0..n).map(weight).collect();
        let basis: f64 = weights.iter().sum();
        if basis > 0.0 {
            return (0..n).map(|i| maxes[i] + surplus * (weights[i] / basis)).collect();
        }
    }
    (0..n).map(|i| maxes[i] + surplus / n as f64).collect()
}
// What a column of a `table-layout: fixed` table was declared, `least` what no other column's share takes of it.
#[derive(Clone, Copy)]
enum FixedColumn {
    Auto,
    Length(f64),
    Percentage { least: f64, pct: f64 },
}
// `table-layout: fixed` (§17.5.2): the columns come from the FIRST ROW alone — a `<col>` width, then a
// first-row cell's declared width (a border box: the column holds the whole cell, so a content-box declaration
// takes the cell's own horizontal edges, a percentage padding none; a colspan splits it, less the spacing it
// covers, evenly). Content never enters into it, which is the whole point: the table lays out without measuring
// any of it, and a cell's text wraps to its column instead of the column growing to the text.
fn fixed_columns(g: &TableGrid, sp_x: f64, col_decls: Option<&TableColumnDecls>, inputs: &[Cell<Input>], children: &[Vec<usize>]) -> Vec<FixedColumn> {
    let n = g.c_count;
    let mut cols: Vec<FixedColumn> = (0..n)
        .map(|ci| match col_decls.filter(|d| ci < d.count) {
            Some(d) if d.pct[ci] > 0.0 => FixedColumn::Percentage { least: 0.0, pct: d.pct[ci] },
            Some(d) if !is_auto(d.spec[ci]) => FixedColumn::Length(d.spec[ci]),
            _ => FixedColumn::Auto,
        })
        .collect();
    for &c in g.rows.first().map_or(&[][..], |&r0| &children[r0][..]) {
        let k = inputs[c].get().outer();
        let edges = if k.decl_border_box { 0.0 } else { k.decl_edges_x };
        let (from, to) = (k.cell_col.min(n), (k.cell_col + k.cell_colspan).min(n));
        let each = |border: f64| (border - g.spacing_within(from, to, sp_x)).max(0.0) / k.cell_colspan as f64;
        let declared = if !is_auto(k.cell_pct) {
            FixedColumn::Percentage { least: each(edges), pct: k.cell_pct / k.cell_colspan as f64 }
        } else if !is_auto(k.decl_w) {
            FixedColumn::Length(each(k.decl_w + edges))
        } else {
            continue;
        };
        for col in cols[from..to].iter_mut().filter(|c| matches!(c, FixedColumn::Auto)) {
            *col = declared;
        }
    }
    cols
}
// …and their widths in the room the table has for them: a length its own, a percentage its share of that room (past the
// cell's edges), the ones that named nothing alike in what is left. The percentages give way where all do not fit
// (Chrome and Firefox: 50% and 80% in a 294px room are 113 and 181), the lengths never: the table grows around them.
// With NO auto column the leftover is spread over the lengths, by themselves (Chrome: two 50px columns in a 300px fixed
// table are 144 each), over the percentages where there is none — equally when they are all 0 — so the columns always
// FILL the table.
fn fixed_column_widths(cols: &[FixedColumn], assignable: f64) -> Vec<f64> {
    let least: Vec<f64> = cols.iter().map(|c| match *c { FixedColumn::Auto => 0.0, FixedColumn::Length(w) => w, FixedColumn::Percentage { least, .. } => least }).collect();
    let mut widths: Vec<f64> = cols.iter().zip(&least).map(|(c, &least)| match *c { FixedColumn::Percentage { pct, .. } => least + pct * assignable, _ => least }).collect();
    let used: f64 = widths.iter().sum();
    let surplus = assignable - used;
    if surplus <= 0.0 {
        let floor: f64 = least.iter().sum();
        let ratio = if used > floor { ((assignable - floor) / (used - floor)).max(0.0) } else { 0.0 };
        return widths.iter().zip(&least).map(|(w, least)| least + (w - least) * ratio).collect();
    }
    let rungs: [fn(&FixedColumn, f64) -> f64; 4] = [
        |c, _| if matches!(c, FixedColumn::Auto) { 1.0 } else { 0.0 },
        |c, w| if matches!(c, FixedColumn::Length(_)) { w } else { 0.0 },
        |_, w| w,
        |_, _| 1.0,
    ];
    for weight in rungs {
        let weights: Vec<f64> = cols.iter().zip(&widths).map(|(c, &w)| weight(c, w)).collect();
        let basis: f64 = weights.iter().sum();
        if basis > 0.0 {
            for (w, weight) in widths.iter_mut().zip(&weights) {
                *w += surplus * weight / basis;
            }
            break;
        }
    }
    widths
}

// A table's own (min-content, max-content) BORDER-box widths — the answer `intrinsic_widths` gives for a table (its
// rows are not blocks to be measured one at a time). Each column contributes its minimum / maximum, floored by the
// LENGTH a `<col>` or a cell gave it, plus the frame (the gaps and the table's own border + padding). A PERCENTAGE
// column widens the max-content so the table can be wide enough for the column to BE that fraction of it — its own want
// divided by the fraction — and, when the percentages leave room, wide enough that the non-percentage columns' content
// is the share that remains. A caption's margin box spans the table's border box, so its min-content floors the whole
// figure.
fn table_intrinsic_widths(
    i: usize,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
) -> Option<(f64, f64)> {
    let n = inputs[i].get();
    let decls = table_col_decls(&n, grids);
    let g = table_grid(i, inputs, children, decls.as_ref())?;
    let floor = caption_floor(&g.captions, inputs, runs, run_texts, grids, children)?;
    // …and one that sizes its columns with no look at their content, for a width that is a share of its container's, wants
    // whatever there is to share (Chrome and Firefox: a float around `table-layout: fixed; width: 100%` fills its own).
    let fixed_least = || {
        let least: f64 = fixed_column_widths(&fixed_columns(&g, n.sp_x, decls.as_ref(), inputs, children), 0.0).iter().sum();
        (least + g.gaps(n.sp_x) + n.decl_edges_x).max(floor)
    };
    if n.table_fixed && (!is_auto(n.pct_sizes[0]) || n.pct_math[0] != NO_MATH) {
        return Some((fixed_least(), ALL_THE_ROOM));
    }
    let cols = table_columns(&g, n.sp_x, decls.as_ref(), inputs, runs, run_texts, grids, children)?;
    // An intrinsic CONTRIBUTION reads the table's own edges basis-less, like every other box's (`decl_edges_x`).
    let (min, max) = if n.pct_columns == PCT_COLUMNS_OWN {
        let (min, max) = table_min_max(&n, &g, &cols, n.decl_edges_x);
        (min.max(floor), max.max(floor))
    } else {
        table_min_max_with_caption(&n, &g, &cols, floor, n.decl_edges_x)
    };
    // (…and one whose width is a keyword needs no more than its columns declare: Chrome and Firefox)
    Some((if n.columns_fixed() { fixed_least() } else { min }, max))
}
// The border-box width a table's CAPTION requires of it: the caption's MARGIN box
// spans the table's border box (§17.4), and what it cannot be squeezed below is its own min-content contribution
// — a declared LENGTH pinning it, a `%` one indefinite while the table's width is still being decided, the
// min/max-width clamping it — plus its horizontal margins. Those are read BASIS-LESS (`decl_margin_x`, an `auto`
// one already 0), because the table's width is what a percentage among them would resolve against and it is the
// figure being decided here; the same margins are resolved against it once it has settled, in `measure_table`.
// The widest of them where there are several (each spans the same box); 0 without one; `None` where a caption
// cannot be measured.
fn caption_floor(
    captions: &[usize],
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
) -> Option<f64> {
    let mut floor = 0.0f64;
    for &cap in captions {
        floor = floor.max(intrinsic_widths(cap, inputs, runs, run_texts, grids, children)?.0 + inputs[cap].get().decl_margin_x);
    }
    Some(floor)
}
// …from columns already measured: the figure `measure_table` needs, where the frame carries the table's edges as
// the box uses them (RESOLVED) rather than as an intrinsic contribution reads them (basis-less), and the caption's
// floor is applied by the caller.
// …and where the percentages leave nothing for a column that wants something, no width is enough: the table takes all it is
// offered (Chrome and Firefox: `<td width="100%">` beside another cell fills the container, the idiom a table's one
// stretching column is written in). Only of the table itself: what it contributes to a box sized around it is where they
// part, Chrome's as wide, Firefox's its columns'.
fn table_min_max(n: &Input, g: &TableGrid, cols: &TableCols, edges: f64) -> (f64, f64) {
    let n = &Input { pct_columns: PCT_COLUMNS_OWN, ..*n };
    let (min, max) = table_min_max_with_caption(n, g, cols, 0.0, edges);
    let full = cols.pct.iter().sum::<f64>() >= 1.0 - 1e-9;
    if full && (0..g.c_count).any(|ci| cols.pct[ci] <= 0.0 && cols.max[ci] > 0.0) {
        return (min, max.max(ALL_THE_ROOM));
    }
    (min, max)
}
// …as wide as any room is (Chrome's figure for it).
const ALL_THE_ROOM: f64 = 1_000_000.0;
fn table_min_max_with_caption(n: &Input, g: &TableGrid, cols: &TableCols, floor: f64, edges: f64) -> (f64, f64) {
    let frame = g.gaps(n.sp_x) + edges;
    let (mut min_sum, mut max_sum, mut sum_pct, mut non_pct_max, mut pct_implied) = (0.0, 0.0, 0.0, 0.0, 0.0f64);
    for ci in 0..g.c_count {
        min_sum += cols.min[ci];
        let cmax = cols.max[ci].max(cols.min[ci]);
        max_sum += cmax;
        if cols.pct[ci] > 0.0 {
            sum_pct += cols.pct[ci];
            pct_implied = pct_implied.max(cmax / cols.pct[ci]);
        } else {
            non_pct_max += cmax;
        }
    }
    // (…its columns' own widths alone for one of `width: max-content`, and for what it adds to a flex or grid
    // container's or a cell's: Chrome and Firefox)
    let pct_max = if n.width_kw == 2 || n.pct_columns == PCT_COLUMNS_ALONE {
        0.0
    } else if sum_pct > 0.0 && sum_pct < 1.0 {
        pct_implied.max(non_pct_max / (1.0 - sum_pct))
    } else {
        pct_implied
    };
    ((min_sum + frame).max(floor), (max_sum + frame).max(pct_max + frame).max(floor))
}

// A cell over `count` rows, from the row `first`, as tall as `height`.
struct RowSpan {
    first: usize,
    count: usize,
    height: f64,
}
// The rows' heights, grown for the cells that span them: what each needs past the rows it covers and the spacing between
// them, the shorter spans first, is shared by the rows of an `auto` height as tall as they are, or those of a
// `declared` one where nothing else has a height — or taken by the last, where nothing has any (Chrome and Firefox:
// 60px over rows of 10 and 20 makes them 20 and 40, over 10 and none 60 and 0). The rows another such cell starts in
// take it before any, alike (Chrome; Firefox where one is of no height).
fn grow_spanned_rows(spans: &mut [RowSpan], row_h: &mut [f64], declared: &[bool], sp: f64) {
    if spans.is_empty() {
        return;
    }
    let mut starts = vec![false; row_h.len()];
    for span in spans.iter() {
        starts[span.first] = true;
    }
    spans.sort_by_key(|s| s.count);
    for &mut RowSpan { first, count, height } in spans {
        let rows = first..first + count;
        let short = height - row_h[rows.clone()].iter().sum::<f64>() - (count - 1) as f64 * sp;
        if short <= 0.0 {
            continue;
        }
        let pick = |wanted: &dyn Fn(usize) -> bool| rows.clone().filter(|&ri| wanted(ri)).collect::<Vec<_>>();
        let started = pick(&|ri| ri != first && starts[ri] && !declared[ri]);
        if !started.is_empty() {
            for &ri in &started {
                row_h[ri] += short / started.len() as f64;
            }
            continue;
        }
        let auto = pick(&|ri| row_h[ri] > 0.0 && !declared[ri]);
        let sharing = if auto.is_empty() { pick(&|ri| row_h[ri] > 0.0) } else { auto };
        let whole: f64 = sharing.iter().map(|&ri| row_h[ri]).sum();
        for &ri in &sharing {
            row_h[ri] += short * row_h[ri] / whole;
        }
        if sharing.is_empty() {
            row_h[rows.end - 1] += short;
        }
    }
}

fn measure_table(
    i: usize,
    w: f64,
    imposed_h: f64,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
) -> MInfo {
    let own = inputs[i].get();
    // (…none in quirks mode for one with no row or row group: Chrome and Firefox)
    let empty = own.looked_past == PAST_NONE_QUIRKY_TABLE && children[i].iter().all(|&c| !matches!(inputs[c].get().display, DISPLAY_TABLE_ROW | DISPLAY_TABLE_ROW_GROUP));
    let declared = if empty { Input { height: f64::NAN, min_h: f64::NAN, ..own } } else { own.with_imposed_height(imposed_h) };
    // (…its ratio's height of the width it was handed — but a table that sizes itself and has no width of its own is no
    // wider than its columns, which its ratio makes its height of once they are known: Chrome's and Firefox's
    // `aspect-ratio: 1/4` table of one 19.2px cell in a 100px block is 19.2 x 76.8)
    let n = if declared.self_sizes && is_auto(declared.width) { declared } else { declared.with_ratio_height(w) };
    let (sx, sy) = (n.sp_x, n.sp_y);
    let bail = |failed: &std::cell::Cell<bool>| {
        failed.set(true);
        MInfo::apart(CMargin::new(), CMargin::new())
    };

    // The row / column structure the walk emitted (`table_grid`) and every column's sizing inputs from the
    // cells' own intrinsic widths (`table_columns`).
    let decls = table_col_decls(&n, grids);
    let mut g = match table_grid(i, inputs, children, decls.as_ref()) {
        Some(g) => g,
        None => return bail(failed),
    };
    let c_count = g.c_count;
    let r_count = g.rows.len();
    // (…a table of no column spaces nothing: its rows — empty ones, all of them — stack as tall as they declare and no
    // more, with no spacing between or around them; Chrome makes one 20px row in a `border-spacing: 5px` table 20 tall)
    let (sx, sy) = if c_count == 0 { (0.0, 0.0) } else { (sx, sy) };
    // `table-layout: fixed` sizes the columns from the first row's declarations alone, so it measures NO cell —
    // the per-column min/max-content pass is only for the content algorithm.
    let fixed = n.columns_fixed();
    let cols = if fixed {
        None
    } else {
        match table_columns(&g, sx, decls.as_ref(), inputs, runs, run_texts, grids, children) {
            Some(c) => Some(c),
            None => return bail(failed),
        }
    };

    // A CAPTION (§17.4 — a block box spanning the table WRAPPER) that needs more than the table floors its
    // border-box width, so the columns share out what is left inside that.
    let cap_floor = match caption_floor(&g.captions, inputs, runs, run_texts, grids, children) {
        Some(v) => v,
        None => return bail(failed),
    };
    // The table's own used width (§17.5.2): a declared one wins, an AUTO one SHRINK-TO-FITS its columns within
    // the room on offer — unless the box was handed to it (a grid area, a flex item, an out-of-flow inset box),
    // where `w` already is the used border box. A table whose columns then OVERFLOW that width simply grows:
    // it self-sizes from its tracks below, rather than letting the cells spill out of the box that is supposed
    // to contain them.
    let border_w = match &cols {
        Some(cols) if n.self_sizes && is_auto(n.width) => {
            let (imin, imax) = table_min_max(&n, &g, cols, n.edges_x());
            // (…and between what its ratio makes of its `min-height` and its `max-height`)
            own_used_width(&n, within_height_bounds(&n, w.min(imax)).max(imin))
        }
        _ => w,
    };
    let content_w = n.content_w(border_w.max(cap_floor));
    let gaps = g.gaps(sx);
    let assignable = (content_w - gaps).max(0.0);
    let mut col_w = match &cols {
        Some(c) => distribute_columns(c, assignable),
        None => fixed_column_widths(&fixed_columns(&g, sx, decls.as_ref(), inputs, children), assignable),
    };
    let span_w = |g: &TableGrid, col_w: &[f64], k: &Input| -> f64 {
        let end = k.cell_col + k.cell_colspan; // `table_grid` validated the span against the column count
        col_w[k.cell_col..end].iter().sum::<f64>() + g.spacing_within(k.cell_col, end, sx)
    };
    // A column of `visibility: collapse` is sized as any other, and so are the rows by the cells in it: it is taken out of
    // what they came to, with its spacing, and the cells that span it are cut to what is left (CSS 2 §17.5.5).
    let uncut_grid_w = col_w.iter().sum::<f64>() + g.gaps(sx);
    let uncut = (!g.collapsed_columns.is_empty()).then(|| {
        let widths: Vec<f64> = g.rows.iter().flat_map(|&r| &children[r]).map(|&c| span_w(&g, &col_w, &inputs[c].get())).collect();
        g.collapse_columns(&mut col_w);
        widths
    });
    let (g, rows, row_group, captions) = (&g, &g.rows, &g.row_group, &g.captions);

    // Then each cell's subtree, at its COLUMN (span) width and with NO height imposed — what its content comes
    // to is what the rows are sized from below — in a fresh float context. The cell's own declared width does not
    // speak here: it already did, when the column was sized.
    // The table's own BORDER box is settled here — its columns and spacing decide it, and the rows cannot move
    // it — so the CAPTION, which spans that box, is laid out before the rows: the height it takes is height the
    // rows do NOT get (a table told to be 120 tall holds its caption inside that 120, as Chrome does).
    let sum_col: f64 = col_w.iter().sum();
    let grid_w = sum_col + g.gaps(sx);
    // With NO columns the tracks say nothing about the width: a populated table's columns have already shared
    // out whatever it was given (so `grid_w` carries it back), while an empty one keeps the width it resolved —
    // its declaration, or the box it was handed — floored by its caption.
    // (…and a caption spans the columns taken out as well: Firefox, and Chrome in a flex container or out of flow)
    let spanned_w = if captions.is_empty() { grid_w } else { uncut_grid_w };
    let table_w = if c_count == 0 { border_w.max(cap_floor) } else { (spanned_w + n.edges_x()).max(cap_floor) };
    // (…and its ratio makes its height of that one, its content past its `max-width` aside unless that is its `min-width`)
    let (least, most) = n.width_bounds();
    let n = declared.with_ratio_height(if n.content_bound(0) { table_w } else { clamp_min_max(table_w, least, most) });
    // A CELL's percentage edges resolve against THAT box's content — the cell's containing block, after the columns
    // have grown the table past a declared width they overflow — so they are resolved here, before any cell is laid
    // out. (Its column contribution is read off the
    // basis-less `decl_edges_x`, so the columns never asked for it.)
    // …and a relative cell's or row's percentage offsets against the ROW's width — the columns and the spacing between
    // them, not the spacing outside them — a row group's against the table's content box, which holds that too, and a
    // height that is none (Chrome and Firefox: `left: 10%` on a cell or a row of two 60px columns 10px apart in a 150px
    // content box moves it 13px, on its row group 15px; `top: 50%` nothing).
    let cells_w = n.content_w(table_w);
    // (…with NO column the row spans the table's content box: an empty `<tbody>` alone in a table is that wide.)
    let row_w = if c_count == 0 { cells_w } else { sum_col + g.spacing_within(0, c_count, sx) };
    let offset_in = |b: usize, across: f64| {
        let mut n = inputs[b].get();
        n.set_relative_insets(across, f64::NAN);
        inputs[b].set(n);
    };
    for (ri, &r) in rows.iter().enumerate() {
        offset_in(r, row_w);
        if let Some(g) = row_group[ri] {
            offset_in(g, cells_w);
        }
        for &c in &children[r] {
            let mut k = inputs[c].get();
            if k.out_of_flow == 0 {
                if k.has_percent_edges() {
                    k = k.with_percent_sizes(cells_w, f64::NAN);
                } else {
                    k.basis_w = cells_w;
                }
                k.set_relative_insets(row_w, f64::NAN);
                inputs[c].set(k);
            }
        }
    }
    // The caption is a block box laid out in that BORDER box, outside the table's own border+padding (§17.4
    // wrapper box): an auto width fills it (less its own horizontal margins, `resolve_width`), a declared one (a
    // `%` of it) is its own and may overflow it without growing the table, and a `%` height resolves against
    // nothing (Chrome keeps such a caption its content's height, whatever the table's). Its MARGINS resolve
    // against that border box too — the block it spans — which is why the measure comes after `table_w`.
    // …while a RELATIVE caption's percentage offset resolves against the table's own height where the table has one
    // yet — declared or imposed, its BORDER box; `auto` is none. (KNOWN GAP: Chrome resolves against the table's
    // CONTENT height after its min/max — 8.39 for a padded 100px table where this says 11.6, 10% of its border box;
    // pinned in the block spec.)
    let offset_h = if is_auto(n.height) {
        f64::NAN
    } else {
        let h = if n.border_box { n.height } else { n.height + n.edges_y() };
        if h > 0.0 { h } else { f64::NAN }
    };
    for &cap in captions {
        let mut k = inputs[cap].get().with_percent_sizes(table_w, f64::NAN);
        k.set_relative_insets(table_w, offset_h);
        inputs[cap].set(k);
        resolve_keyword_bounds(cap, table_w, inputs, runs, run_texts, grids, children, failed);
        let k = inputs[cap].get();
        // Its used width fills the wrapper, and is sized from its own content for ONE reason: an intrinsic-size
        // KEYWORD. Not for a vertical writing mode's auto width, and not for a `<button>` — both fill the
        // wrapper here, where `block_child_width` (every other block-level child's route) would shrink them, so
        // this is that function minus those two arms rather than a call to it.
        let room = (table_w - Input::m(k.ml) - Input::m(k.mr)).max(0.0);
        let cap_w = if k.width_kw == 0 {
            used_width(&k, room)
        } else {
            match intrinsic_widths(cap, inputs, runs, run_texts, grids, children) {
                Some((imin, imax)) => used_width(&k, keyword_width(k.width_kw, imin, imax, room, k.pct_edges_x())),
                None => return bail(failed),
            }
        };
        measure(cap, cap_w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0);
    }
    // What the wrapper stacks is each caption's MARGIN box (top margin + height + bottom margin), the
    // top ones above the grid and the bottom ones below it, each side in document order — so the vertical margins are
    // height the rows do not get.
    let (mut caption_top_h, mut caption_bottom_h) = (0.0f64, 0.0f64);
    for &cap in captions {
        *(if inputs[cap].get().caption_side == 1 { &mut caption_bottom_h } else { &mut caption_top_h }) += caption_height(cap, inputs, boxes);
    }
    let caption_h = caption_top_h + caption_bottom_h;

    // (…and the width each whose contents do not stand so is still to be laid out at, once its row has a height)
    let mut owed: Vec<Option<f64>> = Vec::new();
    for &r in rows {
        for &c in &children[r] {
            let cw = uncut.as_ref().map_or_else(|| span_w(g, &col_w, &inputs[c].get()), |widths| widths[owed.len()]);
            let (_, stands) = measure_box(c, cw, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed);
            owed.push((!stands).then_some(cw));
        }
    }

    // ROW heights (§17.5.3). A row is as tall as the tallest cell that does NOT span rows — each cell's own box,
    // its declared height already a floor (`height_is_floor`) and clamped by the min/max its record carries —
    // floored by what the row itself declared. A cell aligned on the BASELINE contributes differently: the row's
    // baseline is the deepest first-baseline among those cells, each then drops so its own baseline reaches it, and
    // the row must hold the lowest resulting cell bottom — so those are deferred until the row's baseline is known.
    // A cell that SPANS rows sizes none of them on its own: it joins its FIRST row's baseline group, and what the rows it
    // covers come up short of is shared among them once they all have a height (`grow_spanned_rows`).
    // A PERCENTAGE row height resolves against what the rows share out — the imposed content height less the
    // spacing around and between them — and only when that height is definite; the percentages are taken in
    // RENDER order (header, body, footer — the order the rows arrive in) and cannot overflow the basis (Chrome
    // squeezes a later one into what is left; a header's or a footer's it takes as nothing beside a body, Firefox in full).
    let to_content = |v: f64| if n.border_box { (v - n.edges_y()).max(0.0) } else { v };
    let imposed_h = {
        // A DECLARED height is the ROWS' to share, and the caption stacks on top of it (Chrome: 120 + 18 = 138);
        // one imposed from OUTSIDE is the WRAPPER's, so the caption comes out of it BEFORE this table's own
        // min/max-height — which are the rows' too (Chrome: a table stretched to 100 under `min-height: 150px`
        // gives its rows 150 and comes to 168).
        let declared = if is_auto(n.height) { 0.0 } else { to_content(n.height) };
        let declared = if n.height_from_outside { (declared - caption_h).max(0.0) } else { declared };
        let capped = if is_auto(n.max_h) { declared } else { declared.min(to_content(n.max_h)) };
        if is_auto(n.min_h) { capped } else { capped.max(to_content(n.min_h)) }
    };
    // (…which an empty row group takes a gap of, as a row does: Chrome and Firefox)
    let gaps = match imposed_h > 0.0 && sy > 0.0 {
        true => table_gaps(r_count + children[i].iter().filter(|&&g| inputs[g].get().display == DISPLAY_TABLE_ROW_GROUP && children[g].is_empty()).count(), sy),
        false => table_gaps(r_count, sy),
    };
    let row_pct_basis = if imposed_h > 0.0 { (imposed_h - gaps).max(0.0) } else { f64::NAN };
    let mut row_h = vec![0.0f64; r_count];
    let mut row_declared = vec![false; r_count]; // (…of the row's own, or a cell's in it)
    let mut row_baseline = vec![0.0f64; r_count];
    let mut spans: Vec<RowSpan> = Vec::new();
    let holds_flow = |c: usize| children[c].iter().any(|&k| inputs[k].get().out_of_flow == 0);
    // (…and what its percentage makes of the height the rows share, all of theirs no more than that)
    let mut row_target = vec![0.0f64; r_count];
    for (ri, &r) in rows.iter().enumerate() {
        let rn = inputs[r].get();
        let percentage = !is_auto(rn.row_pct) && !is_auto(row_pct_basis);
        if percentage {
            row_target[ri] = (rn.row_pct * row_pct_basis).min(row_pct_basis - row_target.iter().sum::<f64>()).max(0.0);
        }
        row_declared[ri] = percentage || !is_auto(rn.row_height);
        let mut h = if is_auto(rn.row_height) { 0.0 } else { rn.row_height };
        let mut baseline_cells: Vec<(usize, f64)> = Vec::new();
        for &c in &children[r] {
            let k = inputs[c].get();
            // A cell aligned on the baseline joins this row's group — a spanning one too, for the baseline alone.
            let base = cell_baseline(&k, &boxes[c], holds_flow(c));
            if let Some(b) = base {
                row_baseline[ri] = row_baseline[ri].max(b);
            }
            if k.cell_rowspan > 1 {
                spans.push(RowSpan { first: ri, count: k.cell_rowspan.min(r_count - ri), height: boxes[c].h });
                continue;
            }
            row_declared[ri] |= !is_auto(k.outer().decl_h);
            if let Some(base) = base {
                baseline_cells.push((c, base));
            } else {
                h = h.max(boxes[c].h);
            }
        }
        // …and now the baseline cells: each one's content drops by (row baseline − its own), and the row grows to
        // hold the lowest bottom that makes — a box floored taller than its content keeps that height either way.
        for (c, base) in baseline_cells {
            let nat = boxes[c].natural_h.unwrap_or(boxes[c].h);
            h = h.max(boxes[c].h).max((row_baseline[ri] - base) + nat);
        }
        row_h[ri] = h;
    }
    grow_spanned_rows(&mut spans, &mut row_h, &row_declared, sy);
    // What the rows leave of that height goes to the percentages first, by what each falls short of its own (Chrome: two of
    // 80% over a 10px row in 200px are 151.66 and 38.33 — Firefox fills them in order).
    let short: Vec<f64> = row_target.iter().zip(&row_h).map(|(target, h)| (target - h).max(0.0)).collect();
    let wanted: f64 = short.iter().sum();
    if wanted > 0.0 {
        let share = ((row_pct_basis - row_h.iter().sum::<f64>()).max(0.0) / wanted).min(1.0);
        row_h.iter_mut().zip(short).for_each(|(h, short)| *h += short * share);
    }

    // A declared table height TALLER than the grid is shared out over the rows — a click aimed at the visible
    // bottom of a cell has to land inside it. The surplus goes to the BODY group's AUTO rows in proportion to
    // their content (Chrome: rows of 10 and 30 in a 100px table become 25 and 75, and a declared-height row keeps
    // its height and takes none); a header / footer row is held at its natural height. Failing any body auto row
    // it goes to the body's declared rows, then to any auto row, then to every row by height.
    if imposed_h > 0.0 {
        let grid_h: f64 = row_h.iter().sum::<f64>() + gaps;
        let room = imposed_h - grid_h;
        if room > 0.0 {
            let body: Vec<usize> = (0..r_count).filter(|&i| inputs[rows[i]].get().row_rank == 1).collect();
            let body_autos: Vec<usize> = body.iter().copied().filter(|&i| !row_declared[i]).collect();
            let autos: Vec<usize> = (0..r_count).filter(|&i| !row_declared[i]).collect();
            let targets = if !body_autos.is_empty() {
                body_autos
            } else if !body.is_empty() {
                body
            } else if !autos.is_empty() {
                autos
            } else {
                (0..r_count).collect()
            };
            let weight: f64 = targets.iter().map(|&i| row_h[i]).sum();
            for &i in &targets {
                row_h[i] += if weight > 0.0 { room * (row_h[i] / weight) } else { room / targets.len() as f64 };
            }
        }
    }

    // border-collapse:collapse (§17.6.2) needs no special frame here: the walk folds each shared edge into
    // one border split between the two cells, and the table's OWN border (`n.bl`/`n.bt`/`n.br`/`n.bb`) is
    // already the outer half of its rim cells' collapsed borders, with no padding. So a collapse table
    // self-sizes from its tracks + edges exactly like a separate one — only with border-spacing 0 and the
    // halved borders on its records.
    // The table (WRAPPER) SELF-sizes from its grid tracks + spacing plus its own edges (`table_w`, settled with
    // the columns above) and stacks the caption with the grid: the `<table>` box is the WRAPPER, a
    // caption-side:top caption offsetting the whole grid down by its height and a bottom one sitting below it.
    let sum_row: f64 = row_h.iter().sum();
    // …and an imposed height with NO rows to share it out still makes the grid region that tall (the
    // distribution above had no target to give it to). It is live for a POPULATED table too, where the rows
    // have already been grown to fill it — to within the ulp the per-row `room * (row_h[i] / weight)` shares
    // come to — where the floor makes the grid EXACTLY the imposed height.
    let grid_h = (sum_row + table_gaps(r_count, sy)).max(imposed_h);
    // …and the rows of `visibility: collapse`, sized as any others, are taken out of that, each with its spacing.
    let uncut_h = (!g.collapsed_rows.is_empty()).then(|| row_h.clone());
    let mut taken_h = 0.0;
    for ri in (0..r_count).filter(|&ri| g.row_collapsed(ri)) {
        taken_h += std::mem::take(&mut row_h[ri]) + sy;
    }
    let grid_h = grid_h - taken_h;
    // (…how tall the rows a cell spans are, at these heights)
    let span_h = |row_h: &[f64], ri: usize, spanned: usize, collapsed: usize| {
        row_h[ri..ri + spanned].iter().sum::<f64>() + spanned.saturating_sub(collapsed + 1) as f64 * sy
    };
    let last_shown = |rows: std::ops::Range<usize>| rows.rev().find(|&ri| !g.row_collapsed(ri));
    let content_left = n.bl + n.pl;
    let content_top = n.bt + n.pt + caption_top_h;

    // Prefix sums (table-relative): a track's start is one border-spacing in, plus every earlier track + its
    // trailing spacing.
    let mut col_x = vec![0.0f64; c_count];
    // (…at the inline start of a table its caption holds as wide as it was)
    let mut acc = content_left + sx + if n.rtl != 0 { spanned_w - grid_w } else { 0.0 };
    for ci in 0..c_count {
        col_x[ci] = acc;
        acc += if g.merged[ci] { 0.0 } else { col_w[ci] + sx };
    }
    let mut row_top = vec![0.0f64; r_count];
    let mut accy = content_top + sy;
    for ri in 0..r_count {
        row_top[ri] = accy;
        accy += if g.row_collapsed(ri) { 0.0 } else { row_h[ri] + sy };
    }
    let row_x = if c_count == 0 { content_left } else { col_x[0] };

    boxes[i].nid = n.nid;
    boxes[i].w = table_w;
    boxes[i].taken_out = [uncut_grid_w - spanned_w, 0.0];
    boxes[i].h = grid_h + caption_h + n.edges_y();

    // Place the caption's MARGIN box at the table WRAPPER's border box (§17.4) — OUTSIDE the table's own
    // border+padding: a top caption at the wrapper's top edge (the grid is offset DOWN past it, via content_top),
    // a bottom one just below the table's bottom padding+border, each inset by its own top margin, and across it as a block
    // child is anywhere else (§10.3.3). Its Phase-A subtree follows through `place`.
    let (mut top_y, mut bottom_y) = (0.0, content_top + grid_h + n.pb + n.bb);
    for &cap in captions {
        let k = inputs[cap].get();
        let y = if k.caption_side == 1 { &mut bottom_y } else { &mut top_y };
        boxes[cap].place_across(block_child_across(&n, &k, 0.0, boxes[i].w, boxes[cap].w));
        boxes[cap].y = *y + Input::m(k.mt);
        *y += Input::m(k.mt) + boxes[cap].h + Input::m(k.mb);
    }

    // Row-group boxes (relative to the table): span their rows across the full row width — and, in the same
    // walk of the table's children, its OUT-OF-FLOW ones (§9.7 / §4.1). The walk gathers every one of those —
    // written in the table, in a row group or in a ROW — under the TABLE record, because they all take their
    // static position at the GRID's top-left corner, past a top caption and inside the table's own
    // border+padding. None of them advances the flow or sizes a track; `place_out_of_flow` sizes and positions
    // the rest from that corner.
    // (One walk rather than two: a table with bare rows has every row in this list, so a second pass would be
    // an O(rows) scan per layout for a feature almost no table has — block flow gates the same loop behind a
    // bit and the grid folds it into a loop it was running anyway.)
    for &ch in &children[i] {
        let cn = inputs[ch].get();
        if cn.out_of_flow != 0 {
            boxes[ch].x = content_left;
            boxes[ch].y = content_top;
            continue;
        }
        // (…and its columns, each as wide as the ones it spans and as tall as the rows)
        if cn.display == DISPLAY_TABLE_COLUMN {
            let (from, to) = (cn.cell_col, cn.cell_col + cn.cell_colspan);
            let x = col_x[from];
            boxes[ch].w = col_w[from..to].iter().sum::<f64>() + g.spacing_within(from, to, sx);
            boxes[ch].x = if n.rtl != 0 { 2.0 * row_x + row_w - x - boxes[ch].w } else { x };
            boxes[ch].y = content_top + if r_count > 0 { sy } else { 0.0 };
            boxes[ch].h = last_shown(0..r_count).map_or(0.0, |last| row_top[last] + row_h[last] - row_top[0]);
            continue;
        }
        if cn.display != DISPLAY_TABLE_ROW_GROUP {
            continue;
        }
        let mut first = None;
        let mut last = 0usize;
        for ri in 0..r_count {
            if row_group[ri] == Some(ch) {
                if first.is_none() {
                    first = Some(ri);
                }
                last = ri;
            }
        }
        boxes[ch].nid = inputs[ch].get().nid;
        boxes[ch].x = row_x;
        boxes[ch].w = row_w;
        if let Some(f) = first {
            boxes[ch].y = row_top[f];
            boxes[ch].h = last_shown(f..last + 1).map_or(0.0, |last| row_top[last] + row_h[last] - row_top[f]);
        } else {
            // An EMPTY group (a `<tbody>` with no rows — Discourse's topic list) is a zero-height box under the row
            // before it, at the grid's top before them all (Chrome; Firefox spaces it as a row of its own).
            boxes[ch].y = cn.cell_col.checked_sub(1).map_or(content_top, |above| row_top[above] + row_h[above]);
            boxes[ch].h = 0.0;
        }
    }

    // §17.5.3 PASS 2. A cell is a definite containing block for its percentage-height descendants only when its
    // own height is definite — and they resolve against its USED height, which is the ROW's and is known only
    // now. So such a cell was laid out INDEFINITELY above, with those descendants treated as auto so they could
    // not inflate it, and is laid out again here at the final height.
    //
    // Which cells: one holding a percentage-height descendant (`cell_pct_h_child`, the walk's answer) AND
    // either a definite height of its own or a table height imposed from somewhere — a row that is merely
    // TALLER because a sibling cell is does NOT make it definite, which is why `imposed_h` is asked here and
    // not just `h > content_h` (…and not the one its flex line, column or grid area gives a table that declares none:
    // Chrome's and Firefox's `height: 100%` in one is 0). Its height is then definite if it declared one, or if the row stretched it past
    // its own content; an auto-height cell whose own CONTENT drives the row stays INDEFINITE, and re-laying
    // that one reproduces the first pass exactly — same box, same floor — so only the definite ones are
    // measured again.
    let stretched = n.height_from_outside && is_auto(inputs[i].get().height);
    let mut owed = owed.into_iter();
    for (ri, &r) in rows.iter().enumerate() {
        for &c in &children[r] {
            let k = inputs[c].get();
            let owed = owed.next().flatten();
            let h = span_h(uncut_h.as_ref().unwrap_or(&row_h), ri, k.cell_rowspan, 0);
            let content_h = boxes[c].natural_h.unwrap_or(boxes[c].h);
            let definite = if is_auto(k.height) { imposed_h > 0.0 && !stretched && h > content_h + 0.01 } else { h > 0.0 };
            if k.cell_pct_h_child && definite {
                measure(c, boxes[c].w, h, inputs, runs, run_texts, grids, children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0);
            } else if k.orthogonal && h > boxes[c].h + 0.01 {
                // (…one orthogonal to its table fills the row with its lines: Chrome, Firefox)
                measure(c, owed.unwrap_or(boxes[c].w), h, inputs, runs, run_texts, grids, children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0);
            } else if let Some(w) = owed {
                measure(c, w, f64::NAN, inputs, runs, run_texts, grids, children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0);
            }
        }
    }

    // Row boxes (relative to their parent: the group box, else the table) + cell positions (relative to the
    // row). A cell FILLS the rows it spans — that box, not its content's, is what a click has to land in — and
    // its content then sits within it per `vertical-align` (§17.5.3): `baseline` drops it so the cell's own first
    // baseline meets the row's, `middle` / `bottom` take half / all of the slack the row is taller than the
    // content by (the content's NATURAL height, not the floored box — a `middle` cell whose declared height
    // already exceeds its content still centres that content). The box stays at the row top either way, so the
    // shift moves the cell's own children (their subtrees follow through `place`).
    let mut table_baselines = None;
    let held = |edges: Option<[f64; 2]>, [top, bottom]: [f64; 2]| Some(edges.map_or([top, bottom], |[highest, lowest]| [highest.min(top), lowest.max(bottom)]));
    // (…the content edges of the cells that span down to the last row, of which it may have none of its own)
    let mut reaching = None;
    for (ri, &r) in rows.iter().enumerate() {
        let (gx, gy) = match row_group[ri] {
            Some(g) => (boxes[g].x, boxes[g].y),
            None => (0.0, 0.0),
        };
        boxes[r].nid = inputs[r].get().nid;
        boxes[r].x = row_x - gx;
        boxes[r].y = row_top[ri] - gy;
        boxes[r].w = row_w;
        boxes[r].h = row_h[ri];
        let (mut aligned, mut content, mut spanning) = (false, None, None);
        for &c in &children[r] {
            let k = inputs[c].get();
            let (col, rs) = (k.cell_col, k.cell_rowspan);
            let content_h = boxes[c].natural_h.unwrap_or(boxes[c].h);
            // (…one that starts in a collapsed row none of it: Chrome and Firefox)
            let h = if g.row_collapsed(ri) { 0.0 } else { span_h(&row_h, ri, rs, (ri..ri + rs).filter(|&ri| g.row_collapsed(ri)).count()) };
            // (…a cell across what collapsed cut to what is left of it: "the space normally taken up by the row or
            // column [is] made available", and "contents of spanned rows and columns that intersect the collapsed" are
            // clipped)
            if g.cut(ri, &k) {
                boxes[c].w = span_w(g, &col_w, &k);
                boxes[c].clip |= CLIP_X | CLIP_Y;
            }
            let base = cell_baseline(&k, &boxes[c], holds_flow(c));
            let shift = match k.cell_valign {
                0 => base.map_or(0.0, |base| (row_baseline[ri] - base).max(0.0)),
                _ if k.orthogonal => 0.0,
                _ => cell_shift(&k, h - content_h),
            };
            boxes[c].h = h;
            // The cell's position within the row (relative to it). An rtl table (r2) MIRRORS its columns —
            // column 0 is rightmost — so the cell's box is reflected within the row width: rel = row_w - ltr_rel
            // - cell_width (a colspan reflects by its own spanned width; the row / group / table boxes span the
            // whole grid and are direction-agnostic).
            let ltr_rel = col_x[col] - row_x;
            boxes[c].x = if n.rtl != 0 { row_w - ltr_rel - boxes[c].w } else { ltr_rel };
            boxes[c].y = 0.0;
            aligned |= base.is_some();
            let outer = k.outer();
            let edges = [outer.pt + outer.bt, h - outer.pb - outer.bb];
            if rs == 1 {
                content = held(content, edges);
            } else {
                spanning = held(spanning, edges);
                if ri + rs == r_count {
                    reaching = held(reaching, edges.map(|e| row_top[ri] + e));
                }
            }
            if shift > 0.0 {
                shift_contents(c, shift, inputs, children, boxes);
                contents_moved(c);
            }
        }
        // …and the ROW's baseline (CSS Box Alignment 3 §9.1): the one its baseline-aligned cells share, else the one
        // synthesized from the highest and the lowest content edges of its cells — the lowest, as Chrome and Firefox have
        // it, whatever text they hold: a row of the UA's `middle` cells has no baseline of text — those of one that spans
        // rows only where all its cells do — else, for a row of none, its top.
        let content = content.or(spanning).or(reaching.filter(|_| ri + 1 == r_count).map(|edges| edges.map(|e| e - row_top[ri])));
        let baseline = row_top[ri] + if g.row_collapsed(ri) { 0.0 } else if aligned { row_baseline[ri] } else { content.map_or(0.0, |edges| n.synthesized_baseline(edges)) };
        table_baselines = Some((table_baselines.map_or(baseline, |(first, _)| first), baseline));
    }

    // A table's OWN baselines, its first and its last row's, in its border box — read by a flex line, a baseline-aligned cell
    // and, its first (CSS 2.1 §10.8.1), the line an `inline-table` is on. One of no row has none.
    boxes[i].first_baseline = table_baselines.map(|(first, _)| first);
    boxes[i].last_baseline = table_baselines.map(|(_, last)| last);
    boxes[i].inline_block_baseline = boxes[i].first_baseline;

    let top = CMargin::of(Input::m(n.mt));
    MInfo::apart(top, CMargin::of(Input::m(n.mb)))
}

// A box's (min-content, max-content) BORDER-box widths — CSS Sizing 3's intrinsic contribution, on the record tree. A
// declared width pins both (border-box per `box-sizing`); a text block measures its inline content (`text_intrinsic`);
// a block container is as wide as its widest child's margin box, for min and max alike; a flex container stacks its
// items along its main axis (`flex_intrinsic_widths`); a TABLE runs its own column algorithm (`table_intrinsic_widths`,
// which answers a border box, unclamped); then the box's own edges add on and its min/max-width clamp the contribution
// (border-box per `box-sizing`, min winning over max). EVERY figure read is the record's DECLARED, BASIS-LESS one — the
// sizes in `decl_*`, the horizontal edges in `decl_edges_x` / `decl_margin_x` — because a percentage resolves against
// nothing in an intrinsic measure (CSS Sizing 3), never the used box a parent may have written nor the cbW-resolved
// edges a laid-out box uses. Floats pack on a line inside a block container as inline boxes would. `None` for what
// isn't measured: an unmodelled run. `intrinsic_widths` is a pure function of the RECORD TREE's DECLARED sizing, which
// no pass ever changes, and of the one size a parent resolves for the question: the box's own HEIGHT, which a ratio takes a
// width from (`content_intrinsic` the percentage ones, `Held::cross` and `grid.rs` `in_area` a stretch or an area; nothing
// under it touches `boxes` or `failed`) — so within one pass each node's answer is asked once a height and kept. The USED
// heights a layout before the question left in the records are none of it: each measure writes its children's anew.
// Without the memo every shrink-to-fit route re-walks the whole subtree under it, and since `writing-mode` INHERITS, a
// vertical page asks for EVERY nested block: the walk goes O(nodes × depth) (measured: 80 records nested 48 deep took
// 80 ms, against 17 ms for the same tree with declared widths, and it scaled with DEPTH — 20 / 35 / 79 ms at depth 12 /
// 24 / 48).
//
// The memo exists only FOR the duration of a pass (`IwMemo::install`, dropped when `layout_block` returns or
// unwinds), which is what makes "the tree cannot change under it" true rather than hopeful — a direct caller
// outside a pass (the unit tests, which mutate their fixtures between asks) memoizes nothing.
//
// The FIRST height a node is asked at is all but always the only one: its answer sits in the node's own slot, and one at
// another height in the map beside them.
type Widths = Option<(f64, f64)>;
struct IwAnswers {
    first: Vec<Option<(u64, Widths)>>,
    others: rustc_hash::FxHashMap<(usize, u64), Widths>,
}
thread_local! {
    static IW_MEMO: std::cell::RefCell<Option<IwAnswers>> = const { std::cell::RefCell::new(None) };
}
// The guard PARKS whatever memo was installed and restores it on the way out, so a pass nested inside another
// gets a memo of its own size rather than reading the outer pass's answers at its own indices. (No path nests
// today, which is exactly why the invariant belongs in the guard.)
struct IwMemo(Option<IwAnswers>);
impl IwMemo {
    fn install(len: usize) -> Self {
        IwMemo(IW_MEMO.with(|m| m.borrow_mut().replace(IwAnswers { first: vec![None; len], others: Default::default() })))
    }
    // The height a record is asked at, its bounds with it — a group's the one it hands its items, a subgrid's the tracks it is
    // handed — and whether its first line is a `::first-line`'s (`ruby::Pass::on_any_line`), in one figure.
    fn key(n: &Input) -> u64 {
        let mix = |h: u64, v: u64| (h ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(31);
        [n.height.to_bits(), n.min_h.to_bits(), n.max_h.to_bits(), n.item_auto_height as u64, n.group_pct_h.to_bits(), n.past_h.to_bits(), n.subgrid_tracks, u64::from(n.first_line)].into_iter().fold(0, mix)
    }
}
impl Drop for IwMemo {
    fn drop(&mut self) {
        IW_MEMO.with(|m| *m.borrow_mut() = self.0.take());
    }
}
// The intrinsic widths box `i` contributes to its parent's (`frame_widths`), or — an orthogonal flow root — its block size
// (`orthogonal_contribution`), which is what its parent's inline axis runs along.
fn intrinsic_widths(i: usize, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Widths {
    if inputs[i].get().orthogonal {
        return orthogonal_contribution(i, inputs, runs, run_texts, grids, children);
    }
    frame_widths(i, inputs, runs, run_texts, grids, children)
}
// …box `i`'s intrinsic widths in its own frame: its min-content and max-content inline sizes.
fn frame_widths(i: usize, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Widths {
    let n = inputs[i].get();
    // (…a ruby's own by whether its parts' first lines are a `::first-line`'s)
    let styled = n.display == DISPLAY_RUBY && children[i].iter().any(|&part| inputs[part].get().first_line);
    remembered_widths(i, IwMemo::key(&n).wrapping_add(if styled { 9 } else { 0 }), || intrinsic_widths_of(i, inputs, runs, run_texts, grids, children))
}
// …`answer`'s, asked once a pass for each `key`.
fn remembered_widths(i: usize, key: u64, answer: impl FnOnce() -> Widths) -> Widths {
    // The borrow is taken and released around the recursion, never across it (`intrinsic_widths_of` recurses
    // back in here). An answer may be `None`: a subtree the measure does not model is asked about as often as a
    // measurable one.
    let hit = IW_MEMO.with(|m| {
        let m = m.borrow();
        let m = m.as_ref()?;
        match m.first.get(i).copied().flatten()? {
            (k, answer) if k == key => Some(answer),
            _ => m.others.get(&(i, key)).copied(),
        }
    });
    if let Some(answer) = hit {
        return answer;
    }
    let answer = on_deep_stack(answer);
    IW_MEMO.with(|m| {
        if let Some(m) = m.borrow_mut().as_mut() {
            match m.first.get_mut(i) {
                Some(slot @ None) => *slot = Some((key, answer)),
                _ => {
                    m.others.insert((i, key), answer);
                }
            }
        }
    });
    answer
}
fn intrinsic_widths_of(i: usize, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Option<(f64, f64)> {
    let n = inputs[i].get();
    let extra = n.decl_edges_x;
    let (inner_min, inner_max) = if !is_auto(n.decl_w) {
        let w = if n.decl_border_box { (n.decl_w - extra).max(0.0) } else { n.decl_w };
        // (…a table's columns are no narrower than their content for it, but where `table-layout: fixed` asks it of none)
        let w = w.max(table_least(i, &n, inputs, runs, run_texts, grids, children)? - extra);
        (w, w)
    } else if let Some(w) = Some(&n).filter(|n| n.replaced).and_then(|n| replaced_own_width(n, None)) {
        let w = (w - n.edges_x()).max(0.0);
        (w, w)
    } else if n.display == DISPLAY_TABLE {
        // A table brings its own algorithm for the same question, and its rows are not blocks to be measured one
        // at a time. That answer is already a BORDER-box figure (the frame included), so it takes no edges; its
        // min / max-width bound it as another box's do, but to no less than its columns need. Its ratio makes its width
        // of a height it declares, or of its `min-height`, as another box's does, and its `max-width` holds that one.
        let (min, max) = table_intrinsic_widths(i, inputs, runs, run_texts, grids, children)?;
        let to_border = |v: f64| if n.decl_border_box { v } else { v + extra };
        let widest = if is_auto(n.decl_max_w) { f64::INFINITY } else { to_border(n.decl_max_w) };
        let narrowest = if is_auto(n.decl_min_w) { 0.0 } else { to_border(n.decl_min_w) };
        let (min, max) = match ratio_width(&n) {
            Some(w) => (min.max(w.min(widest)), min.max(w.min(widest))),
            None => {
                let least = height_bound_width(&n, n.min_h).map_or(0.0, |w| w.min(widest));
                let most = height_bound_width(&n, n.max_h).unwrap_or(f64::INFINITY).max(min);
                (min.max(least), max.min(most).max(least))
            }
        };
        let (min, max) = pinned(n.width_kw, (min.max(narrowest), max.min(widest).max(min).max(narrowest)));
        return if n.bound_kw == [0; 2] { Some((min, max)) } else { within_bounds(i, &n, (min, max), inputs, runs, run_texts, grids, children) };
    } else {
        content_intrinsic(i, inputs, runs, run_texts, grids, children)?
    };
    // …and a box whose preferred aspect ratio transfers a definite height across (`ratio_width`) contributes that width
    // — floored at its content's min-content where its `min-width` is `auto` and it shows its overflow, the automatic
    // minimum (CSS Sizing 4 §4.3): Chrome's `height: 100px; aspect-ratio: 1/2; min-width: 0` flex item is 50 wide.
    let (inner_min, inner_max) = match ratio_width(&n).filter(|_| !n.replaced && is_auto(n.decl_w)) {
        Some(border_w) => {
            let floor = if is_auto(n.min_w) && !n.scroll_container() && n.bound_kw == [0; 2] { inner_min } else { 0.0 };
            let transferred = (border_w - n.edges_x()).max(floor);
            (transferred, transferred)
        }
        // (…and the `min-height` and `max-height` of one whose height is its own are bounds across too, CSS Sizing 4 §4.4: an
        // empty `min-height: 20px; aspect-ratio: 1` float is 20 x 20, one of a `max-height: 50px` no wider than 50 whatever
        // is in it)
        None => {
            let bounded = |inner: f64| within_height_bounds(&n, inner + n.edges_x()) - n.edges_x();
            (bounded(inner_min), bounded(inner_max))
        }
    };
    let inner_min = if n.compressible[0] { compressed_width(&n, inner_min) } else { inner_min };
    let (inner_min, inner_max) = pinned(n.width_kw, (inner_min, inner_max));
    within_bounds(i, &n, (inner_min + extra, inner_max + extra), inputs, runs, run_texts, grids, children)
}
// `width: min-content` / `max-content` PIN a box to that one figure (CSS Sizing 3 §5) — it asks for the same width whatever
// room it is offered, so both of an ancestor's figures see it; `fit-content` leaves the range, and the room decides between
// them. (A keyword is basis-independent, so the same bit that resolved the used width answers here.)
fn pinned(width_kw: u8, (min, max): (f64, f64)) -> (f64, f64) {
    match width_kw {
        1 => (min, min),
        2 => (max, max),
        _ => (min, max),
    }
}
// The OUTER contributions `(min, max)` of box `i`, clamped by its own min/max-width (CSS Sizing 3 §5.1) in its box-sizing
// model — a keyword's being the box's own two figures, `fit-content` the one that is asked
// — as `n` has them, its record in its own frame or, for its contribution to its parent, that one's way round.
fn within_bounds(i: usize, n: &Input, (min, max): (f64, f64), inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Widths {
    let to_border = |v: f64| if is_auto(v) || n.decl_border_box { v } else { v + n.decl_edges_x };
    let declared = [n.decl_min_w, n.decl_max_w].map(|v| [to_border(v); 2]);
    // (…no bound across an orthogonal flow root, whose contribution is its one block size, whichever of its content's it is
    // asked — and where a ratio makes its width of a height, both are that one)
    let [least, most] = if inputs[i].get().orthogonal != n.orthogonal || !(n.content_bound(0) || n.content_bound(1)) {
        declared
    } else {
        let (min, max) = match ratio_width(n).filter(|_| !n.replaced) {
            Some(w) => [w - n.edges_x() + n.decl_edges_x; 2].into(),
            None => own_widths(i, 0, inputs, runs, run_texts, grids, children)?,
        };
        // (…a `stretch` one is as `auto` and `none` are to the box's own sizes: CSS Sizing 4 §3.1)
        [0, 1].map(|k| match n.bound_kw[k] {
            1 => [min; 2],
            2 => [max; 2],
            3 => [min, max],
            _ => declared[k],
        })
    };
    let most = if most.iter().all(|&m| is_auto(m)) {
        most
    } else {
        let floor = table_least(i, n, inputs, runs, run_texts, grids, children)?;
        // (…nor less than its edges, whatever `box-sizing` counts in it)
        most.map(|m| m.max(floor).max(n.decl_edges_x))
    };
    Some((clamp_min_max(min, least[0], most[0]), clamp_min_max(max, least[1], most[1])))
}
// The border-box width box `i` keeps whatever width, `max-width` or `flex-basis` it declares, `n` its record as in
// `within_bounds`: a table's, its columns' — but of a fixed one, which asks its content of none for the width it declares —
// and nothing for any other box.
fn table_least(i: usize, n: &Input, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Option<f64> {
    if n.display != DISPLAY_TABLE || inputs[i].get().orthogonal || (n.table_fixed && !is_auto(n.decl_w)) {
        return Some(0.0);
    }
    Some(table_intrinsic_widths(i, inputs, runs, run_texts, grids, children)?.0)
}
// What a keyword `min-width` or `max-width` of box `i` is of: the widths it would have were it to declare none, or `width_kw`.
fn own_widths(i: usize, width_kw: u8, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Widths {
    let n = inputs[i].get().undeclared(width_kw);
    let mut held = Held::new(inputs);
    held.hold(i, n);
    // (…apart from the answers of the record as it is)
    remembered_widths(i, IwMemo::key(&n).wrapping_add(1 + width_kw as u64), || intrinsic_widths_of(i, inputs, runs, run_texts, grids, children))
}
// …of item `c` of a flex row, as the row reads it: an orthogonal one's are its block size, and those of a table that may be
// a fixed one its columns' as it is, which the width it declares makes fixed and the keyword of a `flex-basis` does not.
fn undeclared_widths(c: usize, width_kw: u8, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Widths {
    let n = inputs[c].get();
    if n.display == DISPLAY_TABLE && n.table_fixed && !n.orthogonal {
        return table_intrinsic_widths(c, inputs, runs, run_texts, grids, children);
    }
    if !n.orthogonal {
        return own_widths(c, width_kw, inputs, runs, run_texts, grids, children);
    }
    let mut held = Held::new(inputs);
    held.hold(c, inputs[c].get().through_outer(|o| o.undeclared(0)));
    let n = inputs[c].get();
    // (…once for the inline size it has, which is its own frame's width and the room for it)
    let key = IwMemo::key(&n.outer()) ^ n.orth_room.to_bits().rotate_left(17);
    remembered_widths(c, key.wrapping_add(6), || orthogonal_contribution(c, inputs, runs, run_texts, grids, children))
}
// A box's keyword `min-width` and `max-width` in a containing block that leaves it `room`, written into its record as a
// length's are.
fn resolve_keyword_bounds(c: usize, room: f64, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>], failed: &Cell<bool>) {
    let n = inputs[c].get();
    if n.bound_kw == [0; 2] {
        return;
    }
    // (…its own widths asked only of a content keyword: `stretch` is of the room alone, and asking costs a pass of the
    // subtree of its own)
    // (…and both the one its ratio makes of its height, where it does: `within_bounds`)
    let own = if !(n.content_bound(0) || n.content_bound(1)) {
        Some((f64::NAN, f64::NAN))
    } else if let Some(w) = ratio_width(&n).filter(|_| !n.replaced) {
        Some((w - n.pct_edges_x(), w - n.pct_edges_x()))
    } else {
        own_widths(c, 0, inputs, runs, run_texts, grids, children)
    };
    let Some((min, max)) = own else { return failed.set(true) };
    // (…an orthogonal flow root's inline sizes of the inline space it has, its margins along that axis the parent's
    // vertical ones, CSS Writing Modes 4 §7.3.1)
    let room = if n.orthogonal { n.orthogonal_room(n.orth_room) - Input::m(n.mt) - Input::m(n.mb) } else { room - Input::m(n.ml) - Input::m(n.mr) };
    let room = room.max(0.0);
    let bound = |kw: u8, declared: f64| {
        if kw == 0 {
            return declared;
        }
        let w = keyword_width(kw, min, max, room, n.pct_edges_x());
        if n.border_box { w } else { (w - n.edges_x()).max(0.0) }
    };
    inputs[c].set(Input { min_w: bound(n.bound_kw[0], n.min_w), max_w: bound(n.bound_kw[1], n.max_w), ..n });
}

// The min-content width of a COMPRESSIBLE replaced box (`Input::compressible`), in content: its percentage size against zero,
// its `min-height` through its ratio at least (CSS Sizing 3 §5.2.1) — `own` where only its `max-width` is a percentage.
// Chrome and Firefox: a `width: 100%` input in a `width: 50px` cell leaves the cell 52 wide, a `width: 300px; max-width:
// 100%` image shrinks a float to its 100px room.
fn compressed_width(n: &Input, own: f64) -> f64 {
    let at_zero = |k: usize| {
        let v = bounded(n.pct_px[k], n.pct_math[k], 0.0).max(0.0);
        if n.border_box { (v - n.edges_x()).max(0.0) } else { v }
    };
    let width = if n.pct_size(0) { at_zero(0) } else { own };
    let width = if n.pct_size(3) { width.min(at_zero(3)) } else { width };
    if n.ratio && n.min_h > 0.0 {
        let across = Input { width: f64::NAN, min_w: f64::NAN, max_w: f64::NAN, height: n.min_h, max_h: f64::NAN, ..*n };
        return width.max(replaced_box(&across, 0.0).0 - n.edges_x());
    }
    width
}
// …and its min-content HEIGHT, the same down: its percentage height and max-height against zero, its `min-width` through its
// ratio at least — what is left of a `height: 100%` input in a column a sibling fills (Chrome and Firefox: as tall as the room
// that leaves, not its length).
fn compressed_height(n: &Input, own: f64) -> f64 {
    let at_zero = |k: usize| {
        let v = bounded(n.pct_px[k], n.pct_math[k], 0.0).max(0.0);
        if n.border_box { (v - n.edges_y()).max(0.0) } else { v }
    };
    let height = if n.pct_size(1) { at_zero(1) } else { own };
    let height = if n.pct_size(5) { height.min(at_zero(5)) } else { height };
    if n.ratio && n.min_w > 0.0 {
        let across = Input { height: f64::NAN, min_h: f64::NAN, max_h: f64::NAN, width: n.min_w, max_w: f64::NAN, ..*n };
        return height.max(replaced_box(&across, 0.0).1 - n.edges_y());
    }
    height
}

// The floats packed beside one line of a max-content measure, as wide together on each side of it.
#[derive(Default)]
struct PackedFloats {
    left: f64,
    right: f64,
}
impl PackedFloats {
    fn width(&self) -> f64 {
        self.left + self.right
    }
    // One of side `side`, its margin box `width` wide. (…one its margins pull out of the line takes nothing from it: Chrome,
    // Firefox)
    fn add(&mut self, side: u8, width: f64) {
        *(if side == FLOAT_RIGHT { &mut self.right } else { &mut self.left }) += width.max(0.0);
    }
    // A box with `clear` goes below those of its side(s).
    fn clear(&mut self, clear: u8) {
        if clear == CLEAR_BOTH || clear == FLOAT_LEFT {
            self.left = 0.0;
        }
        if clear == CLEAR_BOTH || clear == FLOAT_RIGHT {
            self.right = 0.0;
        }
    }
}

// What a box CONTAINS, as (min-content, max-content) content widths: a text block's inline content
// (`text_intrinsic`); a grid's tracks; a flex container's items along its main axis (`flex_intrinsic_widths`);
// a block container's children, each contributing its margin box (a float packs on a line, a block-level child
// ends it). No declared width, no edges, no clamp: those are `intrinsic_widths`' business.
fn content_intrinsic(i: usize, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Option<(f64, f64)> {
    let n = inputs[i].get();
    // (…no size of its contents' under size containment)
    if !is_auto(n.contain_size[0]) {
        return Some((n.contain_size[0], n.contain_size[0]));
    }
    // (…a percentage height in it of a definite one resolved, as its layout will resolve it — the one percentage an
    // intrinsic width reads, through a ratio: Chrome's `height: 100%` logo of 100x50 is 80 wide in a 40px-tall float, and so
    // is the float — and one of none `auto` again, whatever a layout before this question resolved it to)
    let pct_h_basis = if n.anon_group {
        n.group_pct_h
    } else if n.cell_pct_h_child || n.display == DISPLAY_GRID {
        f64::NAN
    } else {
        n.definite_content_h().unwrap_or(f64::NAN)
    };
    // (…a grid's items of their areas, which its own sizing tells them, but for a legend, no item: `lay_legend`)
    let by_area = |k: &Input| n.display == DISPLAY_GRID && k.out_of_flow != OOF_LEGEND;
    let height_for = |k: &Input| if k.out_of_flow == OOF_LEGEND { n.percentage_h() } else { pct_h_basis };
    let mut held = Held::new(inputs);
    for &c in &children[i] {
        let k = inputs[c].get();
        if k.anon_group && !(k.group_pct_h.bit_eq(&pct_h_basis) && k.past_h.bit_eq(&n.past_h)) {
            held.hold(c, Input { group_pct_h: pct_h_basis, past_h: n.past_h, ..k });
        } else if k.placed_after() {
            continue;
        } else if k.orthogonal && !by_area(&k) {
            held.hold(c, k.with_inline_room(n.block_room(height_for(&k))));
        } else if k.pct_h_decl {
            let height = height_for(&k);
            let mut told = k.with_percent_heights(height, if n.display == DISPLAY_FLEX && !n.flex_main_is_x { f64::NAN } else { height });
            n.look_past(&mut told, f64::NAN, height);
            held.hold(c, told);
        } else if k.looked_past != PAST_NONE {
            let mut told = k;
            n.look_past(&mut told, f64::NAN, height_for(&k));
            held.hold(c, told);
        }
    }
    let (min, max) = match n.display {
        // (…a text area's no narrower than its caret)
        DISPLAY_TEXT_BLOCK => runs_intrinsic(&n, inputs, runs, run_texts, grids, children).map(|(min, max)| (min.max(n.intrinsic_w), max.max(n.intrinsic_w))),
        // …a LIST BOX excepted: its rows ARE CSS content, and its min-content width (`min_content_width`) is
        // theirs rather than the control's own width.
        _ if n.replaced && !n.lays_out_children => Some((0.0, 0.0)), // a replaced box holds no CSS content
        // A GRID with its own algorithm: its columns sized round its items under each constraint (`grid::grid_intrinsic_widths`).
        DISPLAY_GRID => grid_intrinsic_widths(i, inputs, runs, run_texts, grids, children),
        // A FLEX container with its own algorithm as well (CSS Flexbox §9.9.1): its items' contributions summed along a
        // row, the widest down a column — its runs of text among them, as the anonymous items the walk sends them as.
        DISPLAY_FLEX => flex_intrinsic_widths(i, inputs, runs, run_texts, grids, children),
        DISPLAY_RUBY => ruby::intrinsic(i, &ruby::Pass { inputs, runs, run_texts, grids, children }),
        DISPLAY_BLOCK => {
            let (mut min, mut max) = (0.0f64, 0.0f64);
            let mut floats = PackedFloats::default();
            for &c in &children[i] {
                let k = inputs[c].get();
                if k.out_of_flow != 0 || k.spans() {
                    continue; // out of flow: sizes nothing (…and a spanner is the multi-column container's: `spanner_widths`)
                }
                // Each child contributes its MARGIN box (a negative margin narrows it; auto is 0) — basis-less,
                // as every figure an intrinsic measure reads is.
                let (cmin, cmax) = intrinsic_widths(c, inputs, runs, run_texts, grids, children)?;
                let m = k.decl_margin_x;
                min = min.max(cmin + m);
                // Floats pack beside each other, and a box that starts its own context packs beside them; a block of the
                // flow lies behind them, and any but a float ends them.
                let beside = k.float_kind != 0 || k.starts_bfc;
                if beside && k.clear != 0 {
                    max = max.max(floats.width());
                    floats.clear(k.clear);
                }
                if k.float_kind != 0 {
                    floats.add(k.float_kind, cmax + m);
                    continue;
                }
                let PackedFloats { left, right } = std::mem::take(&mut floats);
                // (…its margins behind the floats, as `beside_floats` puts it, but for a negative one, which pulls it over them)
                let behind = |margin: f64, float: f64| if margin < 0.0 { float + margin } else { margin.max(float) };
                max = max.max(if beside { behind(k.decl_margin_left, left) + cmax + behind(m - k.decl_margin_left, right) } else { (left + right).max(cmax + m) });
            }
            let max = max.max(floats.width());
            Some((min, max))
        }
        _ => None,
    }?;
    let (min, max) = if n.multicol() { columns::intrinsic(&n, (min, max), spanner_widths(i, inputs, runs, run_texts, grids, children)?) } else { (min, max) };
    // (…"the greater of the min-content inline size of the rendered legend and the min-content inline size of the anonymous
    // fieldset content box", and of their max-content ones: HTML §15.3.12)
    let Some(&legend) = children[i].first().filter(|&&c| inputs[c].get().out_of_flow == OOF_LEGEND) else { return Some((min, max)) };
    let (legend_min, legend_max) = intrinsic_widths(legend, inputs, runs, run_texts, grids, children)?;
    let margins = inputs[legend].get().decl_margin_x;
    Some((min.max(legend_min + margins), max.max(legend_max + margins)))
}

// The widest intrinsic widths of the spanners on the strip of multi-column container `i`, at any depth of its flow.
fn spanner_widths(i: usize, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Widths {
    let (mut min, mut max) = (0.0f64, 0.0f64);
    if inputs[i].get().display == DISPLAY_BLOCK {
        for &c in &children[i] {
            let k = inputs[c].get();
            let widths = if k.spans() {
                intrinsic_widths(c, inputs, runs, run_texts, grids, children).map(|(min, max)| (min + k.decl_margin_x, max + k.decl_margin_x))
            } else if k.out_of_flow == 0 && !k.starts_bfc {
                on_deep_stack(|| spanner_widths(c, inputs, runs, run_texts, grids, children))
            } else {
                continue;
            }?;
            (min, max) = (min.max(widths.0), max.max(widths.1));
        }
    }
    Some((min, max))
}

// A text block's own run stream measured as INLINE content (`text_intrinsic`).
fn runs_intrinsic(n: &Input, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Option<(f64, f64)> {
    let (rs, re) = (n.run_start.max(0) as usize, (n.run_start + n.run_count).max(0) as usize);
    if re > runs.len() || rs > re {
        return None;
    }
    // …the indent CLAMPED at a basis of ZERO, which is what an intrinsic measure has: a `clamp(5px, 50%, 30px)`
    // indent contributes its LOWER bound there (5), not its constant term (0).
    let indent_px = bounded(n.indent_px, n.indent_math, 0.0);
    // (…every line in the fonts of a `::first-line` that styles the first, as Chrome and Firefox measure them)
    let (styled, styled_texts) = on_first_line(&runs[rs..re], &run_texts[rs..re], n.first_line_in(grids));
    let (own, own_texts) = if styled.is_empty() { (&runs[rs..re], &run_texts[rs..re]) } else { (&styled[..], &styled_texts[..]) };
    let (min, max) = text_intrinsic(own, own_texts, n.ws_mode,
                                    (indent_px, n.indent_hanging, n.indent_each_line, n.indent_spent),
                                    inputs, runs, run_texts, grids, children)?;
    Some((min.max(0.0), max.max(0.0)))
}

// The border-box width box `i`'s content squeezes to, whatever it declares. Its own edges RESOLVED: this is a floor on a
// used size, not an intrinsic contribution, so a percentage padding counts here as it does in the box (Chrome floors a
// `padding: 0 10%` item in a 100px row at 52 — its text plus the 20 the padding comes to).
fn content_min_width(i: usize, n: &Input, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Option<f64> {
    // A TABLE answers for itself, and its figure is already a BORDER box, its frame included.
    if n.display == DISPLAY_TABLE {
        return Some(table_intrinsic_widths(i, inputs, runs, run_texts, grids, children)?.0 + n.pct_edges_x());
    }
    Some(content_intrinsic(i, inputs, runs, run_texts, grids, children)?.0 + n.edges_x())
}
// A flex item's automatic minimum width (§4.5), `n` its record as its row reads it, or one of what it declares alone: the
// content's min-content plus the box's RESOLVED edges (this is a floor on a used size, not an intrinsic contribution — see
// the body), capped by the width it declares (border-box per `box-sizing`).
fn automatic_min_width(i: usize, n: &Input, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Option<f64> {
    // (…the specified size suggestion, a percentage against the container resolved: its size is settled here)
    let suggested = |content: f64| if is_auto(n.width) { content } else { content.min(n.width + if n.border_box { 0.0 } else { n.edges_x() }) };
    if n.compressible[0] && n.form_control {
        return Some(compressed_width(n, 0.0) + n.edges_x());
    }
    if let Some(w) = Some(n).filter(|n| n.replaced && !n.lays_out_children).and_then(|n| replaced_own_width(n, None)) {
        return Some(suggested(w));
    }
    if inputs[i].get().orthogonal {
        return Some(suggested(undeclared_widths(i, 0, inputs, runs, run_texts, grids, children)?.0 + n.pct_edges_x()));
    }
    let content = content_min_width(i, n, inputs, runs, run_texts, grids, children)?;
    if n.display == DISPLAY_TABLE {
        return Some(suggested(content));
    }
    // (…a box whose preferred aspect ratio transfers a definite height across — its content size suggestion that width,
    // Flexbox §4.5: Chrome and Firefox keep a `height: 50px; aspect-ratio: 2` item 100 wide in a full row)
    if let Some(transferred) = ratio_width(n) {
        return Some(suggested(transferred.max(content)));
    }
    // (…and one whose ratio transfers its `min-height` or `max-height`, between those)
    Some(suggested(within_height_bounds(n, content)))
}

// A flex container's (min-content, max-content) CONTENT widths (CSS Flexbox §9.9), by the "Web-compatible" algorithm: its
// in-flow items' contributions stacked along the main axis. Along a ROW they sum, margins and the main gap between them
// (the min-content too, unless the row WRAPS — then each item may have a line to itself and the widest wins);
// down a COLUMN the widest wins, but for the max-content one of a column that breaks into lines (`column_lines_width`). A
// row item's contribution is `main_contribution`'s, a column item's the width it wants, as any block child's — and so is a
// WRAPPING row's to its min-content width, over the text on purpose (§9.9.3 has every "main-size min-content contribution"
// "capped by the item's flex base size if the item is not growable, floored by the item's flex base size if the item is not
// shrinkable"): Chrome and Firefox have a line of its own fit the item as it is, whatever its `flex-basis` (measured
// 2026-12-24; flex_contribution_spec.rb).
fn flex_intrinsic_widths(i: usize, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Option<(f64, f64)> {
    let n = inputs[i].get();
    let column = !n.flex_main_is_x;
    let wrap = !column && n.flex_wrap;
    let breaking = Breaking::of(&n);
    // (…what each item of a row that makes more than one line whatever its width wants of it)
    let mut wanted = (!column && breaking.makes_several()).then(Vec::new);
    let _held = Held::cross(&n, &children[i], inputs);
    let (mut min, mut max) = (0.0f64, 0.0f64);
    let mut count = 0usize;
    for &c in &children[i] {
        let k = inputs[c].get().outer();
        if k.out_of_flow != 0 {
            continue; // out of flow: sizes nothing
        }
        let own = intrinsic_widths(c, inputs, runs, run_texts, grids, children)?;
        let (imin, imax) = if column { own } else { main_contribution(c, &k, own, inputs, runs, run_texts, grids, children)? };
        let m = k.decl_margin_x;
        count += 1;
        if column {
            min = min.max(imin + m);
            max = max.max(imax + m);
        } else {
            max += imax + m;
            if let Some(wanted) = &mut wanted {
                wanted.push(imax + m);
            }
            if wrap {
                min = min.max(own.0 + m);
            } else {
                min += imin + m;
            }
        }
    }
    if !column && count > 1 {
        // The main gap with NO basis, as every percentage is in an intrinsic measure: its length part, or its program at
        // 0 — a percentage part is nothing here, so a `10%` gap adds 0 and a `calc(10% + 4px)` one 4.
        let gap = bounded(n.flex_main_gap, n.flex_main_gap_math, 0.0).max(0.0);
        let gaps = gap * (count as f64 - 1.0);
        max = wanted.map_or(max + gaps, |wanted| breaking.longest_line(&wanted, gap));
        if !wrap {
            min += gaps;
        }
    }
    if wrap {
        // (…capped items may sum to less than the widest is alone)
        max = max.max(min);
    }
    if column && count > 1 && n.flex_wrap {
        max = max.max(column_lines_width(i, max, inputs, runs, run_texts, grids, children)?);
    }
    Some((min, max))
}
// The main-size contributions of item `c` of a flex row, `(min, max)` being those of its box alone (CSS Flexbox §9.9.3): no
// more than its flex base size if it may not grow, no less if it may not shrink, within its min and max main size — the
// automatic one, its content's, which its base size has already. Its box's own contribution is its preferred size where it
// has one, whatever is in it, over the text on purpose ("the larger of its outer min-content size and outer preferred size
// if that is not an automatic size"): Chrome's and Firefox's (measured 2026-12-24; flex_contribution_spec.rb).
fn main_contribution(c: usize, k: &Input, (min, max): (f64, f64), inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Widths {
    let grows = k.flex_grow > 0.0;
    let shrinks = k.flex_shrink > 0.0;
    // (…a base size its content, its preferred size or its room gives is its own contribution already — but where a replaced
    // box's percentage `max-width` compresses that one below the width it declares)
    let basis = if k.compressible[0] && k.auto_basis() { k.decl_w } else { k.flex_basis };
    if is_auto(basis) || (grows && shrinks) {
        return Some((min, max));
    }
    // …converted with the BASIS-LESS edges, like every other figure an intrinsic measure reads.
    let extra = if k.decl_border_box { 0.0 } else { k.decl_edges_x };
    let base = (basis + extra).max(k.decl_edges_x).max(table_least(c, k, inputs, runs, run_texts, grids, children)?);
    // (…that automatic minimum is no more than its own contribution, but for a replaced box with a percentage width, which
    // compresses that one alone — a floor to a min-content contribution of a base size there is, a `flex-basis: 0` none:
    // Chrome, and Firefox of that)
    let within = base >= min && (!k.compressible[0] || k.form_control);
    let base = if within || !is_auto(k.min_w) || k.scrolls_x || k.pct_size(2) || k.bound_kw[0] != 0 {
        base
    } else {
        base.max(automatic_contribution(c, k, inputs, runs, run_texts, grids, children)?)
    };
    let floored = !shrinks && basis > 0.0;
    let contribution = |own: f64| {
        let capped = if grows { own } else { own.min(base) };
        if floored { capped.max(base) } else { capped }
    };
    within_bounds(c, k, (contribution(min), contribution(max)), inputs, runs, run_texts, grids, children)
}
// The automatic minimum main size of item `c` of a flex row, `k` as the row reads it, that its contribution goes by: that of
// the size it declares, not of its used one, and with no percentage of its edges.
fn automatic_contribution(c: usize, k: &Input, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Option<f64> {
    let n = Input { width: k.decl_w, border_box: k.decl_border_box, ..k.with_percent_edges(0.0) };
    // (…apart from the answers of the record as it is, and from `own_widths`')
    let least = || automatic_min_width(c, &n, inputs, runs, run_texts, grids, children).map(|w| (w, w));
    Some(remembered_widths(c, IwMemo::key(&n).wrapping_add(5), least)?.0)
}
// The max-content width of a flex column `i` that breaks its items into lines: the widths of those added up, each item laid
// out in the widest one's max-content contribution, `room` (CSS Flexbox §9.9.2) — Chrome's; Firefox takes the widest item
// for the whole. 0 where nothing breaks it.
fn column_lines_width(i: usize, room: f64, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Option<f64> {
    let n = inputs[i].get();
    let main = ColumnMain::of(&n);
    let breaking = Breaking::of(&n);
    if !main.definite && is_auto(main.cap) && !breaking.makes_several() {
        return Some(0.0);
    }
    let kids = &children[i];
    let flow: Vec<usize> = (0..kids.len()).filter(|&p| inputs[kids[p]].get().out_of_flow == 0).collect();
    let percentage_h = n.percentage_h();
    let [gap, cross_gap] = n.flex_gaps(if is_auto(percentage_h) { 0.0 } else { percentage_h }, 0.0);
    let failed = Cell::new(false);
    let (mut lines, mut crosses) = (Vec::new(), Vec::new());
    in_scratch(i, inputs, children, |boxes| {
        for &p in &flow {
            // (…a percentage of the width that is asked for `auto`, one of a definite height that height's)
            let mut k = inputs[kids[p]].get().with_percent_edges(0.0);
            if !k.orthogonal {
                k.resolve_percent_lengths(f64::NAN, percentage_h);
                k.stretch_to(f64::NAN, percentage_h);
            }
            inputs[kids[p]].set(k);
        }
        flex_column_sizes(kids, &flow, &mut lines, &mut crosses, breaking.for_line_room(room, cross_gap), main, percentage_h, gap, cross_gap, breaking, n.flex_align_content, inputs, runs, run_texts, grids, children, boxes, &failed)
    })?;
    (!failed.get()).then(|| crosses.iter().sum::<f64>() + cross_gap * crosses.len().saturating_sub(1) as f64)
}

// The (min-content, max-content) widths of a text block's inline content — a pen-walk over the same run stream
// `line_layout` lays out. ONE pen runs along the line: `line` is the width the
// content reaches with no soft wrap (the widest line is the MAX-content), `word` the unbreakable run since the
// last break opportunity, across run boundaries (the widest is the MIN-content); a `<br>` or a preserved newline
// ends the line. Under a COLLAPSING mode (normal / nowrap / pre-line) a run of white space is one space, content
// only once something follows it on the line — a leading one at line start is nothing, a trailing one hangs
// pending until the next word takes it (the LAST pending run's space width wins) —
// and, when the mode wraps, a break opportunity; pre-line's newlines end the line. Under a PRESERVING mode (pre /
// pre-wrap) every space is content on the line, an opportunity only when the mode wraps. A mode that never wraps
// (nowrap / pre) pins the min-content to the max-content. An inline element's EDGES (OPEN / CLOSE) are content
// on the line and in the word — and an inline with any edge takes the pending space at its open (its close edge
// is read there too). `<wbr>` is a bare opportunity. A run under `word-break: break-all` /
// `overflow-wrap: anywhere` (wrap mode 1 / 3) breaks between ANY two characters for the min-content: each
// character's SPACED advance is a unit of its own (letter-spacing follows every character, as the line lays it
// out);
// `break-word` (2) leaves the measure alone. An atomic inline with a record contributes its own intrinsic widths
// (plus margins) as one unbreakable unit with an opportunity on each side. `None` for a run kind it does not
// know, a tab / other control, or a ZWJ under per-character breaking (a per-character advance carries the
// previous character).
#[allow(clippy::too_many_arguments)]
// A value at a basis: `v`, its pair as the caller resolved it — or, where it is a comparison function over affine
// operands, its PROGRAM, which is the whole value and leaves the pair unread.
fn bounded(v: f64, prog: u32, basis: f64) -> f64 {
    if prog == NO_MATH {
        v
    } else {
        MATH.with(|m| math_at(&m.borrow(), prog as usize, basis))
    }
}
// A program of the pass's math table at `at` (the walk's `program`, entered by its `math`): its length in triples, then
// `[op, a, b]` apiece in postfix — `MATH_LINE` pushes the operand `a + b x basis`, `MATH_MIN` / `MATH_MAX` / `MATH_SUM`
// fold the top two, `MATH_NEG` negates the top, `MATH_SCALE` multiplies it by `a`. A min / max takes a NaN through (an
// unresolvable operand leaves the whole value unresolved), which `f64::min` does not. A table the walk did not write —
// an offset past its end, a fold with nothing to fold, a stack deeper than the walk ever builds — is NaN, not a panic.
pub(crate) const MATH_LINE: f64 = 0.0;
pub(crate) const MATH_MIN: f64 = 1.0;
pub(crate) const MATH_MAX: f64 = 2.0;
pub(crate) const MATH_SUM: f64 = 3.0;
pub(crate) const MATH_NEG: f64 = 4.0;
pub(crate) const MATH_SCALE: f64 = 5.0;
// (…and the non-linear arithmetic CSS Values 4's typed calc allows — `calc(100px * (50% / 10%))`: `MATH_MUL` folds the
// top two by multiplying, `MATH_INV` inverts the top, `MATH_ABS` / `MATH_SIGN` are `abs()` / `sign()` of it)
pub(crate) const MATH_MUL: f64 = 6.0;
pub(crate) const MATH_INV: f64 = 7.0;
pub(crate) const MATH_ABS: f64 = 8.0;
pub(crate) const MATH_SIGN: f64 = 9.0;
// …and the stepped-value and exponential functions on the top two (`round()` by its strategy, `mod()`, `rem()`,
// `hypot()` folded pairwise, `pow()`) or the top one (`sqrt()`), as the style engine evaluates them where it can.
pub(crate) const MATH_ROUND_NEAREST: f64 = 10.0;
pub(crate) const MATH_ROUND_UP: f64 = 11.0;
pub(crate) const MATH_ROUND_DOWN: f64 = 12.0;
pub(crate) const MATH_ROUND_TO_ZERO: f64 = 13.0;
pub(crate) const MATH_MOD: f64 = 14.0;
pub(crate) const MATH_REM: f64 = 15.0;
pub(crate) const MATH_HYPOT: f64 = 16.0;
pub(crate) const MATH_POW: f64 = 17.0;
pub(crate) const MATH_SQRT: f64 = 18.0;
// (…evaluated on a stack this deep, and on one as deep as the program can need where that is not enough — a function
// nested sixteen deep is still a value)
const MATH_STACK: usize = 16;
pub(crate) fn math_at(table: &[f64], at: usize, basis: f64) -> f64 {
    let Some(&len) = table.get(at) else { return f64::NAN };
    let Some(prog) = table.get(at + 1..at + 1 + 3 * len as usize) else { return f64::NAN };
    run_math(prog, basis, &mut [0.0; MATH_STACK]).unwrap_or_else(|| run_math(prog, basis, &mut vec![0.0; len as usize]).unwrap_or(f64::NAN))
}
// A program run on `stack`: its figure, or None where the stack is too shallow for it.
fn run_math(prog: &[f64], basis: f64, stack: &mut [f64]) -> Option<f64> {
    let mut sp = 0;
    for t in prog.chunks_exact(3) {
        let (op, a, b) = (t[0], t[1], t[2]);
        if op == MATH_LINE {
            if sp == stack.len() {
                return None;
            }
            stack[sp] = if b == 0.0 { a } else { a + b * basis };
            sp += 1;
            continue;
        }
        if op == MATH_NEG || op == MATH_SCALE || op == MATH_INV || op == MATH_ABS || op == MATH_SIGN || op == MATH_SQRT {
            if sp == 0 {
                return Some(f64::NAN);
            }
            let x = stack[sp - 1];
            stack[sp - 1] = if op == MATH_NEG {
                -x
            } else if op == MATH_SCALE {
                x * a
            } else if op == MATH_INV {
                1.0 / x
            } else if op == MATH_ABS {
                x.abs()
            } else if op == MATH_SQRT {
                x.sqrt()
            } else if x == 0.0 || x.is_nan() {
                x // (…`sign()` of a zero is that zero, of NaN NaN)
            } else {
                x.signum()
            };
            continue;
        }
        if sp < 2 {
            return Some(f64::NAN);
        }
        sp -= 1;
        let (x, y) = (stack[sp - 1], stack[sp]);
        stack[sp - 1] = if x.is_nan() || y.is_nan() {
            f64::NAN
        } else if op == MATH_MIN {
            x.min(y)
        } else if op == MATH_MAX {
            x.max(y)
        } else if op == MATH_MUL {
            x * y
        } else if op == MATH_SUM {
            x + y
        } else if op == MATH_HYPOT {
            x.hypot(y)
        } else if op == MATH_POW {
            x.powf(y)
        } else if op == MATH_MOD || op == MATH_REM {
            mod_rem(x, y, op == MATH_MOD)
        } else {
            round_to(x, y, op)
        };
    }
    // (…and a figure that is no number — a division by a percentage of a zero basis, `calc(1px / (10% - 10%))` — is
    // none either: the value it sizes is unresolvable, `auto`, never the infinity a division makes)
    Some(if sp == 1 && stack[0].is_finite() { stack[0] } else { f64::NAN })
}
// `mod()` / `rem()` (CSS Values 4 §10.3): the remainder of the division of `a` by `b`, with the sign of `b` for `mod()`
// and of `a` for `rem()` — and NaN for a `mod()` of an infinite `b` against an `a` of the other sign (§10.9).
fn mod_rem(a: f64, b: f64, modulo: bool) -> f64 {
    if modulo && b.is_infinite() && a.is_sign_negative() != b.is_sign_negative() {
        return f64::NAN;
    }
    let (r, sign_of) = if modulo { (a - b * (a / b).floor(), b) } else { (a - b * (a / b).trunc(), a) };
    if r == 0.0 && sign_of.is_sign_negative() { -0.0 } else { r }
}
// `round()` of `value` to a multiple of `step` by `strategy` (§10.2), a tie to the upper bound, with §10.9's infinities.
fn round_to(value: f64, step: f64, strategy: f64) -> f64 {
    let step = step.abs();
    if step == 0.0 {
        return f64::NAN;
    }
    if value.is_infinite() {
        return if step.is_infinite() { f64::NAN } else { value };
    }
    if step.is_infinite() {
        let neg = value.is_sign_negative();
        return match strategy {
            MATH_ROUND_UP if !neg && value != 0.0 => f64::INFINITY,
            MATH_ROUND_DOWN if neg && value != 0.0 => f64::NEG_INFINITY,
            MATH_ROUND_UP | MATH_ROUND_DOWN if value == 0.0 => value,
            _ if neg => -0.0,
            _ => 0.0,
        };
    }
    let div = value / step;
    let (lower, upper) = (div.floor() * step, div.ceil() * step);
    match strategy {
        MATH_ROUND_UP => upper,
        MATH_ROUND_DOWN => lower,
        MATH_ROUND_TO_ZERO => if lower.abs() < upper.abs() { lower } else { upper },
        _ => if value - lower < upper - value { lower } else { upper },
    }
}
// The closing edge of the inline box the run before `runs` opens, as an intrinsic measure has it (`Run::plain`).
fn closing_edge(runs: &[Run]) -> f64 {
    let mut depth = 0usize;
    for run in runs {
        match run.kind {
            RUN_OPEN => depth += 1,
            RUN_CLOSE if depth == 0 => return run.plain,
            RUN_CLOSE => depth -= 1,
            _ => {}
        }
    }
    0.0
}
fn text_intrinsic(runs: &[Run], run_texts: &[RunText], ws_mode: u8, indent: (f64, bool, bool, bool), inputs: &[Cell<Input>], all_runs: &[Run], all_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> Option<(f64, f64)> {
    // …per RUN, because an inline may declare its own `white-space` (`Run::ws_mode`) and every one of these is
    // about the run it belongs to.
    // …(wraps, preserves, a newline forces a break, and `break-spaces`' own rule for what a preserved space
    // DOES). `break-spaces` wraps and preserves exactly as `pre-wrap` does, and differs only here, as in `line_layout`'s
    // `spaces_break`: a `pre-wrap` space is a gap the line may break BEFORE and that
    // HANGS off the end, while a `break-spaces` space is CONTENT that joins the word, never hangs, and carries
    // the opportunity AFTER it. So the min-content of `aa   bb` is `aa ` wide (28.8) where `pre-wrap` gives
    // `aa` (19.2). Chrome-measured.
    let modes = |m: u8| match m {
        0 => Some((true, false, false, false)),  // normal:   wraps, collapses, no forced newline
        1 => Some((false, false, false, false)), // nowrap
        2 => Some((false, true, true, false)),   // pre
        3 => Some((true, true, true, false)),    // pre-wrap
        4 => Some((true, false, true, false)),   // pre-line
        5 => Some((true, true, true, true)),     // break-spaces
        _ => None,
    };
    // `pin` — "this box never wraps, so its min-content IS its max-content" — is asked of the block's own `white-space`
    // (`ws_mode`) and of each text's: a wrapping inline inside a `nowrap` block breaks at its own spaces (Chrome, Firefox).
    let block_wraps = modes(ws_mode)?.0;
    let pin = !block_wraps && runs.iter().all(|r| r.kind != RUN_TEXT || modes(r.ws_mode).is_some_and(|m| !m.0));
    // …while the four behaviours are set from each RUN's own mode as the loop reaches it.
    let (mut wraps, mut preserve, mut break_nl, mut brk_spaces);
    let (mut min, mut max) = (0.0f64, 0.0f64);
    let (mut line, mut word) = (0.0f64, 0.0f64);
    // The floats beside the line and, of ones a cleared float went below, the widest together; and the widest line without its floats.
    let (mut floats, mut above, mut widest) = (PackedFloats::default(), 0.0f64, 0.0f64);
    // `text-indent` narrows the line it applies to, so both figures carry it — and it is TAKEN by the first thing
    // that occupies the line (a word, an atomic, an inline box, a `<br>`, a `<wbr>`, a preserved segment), never
    // seeded into the pen: a line nothing occupies carries none (Chrome-measured — an empty `<td>` under an
    // inherited indent is 0 wide). `hanging` indents every line BUT the first, and after a
    // forced break `each-line` arms the next one (inverted again under `hanging each-line`); every line an
    // intrinsic measure closes is a forced one, since it has no room to wrap in.
    // …and the FIRST line is the block's first only where nothing SPENT it: a mixed block's anonymous group after
    // a block child starts on a line that is not (`indent_spent`): the block child closed a line and re-armed the
    // indent as any non-first line — `hanging ? px : 0`. The same test the flow makes (`line_layout`'s
    // `indent_first != indent_hanging`), so the measure indents exactly the groups the layout does.
    let (indent_px, indent_hanging, indent_each_line, indent_spent) = indent;
    let mut pending_indent = if !indent_spent != indent_hanging { indent_px } else { 0.0 };
    macro_rules! take_indent {
        () => {{
            line += pending_indent;
            word += pending_indent;
            // (…at the expansion `end_line!` follows, which arms it again before any read)
            #[allow(unused_assignments)]
            {
                pending_indent = 0.0;
            }
        }};
    }
    let mut inline_on_line = false; // content has landed on this line (a space after it is pending, not dropped)
    // A collapsible space waiting for content to follow it, and whether it JOINS the word rather than opening
    // a break — which is the mode of the run that QUEUED it, never the one that takes it (a non-wrapping run may
    // sit in a wrapping box).
    let mut pending_space = 0.0f64;
    let mut pending_joins = false;
    // Whether an atomic's side, or the end of a text that ends in a hyphen or a wide character, is an opportunity is its
    // nearest common ancestor's `white-space` to say, as the line layout asks it (`boundary_wraps!` there): the modes of the open inline boxes, and how deep the last content's
    // common ancestor with the next is — no deeper than any box closed since (0, the block).
    let mut open_ws: smallvec::SmallVec<[u8; 8]> = smallvec::SmallVec::new();
    let (mut boundary, mut after) = (0usize, After::Nothing);
    // …and how deep the text before the one at hand is common with it.
    let mut shared = 0usize;
    macro_rules! boundary_wraps {
        () => {{
            let d = boundary.min(open_ws.len());
            if d == 0 { block_wraps } else { modes(open_ws[d - 1])?.0 }
        }};
    }
    // The open boxes that take their edges on every line (`InlineBox::clone`), each with its opening and its closing one, and what
    // the edges of all of them come to: every line, and what is between two opportunities, has those too.
    let mut clones: Vec<(usize, f64, f64)> = Vec::new();
    let (mut starts, mut ends) = (0.0f64, 0.0f64);
    // The opening edges since the last content, `lead`: an opportunity between two boxes' content falls before them, and they go
    // with what they open — `led`, what the edges of the boxes around those come to. Any box closed since is before it.
    let mut lead = 0.0f64;
    let mut led = (0.0f64, 0.0f64);
    // …and whether there is an opportunity after them too, at white space the space before them has collapsed: they are between
    // two (but where the first space is in an inline box: Chrome and Firefox part there).
    let mut lead_apart = false;
    macro_rules! no_lead {
        () => {{
            (lead, lead_apart) = (0.0, false);
            led = (starts, ends);
        }};
    }
    macro_rules! opportunity {
        () => {{
            min = min.max(word + ends);
            word = starts;
            no_lead!();
        }};
    }
    // The line a forced break ended, how wide its floats are, and its last word, where no box has opened since: one that closes
    // before anything is on the next has its closing edge there, as the line layout has it (Chrome; Firefox measures it on the next).
    let mut ended: Option<(f64, f64, f64)> = None;
    // Whether there is an opportunity after what the measure is past, which the next content takes (`place!`): the edges of a box
    // that closes before that are on the line it ends, where the line layout has them (Chrome; Firefox puts an empty box's after
    // a space on the next line, but not in an inline box, nor where the space is content: `break-spaces`).
    let mut awaits = false;
    macro_rules! place {
        () => {{
            if std::mem::take(&mut awaits) {
                min = min.max(word - lead + led.1);
                word = lead + led.0;
                if lead_apart {
                    min = min.max(word);
                    word = starts;
                }
            }
            no_lead!();
        }};
    }
    macro_rules! end_line {
        () => {{
            widest = widest.max(line + ends);
            let beside = above.max(std::mem::take(&mut floats).width());
            max = max.max(line + ends + beside);
            min = min.max(word + ends);
            ended = Some((line, beside, word));
            above = 0.0;
            line = starts;
            word = starts;
            no_lead!();
            pending_space = 0.0;
            awaits = false;
            inline_on_line = false;
            pending_indent = if indent_each_line { if indent_hanging { 0.0 } else { indent_px } }
                             else if indent_hanging { indent_px } else { 0.0 };
        }};
    }
    // A collapsible space after content: pending on the line, and a break opportunity unless the run never wraps
    // (then it joins the word when taken).
    macro_rules! pend {
        ($w:expr) => {{
            // (…the first of a run of white space is the one that stays, and any of it may give the opportunity)
            if pending_space == 0.0 {
                (pending_space, pending_joins) = ($w, true);
            }
            // (…and closes the word with the edges before it: `a<span style="padding-left: 9px"> b</span>`)
            if wraps && pending_joins {
                place!();
                (awaits, pending_joins) = (true, false);
            } else {
                lead_apart |= wraps && awaits && shared == 0;
            }
        }};
    }
    macro_rules! take_pending {
        () => {{
            line += pending_space;
            if pending_joins {
                word += pending_space;
            }
            pending_space = 0.0;
            pending_joins = false;
        }};
    }
    for (ri, run) in runs.iter().enumerate() {
        // …this run's own three behaviours, which the macros above close over.
        (wraps, preserve, break_nl, brk_spaces) = modes(run.ws_mode)?;
        match run.kind {
            RUN_BR => {
                take_indent!(); // a `<br>` occupies its line, so the line it ends carries the indent
                end_line!();
                after = After::Nothing;
            }
            RUN_WBR => {
                take_indent!();
                // (…where its own `white-space` wraps, as the line layout gives it)
                if wraps {
                    place!();
                    after = After::Wbr;
                }
            }
            // An OUT-OF-FLOW box is not in the flow's inline stream: it contributes no advance to either
            // intrinsic width and brings no break opportunity — it is only a marker of where the flow reached,
            // and an intrinsic measure has no lines for that to mean anything on.
            // (…though where it stands past a space, the edges round it and after it are the next line's: Chrome and Firefox)
            RUN_OOF if awaits => place!(),
            RUN_OOF => {}
            // A FLOAT packs beside its neighbours as an inline-level box does (a box holding two 50px floats wants
            // 100 at max-content, 50 at min-content), its margins with it — but it is not inline CONTENT: it takes
            // no pending space and brings no break opportunity.
            RUN_FLOAT => {
                let c = run.font as usize;
                let (imin, imax) = intrinsic_widths(c, inputs, all_runs, all_texts, grids, children)?;
                let k = inputs[c].get();
                if k.clear != 0 {
                    above = above.max(floats.width());
                    floats.clear(k.clear);
                }
                floats.add(k.float_kind, imax + k.decl_margin_x);
                min = min.max(imin + k.decl_margin_x);
            }
            RUN_OPEN => {
                take_indent!(); // an inline box occupies the line, edges or not
                // An inline's EDGES here are the BASIS-LESS ones (`Run::plain`): an intrinsic measure
                // has no percentage basis, so a `padding: 0 10%` inline contributes nothing where the laid-out
                // line counts its resolved px.
                ended = None;
                line += run.plain;
                word += run.plain;
                lead += run.plain;
                open_ws.push(run.ws_mode);
                if inline_clones(run.font as usize) {
                    let close = closing_edge(&runs[ri + 1..]);
                    clones.push((open_ws.len(), run.plain, close));
                    (starts, ends) = (starts + run.plain, ends + close);
                }
            }
            RUN_CLOSE => {
                let ended_line = ended.as_mut().filter(|_| !inline_on_line && word == starts);
                let cloned = clones.pop_if(|c| c.0 == open_ws.len());
                if let Some((_, start, end)) = cloned {
                    (starts, ends) = if clones.is_empty() { (0.0, 0.0) } else { (starts - start, ends - end) };
                }
                if let Some((before, beside, piece)) = ended_line {
                    (*before, *piece) = (*before + run.plain, *piece + run.plain);
                    widest = widest.max(*before + ends);
                    max = max.max(*before + ends + *beside);
                    min = min.max(*piece + ends);
                    (line, word) = (starts, starts);
                } else {
                    line += run.plain;
                    word += run.plain;
                }
                no_lead!();
                open_ws.pop();
                boundary = boundary.min(open_ws.len());
            }
            RUN_TEXT => {
                let text = run_texts.get(ri).and_then(|t| t.as_ref())?;
                if text.is_empty() {
                    continue;
                }
                // (…one between two boxes' content closes what is before the edges that open the second)
                let within = match word_mode(run) {
                    3 | 5 if wraps => Within::Anywhere,
                    _ => Within::of(run),
                };
                let opened = after.breaks_before(text, within, strictness(run), boundary_wraps!());
                awaits |= opened;
                shared = std::mem::replace(&mut boundary, open_ws.len());
                // Per-character breaking is the OWNER's mode (the run's `metric`), never conditioned on what the run
                // holds — a single CJK character in a paragraph must not stop its Latin words from breaking. Whether a
                // WORD holds a wide character is asked per word below. (A ZWJ binds what follows it into its unit:
                // `break_unit_len`.)
                // (…and none of a run that does not wrap)
                let per_char = wraps && matches!(word_mode(run), 1 | 3 | 4 | 5);
                // …whose units are glued by break-all's rules, except under `anywhere`, whose emergency breaks
                // min-content counts between grapheme clusters (Chrome: `ab.` is 9.6 under break-all + anywhere).
                let grapheme = matches!(word_mode(run), 3 | 5);
                let space_w = space_width(run)?;
                // (`measure_word` only, so the tab pair it carries is never read — a word holds no tab.)
                let run_has_wide = wraps && text.iter().any(|&u| is_wide_unit(u)); // once per run, as in the flow arm
                let run_has_cut = wraps && text.iter().any(|&u| is_cut_unit(u));
                let run_has_shy = wraps && text.contains(&SOFT_HYPHEN);
                let units = Units::of(run);
                let mut i = 0;
                while i < text.len() {
                    if is_ws_u16(text[i]) {
                        let start = i;
                        let mut nl = 0u32;
                        while i < text.len() && is_ws_u16(text[i]) {
                            if text[i] == 0x0A {
                                nl += 1;
                            } else if preserve && text[i] != 0x20 && text[i] != 0x09 {
                                return None; // a PRESERVED \r / \f — not modelled (a collapsing mode collapses both,
                                             // as the line layout does: right for CR, SHARED-wrong for FF — Chrome
                                             // draws FF as a glyph with no break, pinned in the text spec)
                            }
                            i += 1;
                        }
                        if preserve {
                            // Every space is content on the line (an opportunity, when the mode wraps, before it), and
                            // each newline ends the line where it sits. The spaces of each NEWLINE-SEGMENT are a
                            // placement of their own: they take the collapsed space waiting from an earlier run and
                            // they put content on the line. Per segment and not once per run, so a segment the newline
                            // before it emptied starts over — and a run that OPENS with a newline drops the pending
                            // space with the line it ends.
                            let mut seg_open = false;
                            take_indent!(); // this segment occupies its line, an EMPTY one too
                            for &u in &text[start..i] {
                                if u == 0x0A {
                                    end_line!();
                                    take_indent!();
                                    seg_open = false;
                                } else {
                                    if !seg_open {
                                        // (…and one before a space that is content, where an emergency break may fall)
                                        awaits |= brk_spaces && grapheme && inline_on_line;
                                        take_pending!();
                                        inline_on_line = true;
                                        seg_open = true;
                                    }
                                    // A TAB's advance is the gap to the next stop from the pen, which here is
                                    // `line` (`measure_at`'s `from`). Measured per character: the same arithmetic
                                    // and the same opportunities as the whole whitespace TOKEN at once, since
                                    // closing an empty word is a no-op.
                                    let adv = if u == 0x09 { measure_at(run, &[u], line)? } else { space_w };
                                    // …and under `break-spaces` the space is CONTENT: it joins the word like a
                                    // non-wrapping one and takes its opportunity AFTER, where a `pre-wrap` space
                                    // opens one BEFORE and hangs outside the word it follows.
                                    // (…a tab from where the line starts that the last opportunity gives)
                                    if wraps && !brk_spaces {
                                        no_lead!();
                                    } else {
                                        place!();
                                        word += if brk_spaces && u == 0x09 { measure_at(run, &[u], word)? } else { adv };
                                    }
                                    line += adv;
                                    awaits |= wraps;
                                }
                            }
                        } else if break_nl && nl > 0 {
                            for _ in 0..nl {
                                end_line!(); // pre-line: a newline is a line end, the spaces around it collapse away
                            }
                        } else if !break_nl && break_removed(text, start) {
                            // (…the zero-width space's own opportunity, with nothing beside it but what follows)
                            awaits |= wraps;
                        } else if inline_on_line {
                            // A collapsed space: pending after content on the line, nothing at all at a line start
                            // — deleted there (CSS Text 3 §4.1.2), and no break opportunity with it: the word is
                            // not necessarily empty there, since an inline box's edges or the indent it took are in
                            // it.
                            pend!(space_w);
                            // (…one that does not wrap goes with nothing where the line may end before it)
                            pending_joins &= !(opened && start == 0);
                        }
                    } else {
                        let start = i;
                        while i < text.len() && !is_ws_u16(text[i]) {
                            i += 1;
                        }
                        // A word takes the pending space ONCE — the one before it in this run, or an earlier run's
                        // trailing space (a word glued to the previous run, nothing pending, continues that word).
                        // …and the line's indent before it, so a TAB inside the word measures from the indented pen.
                        take_indent!();
                        place!();
                        take_pending!();
                        let word_wide = run_has_wide && text[start..i].iter().any(|&u| is_wide_unit(u));
                        // A HYPHEN or a zero-width space is an opportunity here too, or min-content would be the whole
                        // hyphenated word where the flow can break it (`well-known` measures `known`, not both halves glued) —
                        // but where the mode cuts it between its characters, which is finer.
                        let word_cut = run_has_cut && !per_char && cuts_word(text, start, i, units.strictness);
                        // …and a SOFT hyphen, whose piece counts the hyphen it would show at the break (the word so
                        // far plus `soft_hyphen_width` is a min-content candidate for every such piece) — there too.
                        let word_shy = run_has_shy && !per_char && text[start..i].contains(&SOFT_HYPHEN);
                        if word_cut || word_shy || per_char || word_wide {
                            let (mut u, mut pend) = (start, start);
                            while u < i {
                                if u == pend {
                                    pend = if word_cut || word_shy { piece_end(text, u, i, false, units.strictness) } else { i };
                                }
                                // Under a per-character mode every code point is a unit, a wide-bearing word included
                                // (grouping its Latin tail back into one measures 58.63 where Chrome says 50);
                                // otherwise only the WIDE units are opportunities. An opportunity falls BETWEEN two units, and
                                // at the word's own edges only where `After` has one: closed there every time, the word would
                                // lose whatever was glued across a run boundary (`abcdef<b>gh日</b>`) and a padded inline's
                                // edge outright.
                                // (…an emergency break inside a word falls between grapheme clusters under `anywhere`, the one
                                // mode whose in-word breaks min-content counts; every unit SPACED, as the line lays it out —
                                // letter-spacing follows every character, so the units sum to the spaced word, where unspaced
                                // ones made break-all text wider than the max-content it was measured at: Chrome's 88.2 for
                                // `r abc s` under 3px came out 73.2, and wrapped)
                                let ulen = if per_char || word_wide { break_unit_len(text, u, pend, per_char, grapheme, units) } else { pend - u };
                                let adv = measure_word(run, &text[u..u + ulen])?;
                                line += adv;
                                word += adv;
                                // (…and none of the hyphen at an emergency break: Chrome and Firefox)
                                if !grapheme && text[u + ulen - 1] == SOFT_HYPHEN {
                                    min = min.max(word + soft_hyphen_width(run)? + ends);
                                }
                                if u + ulen < i {
                                    opportunity!();
                                } else {
                                    awaits = units.ends_at(text[i - 1].into());
                                }
                                u += ulen;
                            }
                        } else {
                            let w = measure_word(run, &text[start..i])?;
                            line += w;
                            word += w;
                        }
                        inline_on_line = true;
                    }
                }
                after = after.text(text, within, wraps);
            }
            RUN_ATOMIC if run.font >= 0 => {
                // An atomic inline: one unbreakable unit, its own intrinsic widths plus its margins, the line breaking
                // on either side of it where the boundary's `white-space` lets it — and where it does not, part of
                // the word beside it (Chrome and Firefox: `<span style="white-space:nowrap">xxxx<img></span>` is
                // min-content as wide as both).
                let c = run.font as usize;
                let k = inputs[c].get();
                let (imin, imax) = intrinsic_widths(c, inputs, all_runs, all_texts, grids, children)?;
                let m = k.decl_margin_x;
                take_indent!();
                // (…the opportunity of a space a wrapping run queued too, `pend!`, where one of a run that does not wrap gives none —
                // and nothing where the line holds an inline box's edges alone, which no break leaves behind)
                // (…a ruby as its base's text, less what of its annotation goes over the text beside it)
                let (base, spaced) = ruby::base_text(&run_texts[ri]);
                let wraps = inline_on_line && !pending_joins && boundary_wraps!();
                awaits |= base.map_or(after.breaks_anyway() || wraps, |text| after.breaks_before(text, Within::Nowhere, Strictness::Normal, wraps));
                let ([before, over], space_after) = match k.display {
                    DISPLAY_RUBY => {
                        let pass = ruby::Pass { inputs, runs: all_runs, run_texts: all_texts, grids, children };
                        (ruby::overhangs(&pass, runs, run_texts, ri)?, if spaced { pass.space_after(c)? } else { 0.0 })
                    }
                    _ => ([0.0; 2], 0.0),
                };
                place!();
                take_pending!();
                let own = m - over - space_after;
                line += imax + own - if inline_on_line { before } else { 0.0 };
                word += imin + own - if word > 0.0 { before } else { 0.0 };
                min = min.max(word);
                inline_on_line = true;
                (boundary, after) = (open_ws.len(), base.map_or(After::Atomic, |text| After::Nothing.text(text, Within::Nowhere, false)));
                if spaced {
                    // (…which any after it goes into, of no width too)
                    pend!(space_after.max(f64::MIN_POSITIVE));
                }
            }
            _ => return None, // a run this measure does not model
        }
    }
    // (…the last line closes without a reset)
    widest = widest.max(line);
    max = max.max(line + above.max(floats.width()));
    min = min.max(word);
    if pin {
        min = min.max(widest); // (…its floats go below one another all the same: Chrome, Firefox)
    }
    // KNOWN GAP (measured): a box can come back wanting MORE at min-content than at max — a SOFT
    // HYPHEN puts its width in `min` alone (`aaaa&shy;` is 33.73/28.41 here, 33.73/33.73 in Chrome, which
    // closes the gap by raising the max). Left alone deliberately: the rule that reproduces every figure is
    // Chrome's real break pass at zero available width, not a clamp on these two numbers.
    Some((units_up(min.max(0.0)), units_up(max.max(0.0))))
}

// Whether a box hangs from a line by its bottom margin edge whatever is in it: a scroll container (CSS 2.1 §10.8.1), or a
// `<textarea>` its text sizes, as one of its own size does (`control_baseline`) — but for a BUTTON, which is a button
// however it scrolls, a flex or grid container, which has its items' (`set_item_baselines`), and a table, which has its
// first row's.
fn hangs_by_edge(k: &Input) -> bool {
    (k.scrolls_y || (k.form_control && !k.replaced)) && !k.is_button && !matches!(k.display, DISPLAY_FLEX | DISPLAY_GRID | DISPLAY_TABLE)
}
// The baseline box `b` of record `k` gives by itself, its first or its `last`: within its border box where it scrolls,
// and none where its contents give none.
fn own_baseline(k: &Input, b: &Box, last: bool) -> Option<f64> {
    let own = if last { b.last_baseline } else { b.first_baseline };
    own.filter(|_| !k.contained).map(|o| if k.scrolls_y { o.clamp(0.0, b.h) } else { o })
}
// …as flex or grid container `n`, which it is an item of, aligns it by along its `axis` (0 its inline one, 1 its block one),
// from the near side of its border box there: its own, where its blocks stack along that axis, else the one synthesized
// from that box (CSS Box Alignment 3 §9.1) — its line-under edge, or the middle of it where the baseline `n`'s lines align
// on is the central one.
fn item_baseline(n: &Input, k: &Input, b: &Box, axis: usize, last: bool) -> f64 {
    let own = match axis {
        0 => b.orthogonal_baselines[last as usize].filter(|_| !k.contained).map(|o| if k.scrolls_y { o.clamp(0.0, b.w) } else { o }),
        _ => own_baseline(k, b, last),
    };
    let (size, wm) = (if axis == 0 { b.w } else { b.h }, k.baseline_mode(n, axis));
    match own {
        Some(own) if crate::writing_modes::blocks_from_far(wm, n.wm) => size - own,
        Some(own) => own,
        None if n.central_lines => size / 2.0,
        None if crate::writing_modes::under_is_far(wm, n.wm) => size,
        None => 0.0,
    }
}
// How far down its box the content of table cell `k` goes, which leaves `slack` of it (§17.5.3) — on no baseline.
fn cell_shift(k: &Input, slack: f64) -> f64 {
    match k.cell_valign {
        _ if slack <= 0.01 => 0.0,
        2 => slack / 2.0,
        3 => slack,
        _ => 0.0,
    }
}
// The baseline table cell `k`, laid out as `b`, shares with its row where it is `baseline`-aligned, in its border box: its
// first line's or in-flow row's, else — "the bottom of content edge of the cell box" (CSS 2.1 §17.5.3) — where its content
// ends, its declared height aside, as under layout containment, which leaves it no line of its own to share. None where it
// has nothing in it, no `child` in flow nor inline box (Chrome counts an out-of-flow box as something in it), or is of the
// other axis than its row (Chrome; Firefox moves the row's baseline for one, though not the cell itself), nor where its
// content ends in another column than it starts in: what the row shares is where its first fragment's lines are (CSS Tables
// 3 says nothing of it; Chrome aligns nothing in a row a break is in, Firefox everything).
fn cell_baseline(k: &Input, b: &Box, child: bool) -> Option<f64> {
    if k.cell_valign != 0 || k.orthogonal {
        return None;
    }
    let end = || b.natural_h.unwrap_or(b.h) - k.pb - k.bb;
    b.first_baseline.filter(|_| !k.contained).or_else(|| (child || k.run_count > 0).then(end).filter(|&end| end <= column_bound()))
}
// What the `items` of a flex container's line, or of a grid's row, make its baseline, its first or its `last`, in its
// coordinates: the one those `aligned` by such a baseline share, else by the other one, else item `end`'s — the first or
// the last (`item_baseline`).
fn items_baseline(n: &Input, items: impl Iterator<Item = usize> + Clone, end: usize, last: bool, aligned: impl Fn(usize, bool) -> bool, inputs: &[Cell<Input>], boxes: &[Box]) -> Option<f64> {
    let sharing = |last: bool| items.clone().find(|&c| aligned(c, last)).map(|c| (c, last));
    let (c, by_last) = sharing(last).or_else(|| sharing(!last)).unwrap_or((end, last));
    Some(boxes[c].y + item_baseline(n, &inputs[c].get(), &boxes[c], 1, by_last))
}
// The baselines a FLEX or GRID container `n` takes from its items — and the one it hangs from a line by, its first — within
// its border box where it scrolls (CSS Align 3 §9.1).
fn set_item_baselines(n: &Input, container: &mut Box, first: Option<f64>, last: Option<f64>) {
    let within = |b: f64| if n.scrolls_y { b.clamp(0.0, container.h) } else { b };
    let [first, last] = [first.map(within), last.map(within)];
    container.first_baseline = first;
    container.last_baseline = last;
    container.inline_block_baseline = first;
}
// A container's first / last baseline from its children in the given order — the first that has a first
// baseline and the last that has a last baseline, each offset by the child's relative top; out-of-flow and
// floated children give none, nor does one whose blocks stack the opposite way to those of the container, `n`.
fn child_baselines(n: &Input, order: impl Iterator<Item = usize> + Clone, inputs: &[Cell<Input>], boxes: &[Box]) -> (Option<f64>, Option<f64>, Option<f64>) {
    let mut first = None;
    let mut last = None;
    let mut inline_block = None;
    for c in order {
        let cn = inputs[c].get();
        if cn.out_of_flow != 0 || cn.float_kind != 0 || cn.contained || cn.opposes(n) {
            continue;
        }
        // (…a scroller's within its border box, CSS Align 3 §9.1)
        first = first.or_else(|| own_baseline(&cn, &boxes[c], false).map(|b| boxes[c].y + b));
        last = own_baseline(&cn, &boxes[c], true).map(|b| boxes[c].y + b).or(last);
        // A scroll container gives its bottom margin edge (`hangs_by_edge`).
        //
        // …and a TABLE child answers NOTHING here, at every level: an atomic hangs from a LINE BOX (CSS 2.1
        // §10.8.1) and a table generates none, so an `inline-block` whose content is a table — however deep —
        // hangs from its bottom margin edge. The `first` / `last` answers above are untouched, because those are
        // what a flex line and a baseline-aligned cell read, and a table does answer them.
        //
        // (A FLEX or GRID container's is its first item's, table included: `measure_flex`, `measure_grid`.)
        if cn.display != DISPLAY_TABLE {
            if hangs_by_edge(&cn) {
                inline_block = Some(boxes[c].y + boxes[c].h + Input::m(cn.mb));
            } else if let Some(b) = boxes[c].inline_block_baseline {
                inline_block = Some(boxes[c].y + b);
            }
        }
    }
    (first, last, inline_block)
}

// A REPLACED box's used border-box (width, height) (CSS 2.1 §10.3.2 / §10.6.2):
// the declared width / height win (content-box unless `box-sizing: border-box`), else the intrinsic size plus the
// edges (a ratio-only box with no declared width takes `auto_w`, the room on offer); an intrinsic RATIO derives
// the other axis from a declared one (or from the room, for a ratio-only box); min/max clamp through the ratio
// (the binding clamp scales the content box, the other axis follows) or plainly without one; a
// border box is floored at its own edges. Never auto-height: a replaced box is definite.
fn replaced_box(n: &Input, auto_w: f64) -> (f64, f64) {
    let (extra_w, extra_h) = (n.edges_x(), n.edges_y());
    let (w_decl, h_decl) = (!is_auto(n.width), !is_auto(n.height));
    let sized = !n.ratio_only;
    // (…a border box no smaller than its own edges, whichever length says it — before its ratio makes the other axis of it:
    // CSS Sizing 3 §3.3, an image of `height: 20px` with 40px of borders at `aspect-ratio: 2` is 80 x 40)
    let to_border_w = |v: f64| if is_auto(v) { v } else if n.border_box { v.max(extra_w) } else { v + extra_w };
    let clamp_w = |bw: f64| clamp_min_max(bw, to_border_w(n.min_w), to_border_w(n.max_w));
    let to_border_h = |v: f64| if is_auto(v) { v } else if n.border_box { v.max(extra_h) } else { v + extra_h };
    // (…a list box's size across its lines at its size along them, `rows_math`)
    let own_w = || {
        let along = clamp_min_max(if h_decl { to_border_h(n.height) } else { n.intrinsic_h + extra_h }, to_border_h(n.min_h), to_border_h(n.max_h));
        bounded(n.intrinsic_w, n.rows_math[0], (along - extra_h).max(0.0))
    };
    let mut width = if w_decl { to_border_w(n.width) } else if sized { NaturalSize::own(own_w()) + extra_w } else { auto_w };
    let own_h = NaturalSize::own(bounded(n.intrinsic_h, n.rows_math[1], (clamp_w(width) - extra_w).max(0.0))) + extra_h;
    let mut height = if h_decl { to_border_h(n.height) } else if sized { own_h } else { 0.0 };
    // (…a preferred aspect ratio of the BORDER box — `aspect-ratio: <ratio>` under `box-sizing: border-box` — ties the
    // border box's axes, not the content box's: CSS Sizing 4 §4.1, a 20x50 image with 80px and 50px of padding 100 by
    // 100 at `aspect-ratio: 1`)
    let border_ratio = n.aspect > 0.0 && !n.aspect_content && n.border_box;
    let (rx, ry) = if border_ratio { (0.0, 0.0) } else { (extra_w, extra_h) };
    // (…a `<ratio>` the box's, an `auto && <ratio>` where it has no natural one — an image of no natural size included,
    // whose 0 x 0 says none: Chrome's `<img style="aspect-ratio: 1; width: 100px">` with no source is 100 x 100)
    let preferred = n.aspect > 0.0 && !(n.aspect_content && n.ratio && n.intrinsic_w > 0.0 && n.intrinsic_h > 0.0);
    let ratio = if border_ratio || preferred {
        n.aspect
    } else if n.ratio && n.intrinsic_w > 0.0 && n.intrinsic_h > 0.0 {
        n.intrinsic_w / n.intrinsic_h
    } else {
        0.0
    };
    if ratio > 0.0 {
        if !h_decl && (w_decl || n.ratio_only || border_ratio) {
            height = (width - rx).max(0.0) / ratio + ry;
        } else if !w_decl && h_decl {
            width = (height - ry).max(0.0) * ratio + rx;
            // (…a control being no replaced element, it is no narrower than its content: the automatic minimum, CSS Sizing 4
            // §4.3 — Chrome's and Firefox's `height: 50px; aspect-ratio: 1` drop-down is as wide as its options — but for an
            // image button, which is one)
            if n.form_control && n.control_baseline != 0 && is_auto(n.min_w) && !n.scroll_container() {
                width = width.max(own_w() + extra_w);
            }
        }
    }
    // (…a bound of its content's height, `min-height: min-content`, what an auto height is — but where a ratio makes it)
    let bound_h = |k: usize, v: f64| if ratio == 0.0 && n.content_height_bound(k) { own_h } else { to_border_h(v) };
    let clamp_h = |bh: f64| clamp_min_max(bh, bound_h(0, n.min_h), bound_h(1, n.max_h));
    if ratio > 0.0 {
        // CSS 2.1 §10.4's constraint table for a box whose axes are tied by a ratio: whichever clamp binds hardest
        // wins, the other axis follows the ratio and is clamped in turn; only an AUTO axis follows.
        let (cw, ch) = ((width - rx).max(0.0), (height - ry).max(0.0));
        // (…a size of 0, which a factor makes nothing of, as one that is next to it: `width: 0; min-width: 10px`; and a natural
        // one, which Firefox leaves as its clamps have it but in a flex container: Chrome)
        let least = 2.0_f64.powi(-100);
        let (none, cw, ch) = match (w_decl, h_decl) {
            (true, false) if cw == 0.0 => (true, least, least / ratio),
            (false, true) if ch == 0.0 => (true, least * ratio, least),
            (false, false) if cw == 0.0 && ch == 0.0 => (true, least, least / ratio),
            _ => (false, cw, ch),
        };
        let factor = |clamped: f64, size: f64| if size > 0.0 && !(none && clamped <= 0.0) { clamped / size } else { 1.0 };
        let (sw, sh) = (factor(clamp_w(width) - rx, cw), factor(clamp_h(height) - ry, ch));
        let (auto_w_axis, auto_h_axis) = (!w_decl, !h_decl);
        // (…none where the clamps pull the axes apart, or both are declared: each by its own)
        let scale = match (auto_w_axis, auto_h_axis) {
            (true, true) if sw == 1.0 => Some(sh),
            (true, true) if sh == 1.0 => Some(sw),
            (true, true) if (sw < 1.0) != (sh < 1.0) => None,
            (true, true) => Some(if sw < 1.0 { sw.min(sh) } else { sw.max(sh) }),
            (false, true) => Some(sw),
            (true, false) => Some(sh),
            (false, false) => None,
        };
        match scale.filter(|&s| s != 1.0) {
            Some(scale) => {
                width = clamp_w(cw * scale + rx);
                height = clamp_h(ch * scale + ry);
            }
            None => {
                width = clamp_w(width);
                height = clamp_h(height);
            }
        }
    } else {
        width = clamp_w(width);
        height = clamp_h(height);
    }
    if n.border_box {
        width = width.max(extra_w);
        height = height.max(extra_h);
    }
    (width, height)
}
// …and the width, edges in, it wants of itself, whatever its own width is declared: its natural one, or what its height —
// as declared, or as a `min-height` or `max-height` leaves it — gives it through its ratio. A ratio-only box with no
// height of its own takes the `room` on offer; where none is, a percentage width's is the default object size's 300 (its
// edges included), and None is any other's, but for a `min-height`. (Chrome and Firefox: a shrink-to-fit box around an
// icon of `height: 16px` and a square view box is 16px wide, and one around an icon of `width: 100%` 300.)
fn replaced_own_width(n: &Input, room: Option<f64>) -> Option<f64> {
    let k = Input { width: f64::NAN, min_w: f64::NAN, max_w: f64::NAN, ..*n };
    if !k.ratio_only || !is_auto(k.height) {
        return Some(replaced_box(&k, 0.0).0);
    }
    match room {
        Some(room) => Some(replaced_box(&k, room).0),
        None if k.min_h > 0.0 => Some(replaced_box(&Input { height: k.min_h, ..k }, 0.0).0),
        None => Some(300.0).filter(|_| n.pct_size(0)),
    }
}
// …and its height at the border-box width `w` it is laid out at: the one of its own size, or — squeezed or stretched to
// another by its container — through its ratio from that width, or as its rows are there (`rows_math`).
fn replaced_height(n: &Input, w: f64) -> f64 {
    let (own, h) = replaced_box(n, w);
    let follows = (n.ratio && is_auto(n.height)) || n.rows_math[1] != NO_MATH;
    if (own - w).abs() < 1e-6 || !follows {
        return h;
    }
    let width = if n.border_box { w } else { (w - n.edges_x()).max(0.0) };
    replaced_box(&Input { width, min_w: f64::NAN, max_w: f64::NAN, ..*n }, w).1
}

// Convert the relative boxes to absolute document coordinates: add each node's absolute border-box
// origin to its children (whose x/y are relative to it), top-down in one pass — plus each node's
// `position: relative` offset, which moves it AND its subtree at paint time (the flow used the unshifted
// position, so only this pass, after the origin is added, applies the shift; children follow via `bx`/`by`).
fn place(
    i: usize,
    outer: Frame,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
) {
    let n = inputs[i].get();
    let b = boxes[i];
    boxes[i].rel = crate::writing_modes::physical_vec(outer.wm, [n.rel_x - n.chain_shift[0], n.rel_y - n.chain_shift[1]]);
    let own = outer.place(&mut boxes[i], [b.x + n.rel_x, b.y + n.rel_y, b.w, b.h], &n);
    place_contents(i, own, inputs, runs, run_texts, grids, children, boxes, failed);
}
// …and what a placed box holds: its own lines' fragments and text pieces, its children — in flow, from the frame it lays
// them out in, `own`, or out of flow — and the anonymous blocks of an inline box broken around its block-level ones.
#[allow(clippy::too_many_arguments)]
fn place_contents(
    i: usize,
    own: Frame,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
) {
    if boxes[i].legend_spill != 0.0 {
        inputs[i].set(inputs[i].get().with_legend_spill(boxes[i].legend_spill));
    }
    place_frags(i, own);
    if let (true, Some([l, t, r, b])) = (own.turns(), boxes[i].line_rect) {
        let [x, y, w, h] = crate::writing_modes::physical_rect(own.wm, [l, t, r - l, b - t], own.size);
        boxes[i].line_rect = Some([x, y, x + w, y + h]);
    }
    for &c in &children[i] {
        if inputs[c].get().placed_after() {
            on_deep_stack(|| place_out_of_flow(c, i, own, inputs, runs, run_texts, grids, children, boxes, failed));
        } else {
            on_deep_stack(|| place(c, own, inputs, runs, run_texts, grids, children, boxes, failed));
        }
    }
    if inputs[i].get().holds_block_parts {
        block_part_frags(i, &inputs[i].get(), own, inputs, children, boxes);
    }
}
// The frame a box lays its children out in (writing_modes.rs), as `place` reaches it: where it is on the page — its
// border box's physical origin — its writing mode, and its size in that frame, `[inline, block]`.
#[derive(Clone, Copy)]
struct Frame {
    origin: [f64; 2],
    wm: u8,
    size: [f64; 2],
}
impl Frame {
    // Whether it is turned from the page's: a vertical writing mode's.
    fn turns(&self) -> bool {
        crate::writing_modes::is_vertical(self.wm)
    }
    // Box `b`, of record `n`, at `rect` in this frame, put where that is on the page — and the frame it lays its own
    // contents out in: its writing mode's, its size there the other way round from this one's for an orthogonal flow root.
    fn place(&self, b: &mut Box, rect: [f64; 4], n: &Input) -> Frame {
        let [x, y, w, h] = crate::writing_modes::physical_rect(self.wm, rect, self.size);
        (b.x, b.y, b.w, b.h) = (self.origin[0] + x, self.origin[1] + y, w, h);
        Frame { origin: [b.x, b.y], wm: n.wm, size: if crate::writing_modes::is_vertical(n.wm) { [h, w] } else { [w, h] } }
    }
    // …the page's rectangle `[x, y, w, h]` as this frame has it,
    fn from_page(&self, [x, y, w, h]: [f64; 4]) -> [f64; 4] {
        let ([dx, dy], [lw, lh]) = ([x - self.origin[0], y - self.origin[1]], self.size);
        match self.wm {
            crate::writing_modes::WM_VERTICAL_RL | crate::writing_modes::WM_SIDEWAYS_RL => [dy, lh - dx - w, h, w],
            crate::writing_modes::WM_VERTICAL_LR => [dy, dx, h, w],
            crate::writing_modes::WM_SIDEWAYS_LR => [lw - dy - h, dx, h, w],
            _ => [dx, dy, w, h],
        }
    }
    // …and the rectangle `[x, y, w, h]` in it, as the page's.
    fn to_page(&self, rect: [f64; 4]) -> [f64; 4] {
        let [x, y, w, h] = crate::writing_modes::physical_rect(self.wm, rect, self.size);
        [self.origin[0] + x, self.origin[1] + y, w, h]
    }
}

// The fragment an inline box broken around block-level boxes (CSS 2.1 §9.2.1.1) has where they are, once they are
// placed: each run of consecutive children of `i` (`n`) broken out of the same inline boxes is one, in each of them,
// between the fragments of their pieces before and after it in the inline table's order. It is the ANONYMOUS block box
// around the run, Chrome's: across the content box of `i`, from the first box's border edge to the last one's where the
// flow put them, moved by the relative offsets of that inline box and those around it and not by the boxes' own nor by
// an inline box's inside it — what `getClientRects()` lists and a hit there lands on, as in Chrome and Firefox (which
// lists the run's own boxes instead: 100 wide where Chrome says 400 for a 100px block).
fn block_part_frags(i: usize, n: &Input, own: Frame, inputs: &[Cell<Input>], children: &[Vec<usize>], boxes: &[Box]) {
    let kids = &children[i];
    let (x, w, pct_h) = (n.bl + n.pl, (own.size[0] - n.bl - n.pl - n.br - n.pr).max(0.0), n.percentage_h());
    // (…a multi-column container's in a column: they are on its strip)
    let w = n.column_plan(w).map_or(w, |plan| plan.width);
    let mut rows: Vec<FragRow> = Vec::new();
    let mut k = 0;
    while k < kids.len() {
        let [first_entry, count] = inputs[kids[k]].get().block_part;
        let mut end = k;
        while end + 1 < kids.len() && inputs[kids[end + 1]].get().block_part == [first_entry, count] {
            end += 1;
        }
        if count > 0 {
            let (first, last) = (kids[k], kids[end]);
            let rect = |k: usize| own.from_page([boxes[k].x, boxes[k].y, boxes[k].w, boxes[k].h]);
            let top = rect(first)[1] - inputs[first].get().rel_y;
            let [_, y, _, h] = rect(last);
            let bottom = y - inputs[last].get().rel_y + h;
            rows.extend((first_entry..first_entry + count).map(|e| {
                let ib = inline_box(e as usize).resolved(w, pct_h);
                let [x, y, w, h] = own.to_page([x + ib.rel_x, top + ib.rel_y, w, bottom - top]);
                [e as f64, x, y, w, h, 0.0, BLOCK_RUN]
            }));
        }
        k = end + 1;
    }
    if !rows.is_empty() {
        FRAG_PASS.with(|m| {
            if let Some(held) = m.borrow_mut().as_mut().and_then(|p| p.rows.get_mut(i)) {
                held.extend(rows);
            }
        });
    }
}

// Where an in-flow BLOCK-LEVEL child sits across its band, CSS 2.1 §10.3.3 applied: the leftover width goes to
// whichever horizontal margins are `auto` — both, and the box is centred; one, and it is pushed to the other
// side — and HTML's legacy `<center>` / `align` moves a box with no auto margin the same way. The flow's own
// direction decides which margin LEADS: an `rtl` containing block balances on `margin-left`, so a 500px block
// with `margin: 0 auto` in a 400px rtl container hangs off the LEFT. A FLOAT never distributes (§10.3.5
// computes its auto margins to zero); it is placed by the float machinery, and the guard here says so anyway.
// …and the horizontal margins that put it there, where they are not the declared ones: what an `auto` margin came
// to is what `getComputedStyle().marginLeft` reports on a centred box (`Box::used_margins`).
#[derive(Clone, Copy)]
struct Across {
    x: f64,
    margins: Option<[f64; 4]>,
}
impl Box {
    fn place_across(&mut self, a: Across) {
        self.x = a.x;
        self.used_margins = a.margins;
    }
}
fn block_child_across(n: &Input, cn: &Input, band_l: f64, band_r: f64, w: f64) -> Across {
    let (ml, mr) = (Input::m(cn.ml), Input::m(cn.mr));
    let from_right = n.from_right();
    let (lm, tm) = if from_right { (mr, ml) } else { (ml, mr) };
    let (lead_auto, trail_auto) = if from_right {
        (cn.auto_margins & 2 != 0, cn.auto_margins & 1 != 0)
    } else {
        (cn.auto_margins & 1 != 0, cn.auto_margins & 2 != 0)
    };
    // (…a rendered legend with a `justify-self` sits by it, physically, its margins kept)
    if (2..=4).contains(&cn.legend_align) {
        let spare = (band_r - band_l - w - ml - mr).max(0.0);
        let lead = ml + match cn.legend_align { 3 => spare / 2.0, 4 => spare, _ => 0.0 };
        return Across { x: band_l + lead, margins: None };
    }
    let distributes = cn.auto_margins & 3 != 0 && cn.float_kind == 0;
    if !distributes {
        let legacy = if cn.legend_align == 0 { n.legacy_align } else { 0 };
        let lead = lm + legacy_align_shift(legacy, from_right, band_r - band_l - w - ml - mr);
        return Across { x: if from_right { band_r - w - lead } else { band_l + lead }, margins: None };
    }
    let (lead, trail) = auto_margin_split(lead_auto, trail_auto, lm, tm, band_r - band_l, w);
    let (left, right) = if from_right { (trail, lead) } else { (lead, trail) };
    Across {
        x: if from_right { band_r - w - lead } else { band_l + lead },
        margins: Some([Input::m(cn.mt), right, Input::m(cn.mb), left]),
    }
}

// …the legacy half of it, as an offset ON the leading margin: `<center>` centres, `align=right` pushes to the
// end, `align=left` to the start — each measured from the edge the flow starts at, so an rtl block moves the
// other way. Only a POSITIVE leftover moves anything.
fn legacy_align_shift(legacy_align: u8, from_right: bool, spare: f64) -> f64 {
    if legacy_align == 0 || !(spare > 0.0) {
        return 0.0;
    }
    match (legacy_align, from_right) {
        (1, false) | (1, true) => spare / 2.0, // center, either way round
        (2, false) => spare,                   // right, in an ltr flow: all the way to the end
        (2, true) => 0.0,                      // …which in rtl is where the box already starts
        (3, false) => 0.0,                     // left, in ltr: likewise already there
        (3, true) => spare,
        _ => 0.0,
    }
}

// The slack between two insets shared out to `auto` margins (CSS 2.1 §10.3.7 across, §10.6.4 down): both auto
// centre the box, one auto takes it all, and an over-constrained box (no slack) sits flush at the lead edge with
// the trailing margin absorbing the negative remainder.
fn auto_margin_split(lead_auto: bool, trail_auto: bool, lm: f64, tm: f64, available: f64, size: f64) -> (f64, f64) {
    if !lead_auto && !trail_auto {
        return (lm, tm);
    }
    let spare = available - size - if lead_auto { 0.0 } else { lm } - if trail_auto { 0.0 } else { tm };
    if !(spare > 0.0) {
        return (if lead_auto { 0.0 } else { lm }, if trail_auto { spare } else { tm });
    }
    if lead_auto && trail_auto {
        return (spare / 2.0, spare / 2.0);
    }
    if lead_auto { (spare, tm) } else { (lm, spare) }
}

// Where `justify-content` puts the SOLE flex item of a line — an out-of-flow child's static position (§4.1): a
// distribution keyword falls back to its alignment even when the
// box overflows (`space-around` / `space-evenly` centre it, `space-between` packs at the start).
fn static_justify_lead(code: u8, free: f64) -> f64 {
    match code {
        1 | 4 | 5 => free / 2.0, // center, space-around, space-evenly (one item)
        2 => free,               // end
        _ => 0.0,                // start, space-between
    }
}

// Where an out-of-flow box, `size` long, starts in its containing block between its insets, `start` and what is `room` from
// it, and its used margins: an `auto` one takes the room it leaves, else its alignment places it, or centres it on its
// anchor's `middle` as far as the room goes — one too long for the room moved to stay inside `bounds` too, its overflow limit
// rect, as far as it fits, and past the end where it does not (CSS Box Alignment 3 §4.4.1.2) — but not where that is
// `unsafe`, or `normal`, the start.
fn between_insets(size: f64, [start, room]: [f64; 2], bounds: [f64; 2], middle: f64, margins: [f64; 2], autos: [bool; 2], align: u8, inline: bool) -> (f64, [f64; 2]) {
    let side = align & !(GRID_REVERSED | GRID_OWN_SIZE);
    let from_far = align & GRID_REVERSED != 0;
    if autos != [false; 2] {
        // (…less than none as well, where one takes it, or both do down the block axis: CSS 2.1 §10.3.7, §10.6.4)
        let free = room - size - margins.iter().zip(autos).map(|(m, auto)| if auto { 0.0 } else { *m }).sum::<f64>();
        let margins = match autos {
            [true, true] if free >= 0.0 || !inline => [free / 2.0; 2],
            [true, true] if from_far => [free, 0.0],
            [true, true] => [0.0, free],
            [true, false] => [free, margins[1]],
            _ => [margins[0], free],
        };
        return (start + margins[0], margins);
    }
    let outer = size + margins[0] + margins[1];
    let free = room - outer;
    let at = match side & GRID_END {
        GRID_CENTER if !middle.is_nan() => middle - outer / 2.0,
        GRID_CENTER => start + free / 2.0,
        GRID_END => start + free,
        GRID_STRETCH if from_far => start + free,
        _ => start,
    };
    // (…in a room from `near` to `far`, at the end it starts from where it is longer)
    let kept = |near: f64, far: f64| if outer <= far - near { at.clamp(near, far - outer) } else if from_far { far - outer } else { near };
    let at = match () {
        _ if side & GRID_UNSAFE != 0 => at,
        _ if free >= 0.0 || side & GRID_SAFE != 0 => kept(start, start + room),
        _ => kept(start.min(bounds[0]), (start + room).max(bounds[1])),
    };
    (at + margins[0], margins)
}

// Size and place an OUT-OF-FLOW box (§10.3.7 / §10.6.4) from its containing
// block, now that every box is final: the CB's padding box in absolute coordinates gives the insets their basis;
// both insets on an axis STRETCH an auto size between them (less the box's margins, an `auto` margin taking the
// slack), one or none leaves an auto width to SHRINK TO FIT (its intrinsic widths clamped to the room; a
// ratio-only box takes the room) and an auto height to its content; a declared size wins either way (a replaced
// box through its intrinsic size). The subtree is laid out at that size here — it needed the CB's height, which
// only the finished layout has — and the box is placed from its insets, or from its STATIC position where an axis
// has none: the flow cursor its parent recorded (`boxes[c]` before this call, relative to the parent; an rtl
// flow's static corner is the content's right edge), or a flex container's ALIGNMENT of the box as its sole item.
fn place_out_of_flow(
    c: usize,
    parent: usize,
    frame: Frame,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
) {
    // The containing block's PADDING box, in document coordinates: from its record where the pass holds one
    // (its border box less its borders, final by the time `place` reaches here), from its fragments where it is an
    // inline box of the pass, else the rectangle the walk wrote into `cb_rect` for a CB outside the pass (the
    // viewport, an ancestor above the root).
    // …all of it in the frame of the parent it is laid out in (`frame`): its insets and margins are of that frame's sides
    // (writing_modes.rs), and so is its static position.
    let declared = inputs[c].get();
    if declared.out_of_flow == OOF_FOREIGN {
        return place_foreign(c, parent, inputs, runs, run_texts, grids, children, boxes, failed);
    }
    let mut area = None;
    let page_cb = if declared.cb_index == CB_RECT {
        (declared.cb_rect[0], declared.cb_rect[1], declared.cb_rect[2], declared.cb_rect[3])
    } else if declared.cb_index == CB_INLINE {
        match inline_padding_box(declared.cb_rect[0] as usize, declared.cb_rect[1] as usize, c, inputs, boxes) {
            Some(b) => b,
            None => {
                failed.set(true);
                return;
            }
        }
    } else {
        let cb_i = declared.cb_index as usize;
        let cbn = inputs[cb_i].get();
        // (…its border box placed on the page, its borders still in its own frame)
        let [bt, br, bb, bl] = crate::writing_modes::physical_sides(cbn.wm, [cbn.bt, cbn.br, cbn.bb, cbn.bl]);
        let (w, h) = ((boxes[cb_i].w - bl - br).max(0.0), (boxes[cb_i].h - bt - bb).max(0.0));
        let (x, y) = (boxes[cb_i].x + bl, boxes[cb_i].y + bt);
        if declared.area_start < 0 {
            (x, y, w, h)
        } else {
            // (…the area of a grid the box names lines of, in the grid's own frame)
            let size = if crate::writing_modes::is_vertical(cbn.wm) { [h, w] } else { [w, h] };
            let [left, top, right, bottom] = declared.cb_rect;
            let [(left, right), (top, bottom)] = [(left, right, size[0]), (top, bottom, size[1])].map(|(start, end, full)| (if is_auto(start) { 0.0 } else { start }, if is_auto(end) { full } else { end }));
            let rect = crate::writing_modes::physical_rect(cbn.wm, [left, top, (right - left).max(0.0), (bottom - top).max(0.0)], size);
            area = Some(rect);
            (x + rect[0], y + rect[1], rect[2], rect[3])
        }
    };
    // (…or, placed by an anchor, the area of it that says: `Input::place_start`)
    let place: Option<&[f64]> = (declared.place_start >= 0).then(|| &grids[declared.place_start as usize..][..PLACE_LEN]);
    let on_page = |k: usize| place.map_or([page_cb.0, page_cb.1, page_cb.2, page_cb.3], |p| [page_cb.0 + p[k], page_cb.1 + p[k + 1], p[k + 2], p[k + 3]]);
    let [cb_x, cb_y, cb_w, cb_h] = frame.from_page(on_page(0));
    let [bounds_x, bounds_y, bounds_w, bounds_h] = frame.from_page(on_page(4));
    let [middle_x, middle_y, ..] = place.map_or([f64::NAN; 4], |p| frame.from_page([page_cb.0 + p[8], page_cb.1 + p[9], 0.0, 0.0]));
    // …which is what this box's percentages resolve against — its sizes and edges (`with_percent_sizes`) and its
    // insets — written back before it is measured.
    let n = declared.with_percent_sizes(cb_w, cb_h);
    // (…its edges of that block's own inline size, whichever way its parent's lines run)
    let n = if n.cb_block_axis_is_x { n.with_percent_edges(cb_h) } else { n };
    inputs[c].set(n);
    let [ft, fr, fb, fl] = n.inset_frac;
    let [top_m, right_m, bottom_m, left_m] = n.inset_math;
    let (top, right, bottom, left) = (
        bounded(n.inset_top + ft * cb_h, top_m, cb_h),
        bounded(n.inset_right + fr * cb_w, right_m, cb_w),
        bounded(n.inset_bottom + fb * cb_h, bottom_m, cb_h),
        bounded(n.inset_left + fl * cb_w, left_m, cb_w),
    );
    let (ml, mr, mt, mb) = (Input::m(n.ml), Input::m(n.mr), Input::m(n.mt), Input::m(n.mb));
    // (…the box filling the room between BOTH insets of an axis — or, where its own alignment says another, its own size
    // placed in it, whatever its margins: CSS Positioned Layout 3 §4.1)
    let am = n.auto_margins;
    let (between, between_v) = (!is_auto(left) && !is_auto(right), !is_auto(top) && !is_auto(bottom));
    let fills = |axis: usize| n.inset_self[axis] & !(GRID_REVERSED | GRID_UNSAFE) == GRID_STRETCH;
    let (stretched, stretched_v) = (between && fills(0), between_v && fills(1));
    let or0 = |v: f64| if is_auto(v) { 0.0 } else { v };
    // (…insets that cross giving way at the end its containing block's flow has)
    let from_far = |axis: usize| n.inset_self[axis] & GRID_REVERSED != 0;
    let left = if between && from_far(0) { left.min(cb_w - right) } else { left };
    let top = if between_v && from_far(1) { top.min(cb_h - bottom) } else { top };
    let avail_w = (cb_w - or0(left) - or0(right)).max(0.0);
    let avail_h = if between_v { (cb_h - top - bottom).max(0.0) } else { 0.0 };
    // The static position its parent recorded (relative to the parent's border box), read before the box is sized.
    let (static_rx, static_ry, static_w, static_h) = (boxes[c].x, boxes[c].y, boxes[c].w, boxes[c].h);
    // Between BOTH insets the room is what they leave less the box's own margins — what an auto width fills and what an
    // intrinsic-size keyword measures against. A keyword width is no `auto`, though: it takes its own figure of that
    // room rather than filling it.
    // (…and with neither inset given, what is left past its static position: "set 'left' to the static position", CSS 2.2
    // §10.3.7 — the edge the content of a flex or grid container starts at, wherever its alignment puts the box in that:
    // Firefox, and Chrome where it is the start)
    let pn = inputs[parent].get();
    let boxed = matches!(pn.display, DISPLAY_FLEX | DISPLAY_GRID);
    let in_area = pn.display == DISPLAY_GRID && n.cb_index == parent as i32;
    let from_right = pn.from_right() && pn.display != DISPLAY_TABLE;
    // (…in a block container its own alignment is in the lines' room across, and at the one place down: CSS Positioned
    // Layout 3 §3.5.3; one among text in the height of its line, and at the one place along it, a block-level one in as much
    // under the line it ends: Chrome — the room it has what is from the edge it is at there to its containing block's on the
    // other side, or as far from its middle as the nearer one is, both ways, §3.5.1)
    let in_line = pn.display == DISPLAY_TEXT_BLOCK;
    // (…but an inline-level one's not where no line has opened, in Chrome and Firefox; and at the end where the text runs against
    // the lines' direction, it is on the side it is on at their start, in both)
    let unaligned = |axis: usize| boxed || n.static_corner != 0 || in_line && !n.block_level && static_h == 0.0
        || in_line && axis == 0 && static_w > 0.0 && n.grid_self[0] & GRID_END != GRID_CENTER;
    let aligned = |axis: usize| if unaligned(axis) { GRID_STRETCH } else { n.grid_self[axis] };
    let lines = [pn.bl + pn.pl, frame.size[0] - pn.br - pn.pr];
    // (…in the columns of a multi-column container, one of them wide)
    let column = match pn.column_plan(lines[1] - lines[0]).map(|plan| plan.width) {
        Some(width) if from_right => [lines[1] - width, lines[1]],
        Some(width) => [lines[0], lines[0] + width],
        None => lines,
    };
    let between_static = |align: u8, [start, end]: [f64; 2], size: f64| match align & GRID_END {
        GRID_START => Some([start, size - start]),
        GRID_END => Some([0.0, end]),
        GRID_CENTER => {
            let middle = (start + end) / 2.0;
            let half = middle.min(size - middle);
            Some([middle - half, 2.0 * half])
        }
        _ => None,
    };
    let (along, line_h) = if in_line { ([static_rx; 2], static_h) } else { (column, 0.0) };
    let static_across = between_static(aligned(0), along.map(|x| x - cb_x), cb_w).filter(|_| is_auto(left) && is_auto(right));
    let static_down = between_static(aligned(1), [static_ry, static_ry + line_h].map(|y| y - cb_y), cb_h).filter(|_| is_auto(top) && is_auto(bottom));
    let past_static = if n.static_corner != 0 || !is_auto(left) || !is_auto(right) || in_area {
        avail_w
    } else if let Some([_, room]) = static_across {
        room
    } else if from_right {
        (if boxed { lines[1] } else { static_rx }) - cb_x
    } else {
        cb_x + cb_w - if boxed { lines[0] } else { static_rx }
    };
    // (…a `stretch` size what its insets, or its static position, leave of its containing block)
    let room_h = if n.static_corner != 0 || !is_auto(top) || !is_auto(bottom) || in_area {
        cb_h - or0(top) - or0(bottom)
    } else if let Some([_, room]) = static_down {
        room
    } else {
        cb_y + cb_h - if boxed { pn.bt + pn.pt } else { static_ry }
    };
    // (…and what an orthogonal box's lines have, the size its containing block has along them less those too)
    let n = if n.orthogonal { Input { orth_room: room_h.max(0.0), ..n } } else { n };
    inputs[c].set(n.stretched_to(past_static.max(0.0), room_h.max(0.0)));
    resolve_keyword_bounds(c, avail_w, inputs, runs, run_texts, grids, children, failed);
    let n = inputs[c].get();
    // (…its sizes as its containing block's flow reads them, an orthogonal box's turned: `Input::outer`)
    let o = n.outer();
    let fill_w = (past_static - ml - mr).max(0.0);
    // A box with a preferred aspect ratio takes its height through it from a width it has — declared, or between its
    // insets — whatever its block insets say (Chrome and Firefox: `top: 0; bottom: 0; width: 40px; aspect-ratio: 2` is
    // 40 x 20); with neither, its width through it from the height its block insets stretch it to (`top: 0; bottom: 0;
    // aspect-ratio: 1` in a 300px box is 300 x 300).
    let ratio_sets_height = n.aspect > 0.0 && (!is_auto(o.width) || stretched);
    // …a REPLACED box excepted: its height is its own intrinsic size, which §10.6.5 keeps whatever the insets say — a form
    // control is none, and fills the room as any box does (Chrome and Firefox: an `inset: 0` checkbox over a card is as large
    // as the card), its preferred ratio too, but for an image button's image, the one of them with a natural ratio and
    // no baseline of a control's. An intrinsic-size height is no `auto` either: it is the content's, between the insets or
    // not, and the auto margins centre it in what is left.
    let replaced = n.replaced && !(n.form_control && (!n.ratio || n.control_baseline != 0));
    let as_box = Input { replaced, ..n };
    let fills_v = stretched_v && is_auto(o.height) && o.height_kw == 0 && !replaced && !ratio_sets_height;
    let imposed = if fills_v { (avail_h - mt - mb).max(0.0) } else { f64::NAN };
    // (…no shorter than its content where it has a ratio and its `min-height` is `auto`: the automatic minimum, CSS Sizing 4
    // §4.3 — Chrome's and Firefox's `top: 0; bottom: 0; aspect-ratio: 1` box of a 22px line in a 10px block is 10 x 22)
    if fills_v && n.aspect > 0.0 && !n.scroll_container() && n.has_automatic_min_h() {
        inputs[c].set(Input { height_is_floor: true, ..n });
    }
    // (…the height it has while its width is asked, which a percentage in it may hang on)
    let sized = n.with_outer_height(imposed);
    let mut held = Held::new(inputs);
    if !is_auto(imposed) {
        held.hold(c, sized);
    }
    // (…a vertical replaced box of a ratio alone has its width of its height, whatever its inline insets say)
    let of_ratio = n.replaced && n.ratio_only;
    let auto_w = if (stretched && o.width_kw == 0 && !(of_ratio && n.orthogonal)) || (of_ratio && !n.orthogonal) {
        // (…the room its content has none of where its own edges are wider than it)
        within_height_bounds(&as_box.outer(), fill_w.max(o.edges_x()))
    } else if !is_auto(o.width) {
        // A DECLARED width: `used_width` answers from the declaration and discards `auto_w`, so the
        // shrink-to-fit measure is not merely wasted work (an O(subtree) walk per out-of-flow box) — asked, it
        // can fail the pass over a figure nobody reads. The record's `decl_w` is basis-less, so a PERCENTAGE
        // width reads as `auto` inside `intrinsic_widths` and the walk it short-circuits for a length runs
        // after all: a `position: absolute; width: 50%` box holding something the intrinsic measure does not
        // model would decline the whole pass.
        0.0
    } else {
        // …an AUTO width shrinks to fit the room its insets leave, and an intrinsic-size KEYWORD asks its own
        // figure of it (`content_sized_width`: `fit-content` is the room clamped between the box's min- and
        // max-content), less its margins (CSS 2.2 §10.3.7).
        match content_sized_width(c, fill_w, inputs, runs, run_texts, grids, children) {
            Some(w) => w,
            None => {
                failed.set(true);
                0.0
            }
        }
    };
    let sized = Input { replaced: if stretched || (fills_v && n.aspect > 0.0) { replaced } else { n.replaced }, ..sized };
    let w = ratio_floor(c, used_width(&sized, auto_w), inputs, runs, run_texts, grids, children);
    // (…and the height its ratio makes of that where the width's own bounds hold it off the one the insets' height makes:
    // Chrome's and Firefox's `top: 0; bottom: 0; aspect-ratio: 2; max-width: 140px` box in 100px is 140 x 70)
    let bounded_by = |bound: f64| !is_auto(bound) && w == bound;
    let imposed = match ratio_width(&sized).filter(|&of_height| fills_v && of_height != w) {
        Some(_) if { let (least, most) = sized.width_bounds(); bounded_by(least) || bounded_by(most) } => as_box.ratio_height(w).unwrap_or(imposed),
        _ => imposed,
    };
    // (…and an orthogonal one's height, its inline size, that same ratio's of the width its insets stretch it to)
    let imposed = if n.orthogonal && ratio_sets_height && o.height_kw == 0 { o.ratio_height(w).unwrap_or(imposed) } else { imposed };
    drop(held);
    measure(c, w, imposed, inputs, runs, run_texts, grids, children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0);
    // (…the size it was laid out at, which a table's columns can have grown past the width asked)
    let size = [boxes[c].w, boxes[c].h];
    let [w, h] = boxes[c].placed_size();
    // (…that limit its containing block's edges, but none where a scroll container's scrolling gets to what is past them)
    let scrollable = declared.out_of_flow != OOF_FIXED && (declared.cb_index == CB_RECT || declared.cb_index >= 0 && inputs[declared.cb_index as usize].get().scroll_container());
    let limits = |axis: usize, start: f64, size: f64| match from_far(axis) {
        _ if !scrollable => [start, start + size],
        true => [f64::NEG_INFINITY, start + size],
        false => [start, f64::INFINITY],
    };
    let across = between.then(|| between_insets(w, [left, avail_w], limits(0, bounds_x - cb_x, bounds_w), middle_x - cb_x, [ml, mr], [am & 1 != 0, am & 2 != 0], n.inset_self[0], !n.cb_block_axis_is_x));
    let down = between_v.then(|| between_insets(h, [top, avail_h], limits(1, bounds_y - cb_y, bounds_h), middle_y - cb_y, [mt, mb], [am & 4 != 0, am & 8 != 0], n.inset_self[1], n.cb_block_axis_is_x));
    let [mx_lead, mx_trail] = across.map_or([ml, mr], |(_, margins)| margins);
    let [my_lead, my_trail] = down.map_or([mt, mb], |(_, margins)| margins);
    // The static position, in absolute coordinates: the parent's origin plus what it recorded, where the box's MARGIN
    // edge goes (§10.6.4) — a corner of its containing block for a box in the top layer (`static_corner`) — or, for a
    // flex container, the box aligned as the line's sole item (§4.1: justify-content along the main axis, its own
    // align-self across, its MARGIN box being what is aligned).
    let pn = inputs[parent].get();
    let (px, py) = (0.0, 0.0);
    let [parent_w, parent_h] = frame.size;
    let (static_x, static_y) = if n.static_corner == STATIC_CORNER_MARKER {
        // An OUTSIDE marker, its containing block its item (walk.rs `marker_record`): its end margin edge against the item's
        // content edge on the start side, its first baseline on the item's — its top on the content's, where the item has
        // none (Chrome and Firefox). Horizontal writing modes only, so far: a vertical item's start side is its top.
        let item = inputs[declared.cb_index as usize].get();
        let x = if item.from_right() { cb_x + cb_w - item.pr + mx_lead } else { cb_x + item.pl - w - mx_trail };
        let item_y = frame.from_page([boxes[declared.cb_index as usize].x, boxes[declared.cb_index as usize].y, boxes[declared.cb_index as usize].w, boxes[declared.cb_index as usize].h])[1];
        let y = match boxes[declared.cb_index as usize].first_baseline {
            Some(b) => item_y + b - boxes[c].first_baseline.unwrap_or(h),
            None => cb_y + item.pt + my_lead,
        };
        (x, y)
    } else if n.static_corner == STATIC_CORNER_LEFT {
        (cb_x + mx_lead, cb_y + my_lead)
    } else if n.static_corner == STATIC_CORNER_RIGHT {
        (cb_x + cb_w - w - mx_trail, cb_y + my_lead)
    } else if pn.display == DISPLAY_FLEX {
        let (ix, iy) = (px + pn.bl + pn.pl, py + pn.bt + pn.pt);
        let inner_w = pn.content_w(parent_w);
        let inner_h = (parent_h - pn.edges_y()).max(0.0);
        let (main_size, cross_size) = if pn.flex_main_is_x { (inner_w, inner_h) } else { (inner_h, inner_w) };
        let main_box = if pn.flex_main_is_x { w } else { h };
        // The leading main margin is the one on the main-START side (the far physical side on a reversed axis).
        let (main_lead, main_item) = if pn.flex_main_is_x {
            (if pn.flex_main_reverse { mr } else { ml }, w + ml + mr)
        } else {
            (if pn.flex_main_reverse { mb } else { mt }, h + mt + mb)
        };
        // A cross axis that runs from the far physical edge back — an rtl COLUMN, a `*-rl` ROW, anything
        // under `wrap-reverse` — puts its cross-start at the far edge: the leading cross margin is the one on
        // that side and the cross offset is measured back from it (`along`).
        let cross_far = pn.flex_cross_far;
        let (cross_lead, cross_item) = if pn.flex_main_is_x {
            (if cross_far { mb } else { mt }, h + mt + mb)
        } else {
            (if cross_far { mr } else { ml }, w + ml + mr)
        };
        let main = static_justify_lead(pn.flex_justify, main_size - main_item) + main_lead;
        let cross_free = cross_size - cross_item;
        let cross = match n.flex_cross_align {
            1 => cross_free / 2.0,
            2 => cross_free,
            _ => 0.0,
        } + cross_lead;
        let along = |reversed: bool, size: f64, from_start: f64, item: f64| if reversed { size - from_start - item } else { from_start };
        if pn.flex_main_is_x {
            (ix + along(pn.flex_main_reverse, inner_w, main, main_box), iy + along(cross_far, inner_h, cross, h))
        } else {
            (ix + along(cross_far, inner_w, cross, w), iy + along(pn.flex_main_reverse, inner_h, main, main_box))
        }
    } else if pn.display == DISPLAY_GRID {
        // …or for a grid container the box aligned by its own `justify-self` and `align-self`, as its sole item: in its
        // content box, or — its containing block — in the area the box is in there (CSS Grid 2 §10.1, §10.2; Chrome and
        // Firefox).
        let (at_x, at_y, room_w, room_h) = if n.cb_index == parent as i32 {
            (cb_x, cb_y, cb_w, cb_h)
        } else {
            (px + pn.bl + pn.pl, py + pn.bt + pn.pt, pn.content_w(parent_w), (parent_h - pn.edges_y()).max(0.0))
        };
        let (x, _) = item_place(w, room_w, [ml, mr], [false; 2], n.grid_self[0], pn.from_right());
        let (y, _) = item_place(h, room_h, [mt, mb], [false; 2], n.grid_self[1], false);
        (at_x + x, at_y + y)
    } else if from_right {
        // …and an inline axis running from the RIGHT puts the static corner at the content's right edge, less
        // the box (`from_right`, which asks for that physical side — a vertical mode's rtl has none).
        // KNOWN GAP: a TABLE is the one container that does NOT — an rtl table leaves an out-of-flow child at its
        // content's LEFT edge, where Chrome puts it at the right, like every other rtl container.
        (px + static_rx - w - mx_trail, py + static_ry + my_lead)
    } else {
        (px + static_rx + mx_lead, py + static_ry + my_lead)
    };
    // (…a `safe` one kept in that room, from the side its containing block's lines start at where it is longer: Chrome — any
    // other where its alignment puts it whatever it overflows, §4.3)
    let in_static = |axis: usize, size: f64, room: [f64; 2], margins: [f64; 2]| {
        let overflow = if aligned(axis) & GRID_SAFE != 0 { 0 } else { GRID_UNSAFE };
        let run_back = if from_far(axis) { GRID_REVERSED } else { 0 };
        between_insets(size, room, [0.0; 2], f64::NAN, margins, [false; 2], aligned(axis) | overflow | run_back, axis == 0).0
    };
    let static_x = static_across.map_or(static_x, |room| cb_x + in_static(0, w, room, [mx_lead, mx_trail]));
    let static_y = static_down.map_or(static_y, |room| cb_y + in_static(1, h, room, [my_lead, my_trail]));
    let x = if let Some((at, _)) = across {
        cb_x + at
    } else if !is_auto(left) {
        cb_x + left + mx_lead
    } else if !is_auto(right) {
        cb_x + cb_w - right - w - mx_trail
    } else {
        static_x
    };
    let y = if let Some((at, _)) = down {
        cb_y + at
    } else if !is_auto(top) {
        cb_y + top + my_lead
    } else if !is_auto(bottom) {
        cb_y + cb_h - bottom - h - my_trail
    } else {
        static_y
    };
    boxes[c].used_margins = if am != 0 { Some([my_lead, mx_trail, my_trail, mx_lead]) } else { None };
    boxes[c].area = area;
    let n = inputs[c].get();
    let own = frame.place(&mut boxes[c], [x, y, size[0], size[1]], &n);
    let [left, top, across, down] = frame.to_page([static_x - mx_lead, static_y - my_lead, size[0] + mx_lead + mx_trail, size[1] + my_lead + my_trail]);
    let (x, y) = (boxes[c].x, boxes[c].y);
    boxes[c].static_at = [left - x, top - y, left + across - x, top + down - y];
    place_contents(c, own, inputs, runs, run_texts, grids, children, boxes, failed);
}

// An `<svg>`'s `<foreignObject>` (walk.rs `foreign_object`), laid out at the border box its geometry gives it in the content
// box of the `<svg>`, `parent` — `cb_rect`, and `inset_frac` of that content box's size, or `inset_math`'s program at it.
#[allow(clippy::too_many_arguments)]
fn place_foreign(
    c: usize,
    parent: usize,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    boxes: &mut [Box],
    failed: &std::cell::Cell<bool>,
) {
    let svg = inputs[parent].get();
    let [top, right, bottom, left] = crate::writing_modes::physical_sides(svg.wm, [svg.bt + svg.pt, svg.br + svg.pr, svg.bb + svg.pb, svg.bl + svg.pl]);
    let room = [(boxes[parent].w - left - right).max(0.0), (boxes[parent].h - top - bottom).max(0.0)];
    let n = inputs[c].get();
    let [x, y, w, h]: [f64; 4] = std::array::from_fn(|k| bounded(n.cb_rect[k] + n.inset_frac[k] * room[k % 2], n.inset_math[k], room[k % 2]));
    let (w, h) = (w.max(0.0), h.max(0.0));
    let (across, down) = if crate::writing_modes::is_vertical(n.wm) { (h, w) } else { (w, h) };
    let n = Input { width: across, height: down, basis_w: room[0], ..n.with_percent_edges(room[0]) };
    inputs[c].set(n);
    measure(c, across, down, inputs, runs, run_texts, grids, children, boxes, failed, &mut FloatCtx::new(), 0.0, 0.0);
    let page = Frame { origin: [boxes[parent].x + left, boxes[parent].y + top], wm: crate::writing_modes::WM_HORIZONTAL_TB, size: room };
    let own = page.place(&mut boxes[c], [x, y, w, h], &n);
    place_contents(c, own, inputs, runs, run_texts, grids, children, boxes, failed);
}

// Resolve a block's BORDER-BOX width against containing-block content width `cb_w`. auto → fill the CB
// (minus this box's own horizontal margins); a declared width is content-box unless box-sizing:border-box,
// then converted to border-box; clamped by min/max (which are treated in the same box model).
fn resolve_width(n: &Input, cb_w: f64) -> f64 {
    // auto: fill the containing block, less horizontal margins (auto margins count 0 in L1).
    used_width(n, within_height_bounds(n, (cb_w - Input::m(n.ml) - Input::m(n.mr)).max(0.0)))
}
// What an AUTO width becomes for a box sized from its own CONTENT in `room` of inline space — shrink-to-fit
// (CSS 2.1 §10.3.5): its min-content, widened to the room, capped at its max-content. Both figures carry the
// percentage part of the box's own edges, which an intrinsic CONTRIBUTION reads as nothing and a USED size
// puts back (`pct_edges_x`). `None` where the subtree is not measurable; each caller decides what that
// means (a whole-pass failure, or `?` out of its own sizing). What `room` is differs by caller.
fn shrink_to_fit_width(
    c: usize,
    room: f64,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
) -> Option<f64> {
    let k = inputs[c].get();
    // (…a replaced box of a ratio alone, with no size to shrink to, takes the room)
    if k.replaced && k.ratio_only {
        return Some(k.ratio_room(room));
    }
    let (imin, imax) = if k.display == DISPLAY_TABLE && !k.orthogonal {
        // (…of a table, as its own layout has it, whatever its percentage columns add to its container)
        let mut held = Held::new(inputs);
        held.hold(c, Input { pct_columns: PCT_COLUMNS_OWN, ..k });
        remembered_widths(c, IwMemo::key(&k).wrapping_add(7), || intrinsic_widths_of(c, inputs, runs, run_texts, grids, children))?
    } else {
        intrinsic_widths(c, inputs, runs, run_texts, grids, children)?
    };
    // (…an orthogonal flow root's across its parent, which its figures are of: `Input::outer`)
    let pct = k.outer().pct_edges_x();
    Some((imin + pct).max(room).min(imax + pct))
}
// The BORDER-BOX width an in-flow BLOCK-LEVEL child uses, given the inline room its containing block leaves it
// (`avail` — the content width, or the band a float narrows it to). Normally that is the containing block's
// room (`resolve_width`); a box whose own block axis is the HORIZONTAL one (a vertical `writing-mode`) has no
// inline size to fill there, so its auto width comes from its own content instead. `None` here means the
// subtree holds something the intrinsic measure does not model — fail the pass rather than answer with a width
// nothing measured.
#[allow(clippy::too_many_arguments)]
fn block_child_width(
    c: usize,
    avail: f64,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
    failed: &std::cell::Cell<bool>,
) -> f64 {
    let mut cn = inputs[c].get();
    // (…a `stretch` one's the room beside the floats it is kept off, as an `auto` one's is)
    if cn.stretch_sizes[0] && !cn.orthogonal {
        cn.width = cn.stretched_to(avail, f64::NAN).width;
    }
    let cn = &cn;
    // A box sized from its OWN CONTENT here rather than from the room on offer: an intrinsic-size KEYWORD, an orthogonal
    // flow root — whose width here is its block size, which its content gives it (`used_width`) — and a `<button>`, which
    // is as wide as its content wants whatever display it has and however much room it is given (HTML's button layout IS
    // the shrink-to-fit algorithm). A block-level one filling its container would be 900px of clickable target where
    // Chrome draws 132.
    let content_sized = cn.width_kw != 0 || cn.orthogonal || (is_auto(cn.width) && cn.is_button);
    if !content_sized {
        return ratio_floor(c, resolve_width(cn, avail), inputs, runs, run_texts, grids, children);
    }
    let room = (avail - Input::m(cn.ml) - Input::m(cn.mr)).max(0.0);
    match content_sized_width(c, room, inputs, runs, run_texts, grids, children) {
        Some(w) => ratio_floor(c, used_width(cn, w), inputs, runs, run_texts, grids, children),
        None => {
            failed.set(true);
            0.0
        }
    }
}
// A width a box's preferred aspect ratio gave it (`ratio_width`) floored at its content's min-content where its
// `min-width` is `auto` and it shows its overflow — the automatic minimum size (CSS Sizing 4 §4.3), no more than its
// `max-width`: Chrome's `height: 100px; aspect-ratio: 1/2` box around a 100px-wide child is 100 wide, not 50. Any other
// width as it is — an orthogonal flow root's too, its block size, which its own layout made of its ratio already.
fn ratio_floor(c: usize, w: f64, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> f64 {
    if inputs[c].get().orthogonal { w } else { own_ratio_floor(c, w, inputs, runs, run_texts, grids, children) }
}
// …and in its own frame.
fn own_ratio_floor(c: usize, w: f64, inputs: &[Cell<Input>], runs: &[Run], run_texts: &[RunText], grids: &[f64], children: &[Vec<usize>]) -> f64 {
    // (…a box of no ratio, as nearly every one is, with its record not copied to say so)
    if !(inputs[c].get().aspect > 0.0) {
        return w;
    }
    let n = inputs[c].get();
    if !is_auto(n.width) || n.replaced || ratio_width(&n).is_none() || !is_auto(n.min_w) || n.bound_kw[0] != 0 || n.scroll_container() {
        return w;
    }
    let content = content_min_width(c, &n, inputs, runs, run_texts, grids, children);
    let (_, max) = n.width_bounds();
    content.map_or(w, |content| w.max(if is_auto(max) { content } else { content.min(max) }))
}
// What a box sized from its OWN CONTENT comes to in `room` of inline space: an intrinsic-size KEYWORD asks for its
// min-content, its max-content, or — `fit-content` — the room clamped between the two; no keyword is the shrink-to-fit rule, which is `fit-content` by another name
// and what a float's `auto` width means (§10.3.5), and a vertical writing mode's auto width again. Each
// figure carries the percentage part of the box's own edges back (`pct_edges_x`, which an intrinsic
// CONTRIBUTION leaves out). `None` where the subtree is not measurable — the caller decides.
#[allow(clippy::too_many_arguments)]
fn content_sized_width(
    c: usize,
    room: f64,
    inputs: &[Cell<Input>],
    runs: &[Run],
    run_texts: &[RunText],
    grids: &[f64],
    children: &[Vec<usize>],
) -> Option<f64> {
    let cn = &inputs[c].get();
    // (…an orthogonal flow root's keyword is of its INLINE size, which its parent's width is not, and a replaced box of a
    // ratio alone has no figure to name)
    match if cn.orthogonal || (cn.replaced && cn.ratio_only) { 0 } else { cn.width_kw } {
        0 => shrink_to_fit_width(c, room, inputs, runs, run_texts, grids, children),
        kw => intrinsic_widths(c, inputs, runs, run_texts, grids, children)
            .map(|(imin, imax)| keyword_width(kw, imin, imax, room, cn.pct_edges_x())),
    }
}
// …the keyword arithmetic alone, over a pair already in hand: `min-content` and `max-content` take their side
// outright and `fit-content` takes the room clamped between them — min-content winning where the two figures
// cross (a negative margin can take max-content under the widest piece). Each carries back the percentage part
// of the box's own edges, which an intrinsic CONTRIBUTION leaves out. `stretch` is the room, its margins taken off
// already (CSS Sizing 4 §3.1: the stretch-fit size). Shared with `measure_table`'s caption.
fn keyword_width(kw: u8, imin: f64, imax: f64, room: f64, pct: f64) -> f64 {
    match kw {
        1 => imin + pct,
        2 => imax + pct,
        3 => (room - pct).min(imax).max(imin) + pct,
        _ => room,
    }
}
// The BORDER-BOX width a box uses given what an AUTO width would be (`auto_w`: the containing block's room in
// block flow, or a content size where the box is sized from its own
// content there — a vertical writing mode, a flex column item, an out-of-flow or atomic box —
// `shrink_to_fit_width`): a declared width converted to border-box, else `auto_w`, clamped by min/max-width
// (same box model).
// An automatic WIDTH through a preferred aspect ratio from a definite height (CSS Sizing 4 §4.2), as a border-box
// width — the ratio's box the box-sizing one, or the content box for `auto && <ratio>` — the height clamped by its
// min/max first: Chrome's `height: 100px; aspect-ratio: 1/1` block is 100 wide, not its container's width.
fn ratio_width(n: &Input) -> Option<f64> {
    if !(n.aspect > 0.0) || is_auto(n.height) || n.item_auto_height || n.stretch[0] {
        return None;
    }
    let border_h = clamp_min_max(n.border_height(n.height), n.border_height(n.min_h), n.border_height(n.max_h)).max(n.least_height());
    Some(if n.aspect_content || !n.border_box {
        (border_h - n.sized_edges_y()).max(0.0) * n.aspect + n.edges_x()
    } else {
        border_h * n.aspect
    })
}
// …and the one it makes of a bound on the height of a box whose height is its own, its `min-height` or `max-height` `h`.
fn height_bound_width(n: &Input, h: f64) -> Option<f64> {
    let asks = h >= 0.0 && !n.replaced && is_auto(n.height) && is_auto(n.decl_w);
    asks.then(|| ratio_width(&Input { height: h, item_auto_height: false, ..*n })).flatten()
}
// …and the width those make of `w`, an automatic one (CSS Sizing 4 §4.4: the transferred minimum over the transferred
// maximum): Chrome's and Firefox's `aspect-ratio: 2; max-height: 11px` block in 60px is 22 wide. None for a grid item
// stretched across, whose width its area gives it and whose height its ratio makes of that (CSS Sizing 4 §4.4 transfers
// the bounds of the ratio-determining axis to the ratio-dependent one, not back): Chrome's `justify-self: stretch;
// aspect-ratio: 1; min-height: 82px` item in a 60px column is 60 x 82 — Firefox's 82 wide — though its contribution grows
// an `auto` column to 82 in both (grid.rs `column_contributions`).
fn within_height_bounds(n: &Input, w: f64) -> f64 {
    let (least, most) = (height_bound_width(n, n.min_h), height_bound_width(n, n.max_h));
    w.min(most.unwrap_or(f64::INFINITY)).max(least.unwrap_or(0.0))
}
// The border-box width of a box stretched across `room`, within its least and its most.
fn stretched_width(n: &Input, room: f64) -> f64 {
    let (least, most) = n.width_bounds();
    clamp_min_max(room, least, most).max(n.edges_x())
}
// …as its PARENT lays it out: an orthogonal flow root's width there is its block size (its own frame's height), declared
// or `auto_w`, within its min / max-height.
fn used_width(n: &Input, auto_w: f64) -> f64 {
    if n.orthogonal {
        // (…that size what its ratio made of its inline size where `auto_w` is, its content's floor under it: `with_ratio_height`)
        let outer = n.outer();
        own_used_width(&if n.replaced { outer } else { Input { aspect: 0.0, ..outer } }, auto_w)
    } else {
        own_used_width(n, auto_w)
    }
}
// …and in its own frame.
fn own_used_width(n: &Input, auto_w: f64) -> f64 {
    if n.replaced {
        return replaced_box(n, auto_w).0;
    }
    let border_w = if is_auto(n.width) {
        ratio_width(n).unwrap_or(auto_w)
    } else if n.border_box {
        n.width
    } else {
        n.width + n.edges_x()
    };
    let (least, most) = n.width_bounds();
    let w = clamp_min_max(border_w, least, most);
    // A BORDER box is never smaller than the border and padding inside it — the content box floors at zero, it
    // does not go negative, whether its width is declared or the room it fills. The floor comes LAST, AFTER the clamp: a
    // `max-width` below the box's own edges clamps the width under them and the floor lifts it back
    // (`box-sizing: border-box; padding: 0 10px; max-width: 5px` is 20 wide in Chrome, not 5). Floored first,
    // the max would clamp it below its own padding again.
    w.max(n.edges_x())
}


#[cfg(test)]
mod tests {
    use super::*;

    // The surplus past max-content goes to the columns given no width — by their max-content, else equally — and to
    // the ones given one only where every column was (Chrome 158: 300 + 400, 300 + 200 + 200, 525 + 175 of 700).
    #[test]
    fn a_tables_surplus_goes_to_its_unconstrained_columns() {
        let cols = |max: &[f64], spec: &[f64], pct: &[f64], cells: &[bool]| TableCols {
            min: max.to_vec(),
            max: max.to_vec(),
            pct: pct.to_vec(),
            given: spec.iter().map(|s| !s.is_nan()).collect(),
            cells: cells.to_vec()
        };
        let auto = f64::NAN;
        assert_eq!(distribute_columns(&cols(&[300.0, 0.0], &[300.0, auto], &[0.0, 0.0], &[true, true]), 700.0), [300.0, 400.0]);
        assert_eq!(distribute_columns(&cols(&[300.0, 0.0, 0.0], &[300.0, auto, auto], &[0.0; 3], &[true; 3]), 700.0), [300.0, 200.0, 200.0]);
        assert_eq!(distribute_columns(&cols(&[300.0, 100.0], &[300.0, 100.0], &[0.0, 0.0], &[true, true]), 700.0), [525.0, 175.0]);
        assert_eq!(distribute_columns(&cols(&[300.0, 100.0], &[300.0, auto], &[0.0, 0.0], &[true, true]), 700.0), [300.0, 400.0]);
        // (…no share for a `<col>` no cell is in; a `width: 0` column given a length; a length's column before a
        // percentage's; percentages by their fractions)
        assert_eq!(distribute_columns(&cols(&[300.0, 0.0, 0.0], &[300.0, auto, auto], &[0.0; 3], &[true, true, false]), 700.0), [300.0, 400.0, 0.0]);
        assert_eq!(distribute_columns(&cols(&[300.0, 8.0, 0.0], &[300.0, 0.0, auto], &[0.0; 3], &[true; 3]), 700.0), [300.0, 8.0, 392.0]);
        assert_eq!(distribute_columns(&cols(&[100.0, 8.0], &[100.0, auto], &[0.0, 0.2], &[true, true]), 700.0), [560.0, 140.0]);
        assert_eq!(distribute_columns(&cols(&[8.0, 80.0], &[auto, auto], &[0.2, 0.1], &[true, true]), 700.0), [460.0, 240.0]);
    }

    fn blk(nid: f64, parent: i32) -> Input {
        Input {
            nid,
            parent,
            display: DISPLAY_BLOCK,
            border_box: false,
            width: f64::NAN,
            height: f64::NAN,
            min_w: f64::NAN,
            max_w: f64::NAN,
            min_h: f64::NAN,
            max_h: f64::NAN,
            mt: 0.0,
            mr: 0.0,
            mb: 0.0,
            ml: 0.0,
            pt: 0.0,
            pr: 0.0,
            pb: 0.0,
            pl: 0.0,
            bt: 0.0,
            br: 0.0,
            bb: 0.0,
            bl: 0.0,
            height_adjoins: true, // an auto height/min-height adjoins; overridden per test
            minh_adjoins: true,
            bottom_adjoins: true,
            run_start: -1,
            run_count: 0,
            strut_lh: 0.0,
            strut_asc: 0.0,
            ignores_strut: false,
            float_kind: 0,
            shape: 0,
            clear: 0,
            starts_bfc: false,
            flex_justify: 0,
            flex_main_gap: 0.0,
            flex_cross_align: 0,
            flex_main_is_x: true, // row by default
            flex_wrap: false,
            flex_balanced: false,
            flex_line_count: 1,
            flex_cross_flip: false,
            flex_align_content: 6, // stretch
            flex_cross_gap: 0.0,
            flex_main_reverse: false,
            flex_cross_far: false,
            rel_x: 0.0,
            rel_y: 0.0,
            rel_pct: [f64::NAN, f64::NAN, f64::NAN, f64::NAN, f64::NAN, 0.0, 0.0],
            rel_x_px: 0.0,
            rel_x_neg: false,
            chain_rel: [0.0; 3],
            chain_px: [0.0; 2],
            chain_shift: [0.0; 2],
            chain_math: [NO_MATH; 2],
            rel_math: [NO_MATH; 3],
            flex_item_auto: 0,
            out_of_flow: 0,
            block_level: false,
            static_corner: 0,
            sp_x: 0.0,
            sp_y: 0.0,
            cell_col: 0,
            cell_colspan: 1,
            cell_rowspan: 1,
            caption_side: 0,
            rtl: 0,
            text_align: LineAlign::default(),
            unicode_bidi: crate::bidi::BIDI_NORMAL,
            keeps_line: KEEPS_NO_LINE,
            marker_line: NO_MARKER,
            contained: false,
            line_clamp: 0,
            ws_mode: 0,
            item_auto_height: false,
            height_from_outside: false,
            height_is_own: false,
            lays_out_children: false,
            indent_frac: 0.0,
            grid_start: -1,
            decl_w: f64::NAN,
            decl_min_w: f64::NAN,
            decl_max_w: f64::NAN,
            decl_h: f64::NAN,
            decl_min_h: f64::NAN,
            decl_max_h: f64::NAN,
            flex_basis: f64::NAN,
            flex_grow: 0.0,
            decl_border_box: false,
            flex_shrink: 1.0,
            flex_basis_cb: f64::NAN,
            flex_basis_frac: f64::NAN,
            flex_basis_math: NO_MATH,
            pct_sizes: [f64::NAN; 6],
            stretch_sizes: [false; 6],
            pct_px: [0.0; 6],
            pct_math: [NO_MATH; 6],
            edge_frac: [0.0; 8],
            basis_w: f64::NAN,
            edge_px: [0.0; 8],
            edge_math: [NO_MATH; 8],
            inset_frac: [0.0; 4],
            inset_math: [NO_MATH; 4],
            flex_main_gap_frac: 0.0,
            flex_main_gap_math: NO_MATH,
            flex_cross_gap_math: NO_MATH,
            indent_math: NO_MATH,
            rows_math: [NO_MATH; 2],
            flex_cross_gap_frac: 0.0,
            flex_basis_kw: 0,
            scrolls_x: false,
            scrolls_y: false,
            clip: 0,
            is_button: false,
            block_align: 0,
            margin_trim: 0,
            self_sizes: false,
            orthogonal: false,
            wm: 0,
            subgrid_tracks: 0,
            central_lines: false,
            orth_room: f64::NAN,
            bounded_room: f64::NAN,
            decl_edges_x: 0.0,
            decl_edges_y: 0.0,
            decl_margin_x: 0.0,
            decl_margin_left: 0.0,
            cell_pct: f64::NAN,
            height_is_floor: false,
            aspect: 0.0,
            aspect_content: false,
            contain_size: [f64::NAN; 2],
            stretch: [false; 2],
            grid_self: [0, 0],
            inset_self: [0, 0],
            grid_justify: 0,
            grid_align: 0,
            cell_valign: 0,
            cell_pct_h_child: false,
            anon_group: false,
            group_pct_h: f64::NAN,
            looked_past: PAST_NONE,
            past_h: f64::NAN,
            pct_h_decl: false,
            pct_offset_y: false,
            row_height: f64::NAN,
            row_pct: f64::NAN,
            row_rank: 1,
            track_collapsed: false,
            first_line: false,
            table_fixed: false,
            pct_columns: 0,
            flex_stretch: false,
            stretches_auto_cross: false,
            flex_dir_reverse: false,
            replaced: false,
            ratio: false,
            ratio_only: false,
            form_control: false,
            compressible: [false; 2],
            control_baseline: 0,
            control_line_h: 0.0,
            control_line_asc: 0.0,
            text_overflows: false,
            beside: 0.0,
            cuts_lines: false,
            intrinsic_w: 0.0,
            intrinsic_h: 0.0,
            cb_index: CB_NONE,
            area_start: -1,
            place_start: -1,
            cb_block_axis_is_x: false,
            cb_rect: [0.0, 0.0, 0.0, 0.0],
            inset_top: f64::NAN,
            inset_right: f64::NAN,
            inset_bottom: f64::NAN,
            inset_left: f64::NAN,
            fits_content: 0,
            block_part: [-1, 0],
            column_count: 0,
            column_width: f32::NAN,
            breaks: 0,
            lines_kept: [2; 2],
            holds_block_parts: false,
            auto_margins: 0,
            legacy_align: 0,
            legend_align: 0,
            legend_spill: 0.0,
            indent_px: 0.0,
            indent_hanging: false,
            indent_each_line: false,
            indent_spent: false,
            width_kw: 0,
            height_kw: 0,
            height_bound_kw: [0; 2],
            bound_kw: [0; 2],
        }
    }

    fn boxes(o: Outcome) -> Vec<Box> {
        match o {
            Outcome::LaidOut(laid) => laid.boxes,
            Outcome::Unsupported => panic!("unexpected Unsupported"),
        }
    }

    #[test]
    fn two_blocks_stack_with_explicit_heights() {
        // root (auto) > [a h=50, b h=30], width fills 800.
        let mut a = blk(1.0, 0);
        a.height = 50.0;
        let mut b = blk(2.0, 0);
        b.height = 30.0;
        let inputs = vec![blk(0.0, -1), a, b];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[1], Box { cb_w: Some(800.0), edges: Some([0.0; 12]), ..Box::at(1.0, [0.0, 0.0, 800.0, 50.0]) });
        assert_eq!(bx[2], Box { cb_w: Some(800.0), edges: Some([0.0; 12]), ..Box::at(2.0, [0.0, 50.0, 800.0, 30.0]) });
        assert_eq!(bx[0].h, 80.0); // root auto height = 50 + 30
    }

    #[test]
    fn a_nan_origin_places_the_root_itself() {
        // The body: an `auto` pair centres it in the initial containing block, and its top margin collapses with
        // its first child's (5 against 16), both boxes starting 16 down.
        let mut root = blk(0.0, -1);
        root.width = 200.0;
        root.auto_margins = 3;
        root.mt = 5.0;
        let mut a = blk(1.0, 0);
        a.height = 10.0;
        a.mt = 16.0;
        let bx = boxes(layout_block(&[root, a], &[], &[], &[], &[], &[], f64::NAN, f64::NAN, 800.0, 600.0, 0, false));
        assert_eq!([bx[0].x, bx[0].y, bx[0].w], [300.0, 16.0, 200.0]);
        assert_eq!([bx[1].x, bx[1].y], [300.0, 16.0]);
        // …and in an rtl root element, from the right: its lead is its RIGHT margin.
        let mut root = blk(0.0, -1);
        root.width = 200.0;
        root.ml = 30.0;
        root.mr = 10.0;
        let bx = boxes(layout_block(&[root], &[], &[], &[], &[], &[], f64::NAN, f64::NAN, 800.0, 600.0, 0, true));
        assert_eq!([bx[0].x, bx[0].y], [590.0, 0.0]);
    }

    #[test]
    fn rtl_block_places_children_from_the_right() {
        // An rtl root (width 300) with a narrow fixed-width child (100, margin-right 20) and an auto-width child.
        // The fixed child's right edge sits at content_right - margin_right, so x = 300 - 100 - 20 = 180; the
        // auto-width child FILLS the width and lands back at content_left (x = 0), exercising the shared formula.
        let mut root = blk(0.0, -1);
        root.rtl = 1;
        let mut a = blk(1.0, 0);
        a.width = 100.0;
        a.height = 20.0;
        a.mr = 20.0;
        let mut b = blk(2.0, 0);
        b.height = 10.0; // auto width → fills 300
        let inputs = vec![root, a, b];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 300.0, 600.0, 0, false));
        assert_eq!([bx[1].x, bx[1].w], [180.0, 100.0]); // fixed child at the right, inset by its right margin
        assert_eq!([bx[2].x, bx[2].w], [0.0, 300.0]);   // auto-width child fills and sits at content-left
    }

    #[test]
    fn border_box_size_is_floored_at_its_edges() {
        // box-sizing:border-box with border+padding LARGER than the declared size: the content box can't go
        // below 0, so the border box is max(declared, edges) — width 100 vs edges 30 → 100; height 20 vs edges
        // 30 → 30 (Chrome grows it rather than keeping the too-small 20).
        let mut a = blk(1.0, 0);
        a.border_box = true;
        a.width = 100.0;
        a.height = 20.0;
        a.bt = 10.0; a.br = 10.0; a.bb = 10.0; a.bl = 10.0; // border 10 each side → edges 20
        a.pt = 5.0; a.pr = 5.0; a.pb = 5.0; a.pl = 5.0;     // padding 5 each side → +10 → edges_y = 30
        a.height_adjoins = false;
        a.bottom_adjoins = false;
        let inputs = vec![blk(0.0, -1), a];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[1].w, bx[1].h], [100.0, 30.0]); // width keeps 100 (> edges 30); height floored to 30
    }

    #[test]
    fn margins_padding_border_stack() {
        // a: margin-top 10, padding 5 all, border 2 all, height auto, one child h=20.
        let mut a = blk(1.0, 0);
        a.mt = 10.0;
        a.pt = 5.0;
        a.pb = 5.0;
        a.pl = 5.0;
        a.pr = 5.0;
        a.bt = 2.0;
        a.bb = 2.0;
        a.bl = 2.0;
        a.br = 2.0;
        let mut c = blk(2.0, 1);
        c.height = 20.0;
        let inputs = vec![blk(0.0, -1), a, c];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 100.0, 600.0, 0, false));
        // a is the first child of an OPEN-top root, so its margin-top collapses through the root and is
        // absorbed (§8.3.1) — a sits at the root's content top (y = 0), not pushed down by its own margin.
        // (This is what a body's first child does — the margin escapes to the top.) Border-box width =
        // 100 - 0 margins = 100; auto height = 20 + pt+pb+bt+bb = 34.
        assert_eq!(bx[1].y, 0.0);
        assert_eq!(bx[1].w, 100.0);
        assert_eq!(bx[1].h, 34.0);
        // child: x = a.x + bl + pl = 7, y = a.y + bt + pt = 7, width = content = 100 - 14 = 86
        assert_eq!(bx[2].x, 7.0);
        assert_eq!(bx[2].y, 7.0);
        assert_eq!(bx[2].w, 86.0);
    }

    #[test]
    fn border_box_width_and_min_max() {
        let mut a = blk(1.0, 0);
        a.border_box = true;
        a.width = 200.0;
        a.max_w = 150.0;
        a.height = 40.0;
        let inputs = vec![blk(0.0, -1), a];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[1].w, 150.0); // clamped by max-width (border-box)
    }

    #[test]
    fn declared_zero_height_empty_block_collapses_through() {
        // root > [A h:50; B h:0 mt:20 mb:40 (no bp, no children); C h:30]. A `height:0` box still adjoins
        // (§8.3.1), so B collapses through: A.mb/B.mt/B.mb/C.mt collapse to one 40px run. B sits at its
        // top-only (70), C follows the whole run (90). Regresses if collapse-through gates on `auto` alone.
        let mut a = blk(1.0, 0);
        a.height = 50.0;
        a.height_adjoins = false;
        a.bottom_adjoins = false;
        let mut b = blk(2.0, 0);
        b.height = 0.0;
        b.height_adjoins = true; // height:0 adjoins the THROUGH rule (auto or zero)
        b.bottom_adjoins = false; //  …but not the BOTTOM rule, which wants auto
        b.mt = 20.0;
        b.mb = 40.0;
        let mut c = blk(3.0, 0);
        c.height = 30.0;
        c.height_adjoins = false;
        c.bottom_adjoins = false;
        let inputs = vec![blk(0.0, -1), a, b, c];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[2].y, 70.0); // B placed at its top-only run (A.mb 0 vs B.mt 20)
        assert_eq!(bx[2].h, 0.0);
        assert_eq!(bx[3].y, 90.0); // C after the collapsed 40px run
        assert_eq!(bx[0].h, 120.0);
    }

    #[test]
    fn wrapper_whose_children_all_collapse_through_collapses_through() {
        // root > [A h:50 mb:10; P(auto, no bp, mt:30 mb:5) > empty div; C h:30 mt:20]. P has a child but
        // that child collapses through, so P does too: A.mb/P.mt/P.mb/C.mt collapse to 30 → C.y = 80.
        // Regresses if collapse-through requires a childless box.
        let mut a = blk(1.0, 0);
        a.height = 50.0;
        a.height_adjoins = false;
        a.bottom_adjoins = false;
        a.mb = 10.0;
        let mut p = blk(2.0, 0); // auto height, no border/padding
        p.mt = 30.0;
        p.mb = 5.0;
        let empty = blk(3.0, 2); // P's only child, empty → collapses through
        let mut c = blk(4.0, 0);
        c.height = 30.0;
        c.height_adjoins = false;
        c.bottom_adjoins = false;
        c.mt = 20.0;
        let inputs = vec![blk(0.0, -1), a, p, empty, c];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[4].y, 80.0); // C after the run collapsed through the empty wrapper
    }

    #[test]
    fn bfc_owner_contains_a_left_float() {
        // root > owner(overflow:hidden, auto height) > float(left, 80x120). The owner OWNS the float
        // context, so its auto height grows to contain the float (clearfix); the float sits at the
        // owner's content top-left and does not advance the flow.
        let mut owner = blk(1.0, 0);
        owner.starts_bfc = true;
        let mut f = blk(2.0, 1);
        f.float_kind = FLOAT_LEFT;
        f.width = 80.0;
        f.height = 120.0;
        f.height_adjoins = false;
        f.bottom_adjoins = false;
        let inputs = vec![blk(0.0, -1), owner, f];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[1].h, 120.0); // owner contains the float
        assert_eq!(bx[2], Box { cb_w: Some(800.0), edges: Some([0.0; 12]), ..Box::at(2.0, [0.0, 0.0, 80.0, 120.0]) });
    }

    #[test]
    fn two_left_floats_second_drops_when_it_does_not_fit() {
        // owner content width 200; two left floats 120 wide each — the second cannot sit beside the first
        // (240 > 200), so it drops below it (§9.5.1 rule 3).
        let mut owner = blk(1.0, 0);
        owner.starts_bfc = true;
        owner.width = 200.0;
        owner.height_adjoins = false;
        owner.bottom_adjoins = false;
        let mut a = blk(2.0, 1);
        a.float_kind = FLOAT_LEFT;
        a.width = 120.0;
        a.height = 40.0;
        a.height_adjoins = false;
        a.bottom_adjoins = false;
        let mut b = blk(3.0, 1);
        b.float_kind = FLOAT_LEFT;
        b.width = 120.0;
        b.height = 30.0;
        b.height_adjoins = false;
        b.bottom_adjoins = false;
        let inputs = vec![blk(0.0, -1), owner, a, b];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[2].y, 0.0); // first float at the top
        assert_eq!(bx[3].y, 40.0); // second drops below the first
        assert_eq!(bx[3].x, 0.0); // …back at the left edge
        assert_eq!(bx[1].h, 70.0); // owner contains both (40 + 30)
    }

    fn flex(nid: f64, parent: i32, width: f64) -> Input {
        let mut c = blk(nid, parent);
        c.display = DISPLAY_FLEX;
        c.border_box = true;
        c.width = width;
        c
    }
    fn item(nid: f64, parent: i32, w: f64, h: f64) -> Input {
        let mut c = blk(nid, parent);
        c.border_box = true; // its declared size, as a border box (the base `flex_row_sizes` reads)
        c.width = w;
        c.height = h;
        c.height_adjoins = false;
        c.bottom_adjoins = false;
        c
    }
    // …one whose first and last baseline sit `asc` below its top: a replaced box that draws its text at its content
    // bottom (`control_baseline` 2), with the rest of its height as bottom padding.
    fn baseline_item(nid: f64, parent: i32, w: f64, h: f64, asc: f64) -> Input {
        let mut c = item(nid, parent, w, h);
        c.replaced = true;
        c.control_baseline = 2;
        c.pb = h - asc;
        c
    }

    #[test]
    fn flex_row_justify_content() {
        // 600px row, three 100px items — every justify-content value's main-axis offsets.
        let cases: [(u8, [f64; 3]); 6] = [
            (0, [0.0, 100.0, 200.0]),   // start
            (1, [150.0, 250.0, 350.0]), // center
            (2, [300.0, 400.0, 500.0]), // end
            (3, [0.0, 250.0, 500.0]),   // space-between
            (4, [50.0, 250.0, 450.0]),  // space-around
            (5, [75.0, 250.0, 425.0]),  // space-evenly
        ];
        for (code, xs) in cases {
            let mut f = flex(0.0, -1, 600.0);
            f.flex_justify = code;
            let inputs = vec![f, item(1.0, 0, 100.0, 30.0), item(2.0, 0, 100.0, 30.0), item(3.0, 0, 100.0, 30.0)];
            let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
            assert_eq!([bx[1].x, bx[2].x, bx[3].x], xs, "justify code {code}");
        }
    }

    #[test]
    fn flex_row_gap_and_margins() {
        let mut f = flex(0.0, -1, 600.0);
        f.flex_main_gap = 20.0;
        let inputs = vec![f, item(1.0, 0, 100.0, 30.0), item(2.0, 0, 100.0, 30.0), item(3.0, 0, 100.0, 30.0)];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[1].x, bx[2].x, bx[3].x], [0.0, 120.0, 240.0]); // 100 + 20 gap

        // A left margin on the middle item pushes it (and the run after) right.
        let mut m = item(2.0, 0, 100.0, 30.0);
        m.ml = 15.0;
        let inputs = vec![flex(0.0, -1, 600.0), item(1.0, 0, 100.0, 30.0), m, item(3.0, 0, 100.0, 30.0)];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[1].x, bx[2].x, bx[3].x], [0.0, 115.0, 215.0]);
    }

    #[test]
    fn flex_row_cross_align() {
        // 90px-tall row, a 30px item — align-items start / center / end.
        for (code, y) in [(0u8, 0.0), (1u8, 30.0), (2u8, 60.0)] {
            let mut f = flex(0.0, -1, 600.0);
            f.height = 90.0;
            f.height_adjoins = false;
            f.bottom_adjoins = false;
            let mut a = item(1.0, 0, 100.0, 30.0);
            a.flex_cross_align = code;
            let inputs = vec![f, a];
            let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
            assert_eq!(bx[1].y, y, "align code {code}");
            assert_eq!(bx[0].h, 90.0);
        }
    }

    #[test]
    fn flex_row_baseline_aligns_items_on_a_shared_baseline() {
        // Two baseline items: a (outer 37, asc 29) and b (outer 18, asc 14). They hang from the deepest
        // ascent (firstAsc=29): a at y=0, b at y=29-14=15. Line cross = 29 + max(37-29, 18-14) = 37.
        let f = flex(0.0, -1, 400.0);
        let mut a = baseline_item(1.0, 0, 39.0, 37.0, 29.0);
        a.flex_cross_align = CROSS_BASELINE;
        let mut b = baseline_item(2.0, 0, 16.0, 18.0, 14.0);
        b.flex_cross_align = CROSS_BASELINE;
        let inputs = vec![f, a, b];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[1].y, bx[2].y], [0.0, 15.0]);
        assert_eq!(bx[0].h, 37.0); // auto height = the baseline group's extent
    }

    #[test]
    fn flex_out_of_flow_child_placed_by_its_insets() {
        // An abspos child (out_of_flow) whose containing block is the container is placed by its insets against
        // the container's padding box (`place_out_of_flow`), while the in-flow item is placed normally.
        let f = flex(0.0, -1, 300.0);
        let a = item(1.0, 0, 50.0, 20.0);
        let mut abs = item(2.0, 0, 40.0, 30.0);
        abs.out_of_flow = 1;
        abs.cb_index = 0;
        abs.inset_left = 20.0;
        abs.inset_top = 10.0;
        let inputs = vec![f, a, abs];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[1].x, bx[1].y], [0.0, 0.0]); // in-flow item at the start
        assert_eq!([bx[2].x, bx[2].y], [20.0, 10.0]); // abspos at origin + (20,10)
    }

    #[test]
    fn flex_out_of_flow_child_excluded_from_sizing_and_justify() {
        // Auto-height row, justify center: the 99px-tall abspos child neither grows the container nor takes
        // main free space — the height is the in-flow item's cross, and center uses only the in-flow width.
        let mut f = flex(0.0, -1, 300.0);
        f.flex_justify = 1;
        let a = item(1.0, 0, 50.0, 20.0);
        let mut abs = item(2.0, 0, 40.0, 99.0);
        abs.out_of_flow = 1;
        abs.cb_index = 0;
        let inputs = vec![f, a, abs];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[0].h, 20.0); // auto height = in-flow cross, not the 99px abspos
        assert_eq!(bx[1].x, 125.0); // center: (300-50)/2, abspos not in the free space
    }

    #[test]
    fn flex_row_baseline_group_extent_counts_the_deepest_ascent() {
        // A baseline item (outer 37, asc 29) beside a text-less box whose synthesised baseline is its bottom edge
        // (outer 60, asc 60). firstAsc=60, firstBelow=max(37-29, 60-60)=8 → line cross 68; text at 60-29=31,
        // box at 60-60=0.
        let f = flex(0.0, -1, 400.0);
        let mut t = baseline_item(1.0, 0, 39.0, 37.0, 29.0);
        t.flex_cross_align = CROSS_BASELINE;
        let mut bx2 = item(2.0, 0, 40.0, 60.0);
        bx2.flex_cross_align = CROSS_BASELINE;
        let inputs = vec![f, t, bx2];
        let b = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([b[1].y, b[2].y], [31.0, 0.0]);
        assert_eq!(b[0].h, 68.0);
    }

    #[test]
    fn flex_row_last_baseline_anchors_the_group_at_the_cross_end() {
        // 80px row, two last-baseline items: a (outer 37, last-asc 29), b (outer 18, last-asc 14). lastExtent
        // = 29 + max(37-29, 18-14) = 37; the group sits at the cross-END (80-37=43): a at 43, b at 43+29-14=58.
        let mut f = flex(0.0, -1, 400.0);
        f.height = 80.0;
        f.height_adjoins = false;
        f.bottom_adjoins = false;
        let mut a = baseline_item(1.0, 0, 39.0, 37.0, 29.0);
        a.flex_cross_align = CROSS_BASELINE_LAST;
        let mut b = baseline_item(2.0, 0, 16.0, 18.0, 14.0);
        b.flex_cross_align = CROSS_BASELINE_LAST;
        let inputs = vec![f, a, b];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[1].y, bx[2].y], [43.0, 58.0]);
    }

    #[test]
    fn flex_row_first_and_last_baseline_groups_coexist() {
        // 80px row: a first-baseline item (asc 29) hangs at the cross-START (y=0); a last-baseline item (asc
        // 14, lastExtent 14+4=18) hangs at the cross-END (80-18=62, +14-14 → 62).
        let mut f = flex(0.0, -1, 400.0);
        f.height = 80.0;
        f.height_adjoins = false;
        f.bottom_adjoins = false;
        let mut a = baseline_item(1.0, 0, 39.0, 37.0, 29.0);
        a.flex_cross_align = CROSS_BASELINE;
        let mut b = baseline_item(2.0, 0, 16.0, 18.0, 14.0);
        b.flex_cross_align = CROSS_BASELINE_LAST;
        let inputs = vec![f, a, b];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[1].y, bx[2].y], [0.0, 62.0]);
    }

    fn flex_col(nid: f64, parent: i32, width: f64) -> Input {
        let mut c = flex(nid, parent, width);
        c.flex_main_is_x = false;
        c
    }

    #[test]
    fn flex_row_auto_left_margin_pushes_item_and_rest_right() {
        // [a, b(margin-left:auto), c] in 600px: the one auto margin absorbs all 300 free space, so a stays
        // left and b/c are pushed right; justify-content yields.
        let f = flex(0.0, -1, 600.0);
        let mut b = item(2.0, 0, 100.0, 30.0);
        b.flex_item_auto = 1; // main-start-side (left) margin is auto
        let inputs = vec![f, item(1.0, 0, 100.0, 30.0), b, item(3.0, 0, 100.0, 30.0)];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[1].x, bx[2].x, bx[3].x], [0.0, 400.0, 500.0]);
    }

    #[test]
    fn flex_row_two_auto_margins_split_the_free_space() {
        // a(margin-right:auto) and b(margin-left:auto) → 2 autos share 400 free (200 each): a at 0,
        // b at 100 + 200 + 200 = ... a:0, gap to b = a.mr-auto(200) + b.ml-auto(200).
        let mut a = item(1.0, 0, 100.0, 30.0);
        a.flex_item_auto = 2; // main-end-side (right) auto
        let mut b = item(2.0, 0, 100.0, 30.0);
        b.flex_item_auto = 1; // main-start-side (left) auto
        let inputs = vec![flex(0.0, -1, 600.0), a, b];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        // free = 600 - 200 = 400, each = 200. a at 0; after a: +100 +200(a.mr) → 300; b.ml auto +200 → 500.
        assert_eq!([bx[1].x, bx[2].x], [0.0, 500.0]);
    }

    #[test]
    fn flex_row_cross_auto_margins_place_on_the_cross_axis() {
        // 90px-tall row, one 30px item. A cross `auto` margin eats the line's leftover and wins over
        // align-items. Bits are cross-start=top(4) / cross-end=bottom(8): both centre (y=30), top-only
        // pushes to the bottom (y=60), bottom-only keeps it flush at the top (y=0).
        for (bits, y) in [(12u8, 30.0), (4u8, 60.0), (8u8, 0.0)] {
            let mut f = flex(0.0, -1, 600.0);
            f.height = 90.0;
            f.height_adjoins = false;
            f.bottom_adjoins = false;
            let mut a = item(1.0, 0, 100.0, 30.0);
            a.flex_item_auto = bits;
            let inputs = vec![f, a];
            let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
            assert_eq!(bx[1].y, y, "cross-auto bits {bits}");
        }
    }

    #[test]
    fn flex_column_cross_auto_margin_centers_on_x() {
        // A column's cross axis is X: margin-left:auto + margin-right:auto (bits 4|8) centres the 50px
        // item in the 200px width → x=75, the same split as align-items:center but via the margins.
        let mut a = item(1.0, 0, 50.0, 30.0);
        a.flex_item_auto = 12;
        let inputs = vec![flex_col(0.0, -1, 200.0), a];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[1].x, 75.0); // (200 - 50) / 2
    }

    #[test]
    fn flex_row_min_height_grows_the_line_the_items_align_in() {
        // Auto-height row of a 30px + a 50px item: the content cross is 50, clamped by min-height:100 to 100 — the
        // line's cross size (§9.4 step 15) — and align-items:center centres each item in it (Chrome: 35 and 25).
        let mut f = flex(0.0, -1, 600.0);
        f.min_h = 100.0;
        let mut a = item(1.0, 0, 80.0, 30.0);
        a.flex_cross_align = 1;
        let mut b = item(2.0, 0, 80.0, 50.0);
        b.flex_cross_align = 1;
        let inputs = vec![f, a, b];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[0].h, 100.0); // box grown by min-height
        assert_eq!(bx[1].y, 35.0);  // 30px item centred in the 100px line
        assert_eq!(bx[2].y, 25.0);  // 50px item too
    }

    #[test]
    fn flex_row_max_height_caps_the_line_its_taller_item_overflows() {
        // max-height:20 caps the container box AND its line at 20 (§9.4 step 15), so a centred 30px item overflows
        // both ways, at y=-5 (Chrome) — the box is 20 tall.
        let mut f = flex(0.0, -1, 600.0);
        f.max_h = 20.0;
        let mut a = item(1.0, 0, 100.0, 30.0);
        a.flex_cross_align = 1; // center
        let inputs = vec![f, a];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[0].h, 20.0);
        assert_eq!(bx[1].y, -5.0);
    }

    #[test]
    fn flex_column_stacks_items_and_auto_height_sums_them() {
        let inputs = vec![flex_col(0.0, -1, 200.0), item(1.0, 0, 50.0, 30.0), item(2.0, 0, 50.0, 30.0), item(3.0, 0, 50.0, 30.0)];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[1].y, bx[2].y, bx[3].y], [0.0, 30.0, 60.0]); // stacked down the main (Y) axis
        assert_eq!([bx[1].x, bx[2].x, bx[3].x], [0.0, 0.0, 0.0]);   // cross-start on X
        assert_eq!(bx[0].h, 90.0); // auto main = Σ item heights
        assert_eq!(bx[0].w, 200.0);
    }

    #[test]
    fn flex_column_justify_center_with_definite_height() {
        let mut f = flex_col(0.0, -1, 200.0);
        f.height = 200.0;
        f.height_adjoins = false;
        f.bottom_adjoins = false;
        f.flex_justify = 1; // center
        let inputs = vec![f, item(1.0, 0, 50.0, 30.0), item(2.0, 0, 50.0, 30.0), item(3.0, 0, 50.0, 30.0)];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        // free = 200 - 90 = 110; center lead = 55 → y 55 / 85 / 115.
        assert_eq!([bx[1].y, bx[2].y, bx[3].y], [55.0, 85.0, 115.0]);
        assert_eq!(bx[0].h, 200.0);
    }

    #[test]
    fn flex_column_cross_align_center_on_x() {
        let mut a = item(1.0, 0, 50.0, 30.0);
        a.flex_cross_align = 1; // center on the cross (X) axis
        let inputs = vec![flex_col(0.0, -1, 200.0), a];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[1].x, 75.0); // (200 - 50) / 2
    }

    #[test]
    fn flex_column_min_height_floors_the_extent_and_justify_distributes() {
        // Auto-height column, two 30px items (content 60). min-height:200 floors the extent to 200 — a main
        // size justify-content distributes (§page-shell min-h-screen) — and grows the box to 200.
        let mut f = flex_col(0.0, -1, 100.0);
        f.min_h = 200.0;
        f.flex_justify = 1; // center
        let inputs = vec![f, item(1.0, 0, 100.0, 30.0), item(2.0, 0, 100.0, 30.0)];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[0].h, 200.0);
        assert_eq!([bx[1].y, bx[2].y], [70.0, 100.0]); // free = 200-60 = 140, center lead 70
    }

    #[test]
    fn flex_column_max_height_caps_the_box_while_content_overflows() {
        // Auto-height column, three non-shrinking 30px items (content 90). max-height:40 caps the BOX at 40,
        // but the items (laid out at their own size) overflow it — extent = capacity, justify free negative.
        let mut f = flex_col(0.0, -1, 100.0);
        f.max_h = 40.0;
        let rigid = |nid| Input { flex_shrink: 0.0, ..item(nid, 0, 100.0, 30.0) };
        let inputs = vec![f, rigid(1.0), rigid(2.0), rigid(3.0)];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[0].h, 40.0); // box capped by max-height
        assert_eq!([bx[1].y, bx[2].y, bx[3].y], [0.0, 30.0, 60.0]); // items overflow (free = 40 - 90 < 0)
    }

    #[test]
    fn flex_column_declared_height_clamped_up_by_min_height() {
        // A DECLARED height is clamped by min/max-height before layout (definite), so items justify in the
        // clamped extent: height:40 clamped up to min-height:90, justify-end puts the 30px item at y=60.
        let mut f = flex_col(0.0, -1, 100.0);
        f.height = 40.0;
        f.height_adjoins = false;
        f.bottom_adjoins = false;
        f.min_h = 90.0;
        f.flex_justify = 2; // end
        let inputs = vec![f, item(1.0, 0, 100.0, 30.0)];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[0].h, 90.0);
        assert_eq!(bx[1].y, 60.0); // extent 90, free 60, end
    }

    #[test]
    fn flex_row_reverse_places_from_the_right() {
        let mut f = flex(0.0, -1, 600.0);
        f.flex_main_reverse = true;
        let inputs = vec![f, item(1.0, 0, 100.0, 30.0), item(2.0, 0, 100.0, 30.0), item(3.0, 0, 100.0, 30.0)];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[1].x, bx[2].x, bx[3].x], [500.0, 400.0, 300.0]); // first item rightmost, packed at the right
        assert_eq!([bx[1].y, bx[2].y, bx[3].y], [0.0, 0.0, 0.0]);       // cross still forward
    }

    #[test]
    fn flex_column_reverse_places_from_the_bottom() {
        let mut f = flex_col(0.0, -1, 200.0);
        f.flex_main_reverse = true;
        f.height = 200.0;
        f.height_adjoins = false;
        f.bottom_adjoins = false;
        let inputs = vec![f, item(1.0, 0, 50.0, 30.0), item(2.0, 0, 50.0, 30.0)];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[1].y, bx[2].y], [170.0, 140.0]); // first item at the bottom (200-30), packed at main-start
        assert_eq!([bx[1].x, bx[2].x], [0.0, 0.0]);
    }

    #[test]
    fn flex_row_reverse_leading_margin_is_the_right_margin() {
        // main-start is the right edge, so the leading margin is margin-right.
        let mut f = flex(0.0, -1, 600.0);
        f.flex_main_reverse = true;
        let mut a = item(1.0, 0, 100.0, 30.0);
        a.mr = 20.0; // leading margin on a reversed row
        let inputs = vec![f, a, item(2.0, 0, 100.0, 30.0)];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        // item a: abstract at = 0 + lead(mr 20) = 20, size 100 → main_phys = 600 - 20 - 100 = 480.
        assert_eq!(bx[1].x, 480.0);
        // item 2: abstract at advances by a's outer (20+100) then its own lead(0) → 120; phys = 600-120-100=380.
        assert_eq!(bx[2].x, 380.0);
    }

    #[test]
    fn flex_row_wrap_breaks_lines_and_auto_height_stacks_them() {
        // width 250, three 100px items → [item0,item1] then [item2]; auto height = two 30px lines.
        let mut f = flex(0.0, -1, 250.0);
        f.flex_wrap = true;
        let inputs = vec![f, item(1.0, 0, 100.0, 30.0), item(2.0, 0, 100.0, 30.0), item(3.0, 0, 100.0, 30.0)];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!((bx[1].x, bx[1].y), (0.0, 0.0));
        assert_eq!((bx[2].x, bx[2].y), (100.0, 0.0)); // second item fits on line 0
        assert_eq!((bx[3].x, bx[3].y), (0.0, 30.0));  // third wraps to line 1
        assert_eq!(bx[0].h, 60.0);                     // two stacked lines
    }

    #[test]
    fn flex_row_wrap_align_content_center_at_definite_height() {
        // two lines (cross 30 each, sum 60) in a 200px-tall container → free 140, center lead 70.
        let mut f = flex(0.0, -1, 250.0);
        f.flex_wrap = true;
        f.height = 200.0;
        f.height_adjoins = false;
        f.bottom_adjoins = false;
        f.flex_align_content = 1; // center
        let inputs = vec![f, item(1.0, 0, 100.0, 30.0), item(2.0, 0, 100.0, 30.0), item(3.0, 0, 100.0, 30.0)];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[1].y, 70.0); // line 0 at the centred stack start
        assert_eq!(bx[3].y, 100.0); // line 1 = 70 + 30
        assert_eq!(bx[0].h, 200.0);
    }

    #[test]
    fn flex_row_wrap_cross_gap_between_lines() {
        let mut f = flex(0.0, -1, 250.0);
        f.flex_wrap = true;
        f.flex_cross_gap = 10.0;
        let inputs = vec![f, item(1.0, 0, 100.0, 30.0), item(2.0, 0, 100.0, 30.0), item(3.0, 0, 100.0, 30.0)];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[3].y, 40.0); // 30 (line 0) + 10 (cross gap)
        assert_eq!(bx[0].h, 70.0); // 30 + 10 + 30
    }

    #[test]
    fn flex_row_auto_height_wraps_the_tallest_item() {
        let inputs = vec![flex(0.0, -1, 600.0), item(1.0, 0, 100.0, 30.0), item(2.0, 0, 100.0, 50.0)];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[0].h, 50.0); // auto height = tallest item outer
    }

    fn tbl(nid: f64, parent: i32, sx: f64, sy: f64) -> Input {
        let mut c = blk(nid, parent);
        c.display = DISPLAY_TABLE;
        c.sp_x = sx;
        c.sp_y = sy;
        c.self_sizes = true; // an in-flow block-level table: its auto width shrink-to-fits its columns
        c.grid_start = -1;   // no column side-channel: the cells' reach is the column count
        c
    }
    fn rowgroup(nid: f64, parent: i32) -> Input {
        let mut c = blk(nid, parent);
        c.display = DISPLAY_TABLE_ROW_GROUP;
        c
    }
    fn rowel(nid: f64, parent: i32) -> Input {
        let mut c = blk(nid, parent);
        c.display = DISPLAY_TABLE_ROW;
        c
    }
    // A cell that DECLARES its width (so its column sizes to `w` — `intrinsic_widths` pins min == max there)
    // and its height (a FLOOR for a cell, so with no content it is what the row comes to).
    fn cell(nid: f64, parent: i32, w: f64, h: f64, col: usize, colspan: usize, rowspan: usize) -> Input {
        let mut c = item(nid, parent, w, h);
        c.decl_w = w;
        c.decl_border_box = true;
        c.height_is_floor = true;
        c.cell_col = col;
        c.cell_colspan = colspan;
        c.cell_rowspan = rowspan;
        c
    }

    #[test]
    fn table_2x2_grouped_positions_cells_by_prefix_sums() {
        // The probed 2x2 table: border-spacing 4, columns 62/82, rows 32/42. Cells placed by prefix sums;
        // rows/row-group/table boxes all derived; table self-sizes (ignores the 800 passed width).
        let inputs = vec![
            tbl(0.0, -1, 4.0, 4.0),            // 0 table
            rowgroup(1.0, 0),                  // 1 tbody
            rowel(2.0, 1),                     // 2 tr0
            cell(3.0, 2, 62.0, 32.0, 0, 1, 1), // 3 td(0,0)
            cell(4.0, 2, 82.0, 32.0, 1, 1, 1), // 4 td(0,1)
            rowel(5.0, 1),                     // 5 tr1
            cell(6.0, 5, 62.0, 42.0, 0, 1, 1), // 6 td(1,0)
            cell(7.0, 5, 82.0, 42.0, 1, 1, 1), // 7 td(1,1)
        ];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[0].x, bx[0].y, bx[0].w, bx[0].h], [0.0, 0.0, 156.0, 86.0]); // table
        assert_eq!([bx[1].x, bx[1].y, bx[1].w, bx[1].h], [4.0, 4.0, 148.0, 78.0]); // tbody
        assert_eq!([bx[2].x, bx[2].y, bx[2].w, bx[2].h], [4.0, 4.0, 148.0, 32.0]); // tr0
        assert_eq!([bx[3].x, bx[3].y], [4.0, 4.0]); // td(0,0)
        assert_eq!([bx[4].x, bx[4].y], [70.0, 4.0]); // td(0,1) = 4 + 62 + 4
        assert_eq!([bx[5].x, bx[5].y, bx[5].h], [4.0, 40.0, 42.0]); // tr1 = 4 + 32 + 4
        assert_eq!([bx[6].x, bx[6].y], [4.0, 40.0]); // td(1,0)
        assert_eq!([bx[7].x, bx[7].y], [70.0, 40.0]); // td(1,1)
    }

    #[test]
    fn table_bare_rows_parent_is_the_table() {
        // A display:table with bare rows (no row group): each row's parent is the table itself.
        let inputs = vec![
            tbl(0.0, -1, 3.0, 3.0),            // 0 table
            rowel(1.0, 0),                     // 1 tr (parent = table)
            cell(2.0, 1, 40.0, 20.0, 0, 1, 1), // 2 td
            cell(3.0, 1, 60.0, 20.0, 1, 1, 1), // 3 td
        ];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[0].w, bx[0].h], [109.0, 26.0]); // 40+60 + 3*3 ; 20 + 2*3
        assert_eq!([bx[1].x, bx[1].y], [3.0, 3.0]); // row at (sx, sy)
        assert_eq!([bx[2].x, bx[2].y], [3.0, 3.0]); // td0
        assert_eq!([bx[3].x, bx[3].y], [46.0, 3.0]); // td1 = 3 + 40 + 3
    }

    #[test]
    fn table_ragged_grid_lays_out_present_cells() {
        // A ragged grid (row 1 missing its col-1 cell) is fine once cells carry their own column: the present
        // cells sit at their columns, and the absent slot simply has no box.
        let inputs = vec![
            tbl(0.0, -1, 4.0, 4.0),
            rowel(1.0, 0),
            cell(2.0, 1, 40.0, 20.0, 0, 1, 1),
            cell(3.0, 1, 50.0, 20.0, 1, 1, 1),
            rowel(4.0, 0),
            cell(5.0, 4, 40.0, 20.0, 0, 1, 1), // row 1 has only col 0
        ];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[0].w, 102.0); // 4+40+4+50+4 (2 columns)
        assert_eq!([bx[2].x, bx[3].x], [4.0, 48.0]); // row 0 cols
        assert_eq!([bx[5].x, bx[5].y], [4.0, 28.0]); // row 1 col 0
    }

    #[test]
    fn table_colspan_cell_spans_columns() {
        // t2: a colspan=2 cell (cols 0-1) over a 3-column table; its width = colW[0] + sx + colW[1]. Columns
        // (32/42/52) come from the full second row; the spanning cell sits at col_x[0].
        let inputs = vec![
            tbl(0.0, -1, 4.0, 4.0),            // 0 table
            rowgroup(1.0, 0),                  // 1
            rowel(2.0, 1),                     // 2 tr0
            cell(3.0, 2, 78.0, 22.0, 0, 2, 1), // 3 colspan=2 (cols 0-1), 32+4+42
            cell(4.0, 2, 52.0, 22.0, 2, 1, 1), // 4 col 2
            rowel(5.0, 1),                     // 5 tr1
            cell(6.0, 5, 32.0, 20.0, 0, 1, 1), // 6 col 0
            cell(7.0, 5, 42.0, 20.0, 1, 1, 1), // 7 col 1
            cell(8.0, 5, 52.0, 20.0, 2, 1, 1), // 8 col 2
        ];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[0].w, bx[0].h], [142.0, 54.0]); // 4+32+4+42+4+52+4 ; 4+22+4+20+4
        assert_eq!([bx[3].x, bx[3].y, bx[3].w], [4.0, 4.0, 78.0]); // the colspan cell at col 0
        assert_eq!([bx[4].x, bx[4].y], [86.0, 4.0]); // col 2
        assert_eq!([bx[6].x, bx[7].x, bx[8].x], [4.0, 40.0, 86.0]); // tr1 columns
    }

    #[test]
    fn table_rowspan_cell_spans_rows() {
        // t2: a rowspan=2 cell (col 0) in a 2-column, 2-row table; its height = rowH[0] + sy + rowH[1]. Row 1
        // has only the col-1 cell (col 0 occupied by the span), so that cell's `cell_col` is 1, not 0.
        let inputs = vec![
            tbl(0.0, -1, 4.0, 4.0),            // 0 table
            rowgroup(1.0, 0),                  // 1
            rowel(2.0, 1),                     // 2 tr0
            cell(3.0, 2, 32.0, 63.0, 0, 1, 2), // 3 rowspan=2 (col 0), 22+4+37
            cell(4.0, 2, 52.0, 22.0, 1, 1, 1), // 4 col 1, row 0
            rowel(5.0, 1),                     // 5 tr1
            cell(6.0, 5, 52.0, 37.0, 1, 1, 1), // 6 col 1, row 1
        ];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[0].w, bx[0].h], [96.0, 71.0]); // 4+32+4+52+4 ; 4+22+4+37+4
        assert_eq!([bx[3].x, bx[3].y, bx[3].h], [4.0, 4.0, 63.0]); // the rowspan cell
        assert_eq!([bx[4].x, bx[4].y], [40.0, 4.0]); // col 1 row 0
        assert_eq!([bx[6].x, bx[6].y], [40.0, 30.0]); // col 1 row 1 (`cell_col` = 1)
    }

    #[test]
    fn table_collapse_frame_is_the_tables_own_outer_half_border() {
        // border-collapse: spacing 0, and the walk resolves the whole collapsed-border model up front
        // (`collapse_borders`) — each cell's record already carries its halved borders (col widths 46/56, rows
        // 26/36) and the TABLE's own border is the outer half of its rim cells' borders (2 on every side). So the
        // layout needs no frame of its own: the table self-sizes from Σtracks + its edges, placing the grid inside
        // that border, exactly as for a separate table.
        let mut t = tbl(0.0, -1, 0.0, 0.0);
        t.bt = 2.0;
        t.br = 2.0;
        t.bb = 2.0;
        t.bl = 2.0;
        let inputs = vec![
            t,                          // 0 table (collapse); its border IS the outer half-frame
            rowgroup(1.0, 0),           // 1
            rowel(2.0, 1),              // 2
            cell(3.0, 2, 46.0, 26.0, 0, 1, 1), // 3
            cell(4.0, 2, 56.0, 26.0, 1, 1, 1), // 4
            rowel(5.0, 1),              // 5
            cell(6.0, 5, 46.0, 36.0, 0, 1, 1), // 6
            cell(7.0, 5, 56.0, 36.0, 1, 1, 1), // 7
        ];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[0].w, bx[0].h], [106.0, 66.0]); // Σtracks (102 / 62) + the table's own edges (2 each side)
        assert_eq!([bx[3].x, bx[3].y], [2.0, 2.0]); // content origin = the table border (no padding, no spacing)
        assert_eq!(bx[4].x, 48.0); // 2 + 46 (cells meet, no spacing)
        assert_eq!(bx[6].y, 28.0); // 2 + 26
    }

    #[test]
    fn table_spanning_cells_top_up_the_columns_they_cover() {
        // col 1 is covered only by spans (row0 cols 0-1, row1 cols 1-2): no colspan==1 cell sizes it, so it takes what
        // the spans are short of (`table_columns`; Chrome and Firefox). The 50 over col0 = 30 leaves it 20, and the 40
        // over it and col2 = 20 is there already. (Content as wide, declaring nothing, is 90 wide: col0 and col2 grow.)
        let inputs = vec![
            tbl(0.0, -1, 0.0, 0.0),
            rowgroup(1.0, 0),
            rowel(2.0, 1),
            cell(3.0, 2, 50.0, 20.0, 0, 2, 1), // cols 0-1
            cell(4.0, 2, 20.0, 20.0, 2, 1, 1), // col 2
            rowel(5.0, 1),
            cell(6.0, 5, 30.0, 20.0, 0, 1, 1), // col 0
            cell(7.0, 5, 40.0, 20.0, 1, 2, 1), // cols 1-2
        ];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[0].w, bx[0].h], [70.0, 40.0]); // 30 + 20 + 20 ; two 20px rows
        assert_eq!([bx[3].x, bx[3].w], [0.0, 50.0]);  // row0: the 0-1 span
        assert_eq!([bx[4].x, bx[4].w], [50.0, 20.0]); // row0: col 2
        assert_eq!([bx[6].x, bx[6].w], [0.0, 30.0]);  // row1: col 0
        assert_eq!([bx[7].x, bx[7].w], [30.0, 40.0]); // row1: the 1-2 span
    }

    // t4 — the caption (a block box, the table's only non-row/-group child). The `<table>` box is the WRAPPER:
    // a top caption offsets the whole grid down by its own height; a bottom one sits below the grid; a caption
    // needing more than the grid floors the wrapper's width. The caption here is a plain block child of the table
    // declaring a border-box size (`caption()`) — measure_table finds it structurally, not by a display code.
    fn caption(nid: f64, parent: i32, w: f64, h: f64) -> Input {
        let mut c = item(nid, parent, w, h);
        c.decl_w = w; // what its min-content contribution — the wrapper's floor — reads
        c.decl_border_box = true;
        c
    }
    #[test]
    fn table_caption_top_offsets_the_grid_down() {
        let inputs = vec![
            tbl(0.0, -1, 4.0, 4.0),            // 0 table (wrapper); the caption's side top (0 = default)
            caption(1.0, 0, 100.0, 16.0),      // 1 caption (block, 100x16)
            rowel(2.0, 0),                     // 2 tr
            cell(3.0, 2, 60.0, 20.0, 0, 1, 1), // 3 td col 0
            cell(4.0, 2, 80.0, 20.0, 1, 1, 1), // 4 td col 1
        ];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        // wrapper: width = grid (60+80 + 3*4 = 152) ; height = grid (20 + 2*4 = 28) + caption 16 = 44
        assert_eq!([bx[0].w, bx[0].h], [152.0, 44.0]);
        assert_eq!([bx[1].x, bx[1].y, bx[1].w, bx[1].h], [0.0, 0.0, 100.0, 16.0]); // caption at the top
        assert_eq!([bx[3].x, bx[3].y], [4.0, 20.0]); // td col 0: grid offset DOWN by caption (16) + sy (4)
        assert_eq!([bx[4].x, bx[4].y], [68.0, 20.0]); // td col 1 = 4 + 60 + 4
    }

    #[test]
    fn table_caption_bottom_sits_below_the_grid() {
        let mut cap = caption(1.0, 0, 100.0, 16.0);
        cap.caption_side = 1; // bottom
        let inputs = vec![
            tbl(0.0, -1, 4.0, 4.0),            // 0 table (wrapper)
            cap,                               // 1 caption
            rowel(2.0, 0),                     // 2 tr
            cell(3.0, 2, 60.0, 20.0, 0, 1, 1), // 3
            cell(4.0, 2, 80.0, 20.0, 1, 1, 1), // 4
        ];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[0].w, bx[0].h], [152.0, 44.0]); // same wrapper size
        assert_eq!([bx[3].x, bx[3].y], [4.0, 4.0]); // grid NOT offset — cells at the top
        assert_eq!([bx[4].x, bx[4].y], [68.0, 4.0]);
        assert_eq!([bx[1].x, bx[1].y], [0.0, 28.0]); // caption below the grid (grid_h = 28)
    }

    #[test]
    fn table_caption_wider_than_grid_widens_the_wrapper() {
        let t = tbl(0.0, -1, 4.0, 4.0);
        let inputs = vec![
            t,                                 // 0 table
            caption(1.0, 0, 300.0, 16.0),      // 1 caption, wider than the 152 grid
            rowel(2.0, 0),                     // 2 tr
            cell(3.0, 2, 60.0, 20.0, 0, 1, 1), // 3
            cell(4.0, 2, 80.0, 20.0, 1, 1, 1), // 4
        ];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[0].w, 300.0); // wrapper widened to the caption
        assert_eq!(bx[0].h, 44.0);
        // …and the columns share out that width: the surplus over their 60/80 maximums goes to them in
        // proportion (288 assignable − 140 = 148 → 60 + 63.43 and 80 + 84.57), so the grid fills the wrapper.
        assert_eq!([bx[3].x, bx[4].x], [4.0, 131.42857142857142]);
    }

    // A caption on a table with its OWN border sits at the WRAPPER's border box — outside the border, not inset
    // into the content box: x=0 / y=0 at the top-left, the full border-box width, and the grid is offset DOWN past
    // the caption and then IN by the border. (§17.4 wrapper box.)
    #[test]
    fn table_caption_spans_the_border_box_outside_the_border() {
        let mut t = tbl(0.0, -1, 0.0, 0.0);
        t.bl = 10.0;
        t.br = 10.0;
        t.bt = 10.0;
        t.bb = 10.0;
        let inputs = vec![
            t,                                 // 0 table (border 10, no spacing)
            caption(1.0, 0, 60.0, 16.0),       // 1 caption, the width of the border box (40 cell + 2*10)
            rowel(2.0, 0),                     // 2 tr
            cell(3.0, 2, 40.0, 20.0, 0, 1, 1), // 3 td
        ];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        // wrapper: width = grid border box (40 + 2*10) unioned with the caption (60) = 60 ; height = grid 20 +
        // caption 16 + edges 20 = 56
        assert_eq!([bx[0].w, bx[0].h], [60.0, 56.0]);
        assert_eq!([bx[1].x, bx[1].y, bx[1].w, bx[1].h], [0.0, 0.0, 60.0, 16.0]); // caption OUTSIDE the border
        assert_eq!([bx[3].x, bx[3].y], [10.0, 26.0]); // grid: border-left in, down past caption(16) + border(10)
    }

    // A bottom caption on a bordered table sits just BELOW the table's bottom border, not inside it.
    #[test]
    fn table_caption_bottom_clears_the_border() {
        let mut t = tbl(0.0, -1, 0.0, 0.0);
        t.bl = 10.0;
        t.br = 10.0;
        t.bt = 10.0;
        t.bb = 10.0;
        let mut cap = caption(1.0, 0, 60.0, 16.0);
        cap.caption_side = 1; // bottom
        let inputs = vec![
            t,
            cap,                               // 1 caption
            rowel(2.0, 0),
            cell(3.0, 2, 40.0, 20.0, 0, 1, 1), // 3 td
        ];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!([bx[3].x, bx[3].y], [10.0, 10.0]); // grid at the top, inside the border (no top caption)
        assert_eq!([bx[1].x, bx[1].y], [0.0, 40.0]); // caption below the bottom border: bt(10)+grid_h(20)+bb(10)
    }

    // A wide caption on a bordered table floors the wrapper to the caption's border box — it does NOT add the
    // table border on TOP of it: caption 300 → wrapper 300, not 320, and the content box the columns share out is
    // 280 (300 - the two borders).
    #[test]
    fn table_caption_wider_than_a_bordered_grid_does_not_re_add_the_border() {
        let mut t = tbl(0.0, -1, 0.0, 0.0);
        t.bl = 10.0;
        t.br = 10.0;
        t.bt = 10.0;
        t.bb = 10.0;
        let inputs = vec![
            t,
            caption(1.0, 0, 300.0, 16.0),       // 1 caption, spans the border box it grows to 300
            rowel(2.0, 0),
            cell(3.0, 2, 280.0, 20.0, 0, 1, 1), // 3 td filling the floored content box (300 - 2*10)
        ];
        let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
        assert_eq!(bx[0].w, 300.0); // NOT 320 — the caption border box IS the wrapper, the border is not re-added
        assert_eq!([bx[1].x, bx[1].w], [0.0, 300.0]);
        assert_eq!([bx[3].x, bx[3].w], [10.0, 280.0]);
    }

    // An AUTO-width caption fills the wrapper, and a PERCENTAGE one is a fraction of it — floor nothing (a `%` is
    // indefinite while the table's width is being decided), so one over 100% overflows the table without growing
    // it, and in rtl hangs off its left edge.
    #[test]
    fn table_caption_auto_fills_and_a_percentage_overflows_the_wrapper() {
        for (pct, rtl, want) in [(f64::NAN, 0, [0.0, 152.0]), (1.5, 0, [0.0, 228.0]), (1.5, 1, [-76.0, 228.0])] {
            let mut t = tbl(0.0, -1, 4.0, 4.0);
            t.rtl = rtl;
            let mut cap = blk(1.0, 0);
            cap.pct_sizes[0] = pct;
            let inputs = vec![
                t,
                cap,
                rowel(2.0, 0),
                cell(3.0, 2, 60.0, 20.0, 0, 1, 1),
                cell(4.0, 2, 80.0, 20.0, 1, 1, 1),
            ];
            let bx = boxes(layout_block(&inputs, &[], &[], &[], &[], &[], 0.0, 0.0, 800.0, 600.0, 0, false));
            assert_eq!(bx[0].w, 152.0); // the grid's own border box
            assert_eq!([bx[1].x, bx[1].w], want);
        }
    }

    // `intrinsic_widths` reads the DECLARED sizing (decl_*), never the used size in width/min_w/max_w/
    // border_box: a flex item with a 100-wide used box and an auto declared width measures from its content (a
    // 40-wide declared child), and a declared border-box width pins the box less nothing.
    #[test]
    fn intrinsic_widths_reads_declared_not_pushed_sizing() {
        let mut root = blk(0.0, -1);
        root.display = DISPLAY_FLEX;
        let mut flex_item = blk(1.0, 0);
        flex_item.width = 100.0; // a used width, ignored
        flex_item.border_box = true;
        flex_item.min_w = f64::NAN;
        let mut child = blk(2.0, 1);
        child.decl_w = 40.0;
        child.pl = 5.0;
        child.pr = 5.0;
        // The basis-less edges are their own input, like `decl_w` — and they must be set beside any `pl` / `pr`,
        // or `pct_edges_x()` reads the whole padding as a percentage.
        child.decl_edges_x = 10.0;
        let mut pinned = blk(3.0, 0);
        pinned.decl_w = 70.0;
        pinned.decl_border_box = true;
        pinned.pl = 10.0;
        pinned.decl_edges_x = 10.0;
        pinned.width = 200.0; // a used width, ignored
        let inputs = [root, flex_item, child, pinned];
        let children = vec![vec![1, 3], vec![2], vec![], vec![]];
        assert_eq!(intrinsic_widths(1, &inputs.map(Cell::new), &[], &[], &[], &children), Some((50.0, 50.0)));
        assert_eq!(intrinsic_widths(3, &inputs.map(Cell::new), &[], &[], &[], &children), Some((70.0, 70.0)));
        // the row sums its items: 50 + 70, plus the main gap between them
        root.flex_main_gap = 8.0;
        let inputs = [root, flex_item, child, pinned];
        assert_eq!(intrinsic_widths(0, &inputs.map(Cell::new), &[], &[], &[], &children), Some((128.0, 128.0)));
    }

    // A row item's flex-basis caps its contribution where it may not grow and floors it where it may not shrink; the item's
    // own min/max-width then clamp; a wrapping row's min is its widest item, whatever its flex-basis.
    #[test]
    fn flex_intrinsic_basis_grow_and_wrap() {
        let mut root = blk(0.0, -1);
        root.display = DISPLAY_FLEX;
        let mut a = blk(1.0, 0);
        a.decl_w = 60.0;
        a.flex_basis = 30.0; // capped at the basis (no grow)
        let mut b = blk(2.0, 0);
        b.decl_w = 20.0;
        b.flex_basis = 50.0;
        b.flex_grow = 1.0; // no cap, and no floor while it may shrink
        let mut c = blk(3.0, 0);
        c.decl_w = 90.0;
        c.decl_max_w = 40.0; // capped
        let inputs = [root, a, b, c];
        let children = vec![vec![1, 2, 3], vec![], vec![], vec![]];
        assert_eq!(intrinsic_widths(0, &inputs.map(Cell::new), &[], &[], &[], &children), Some((30.0 + 20.0 + 40.0, 30.0 + 20.0 + 40.0)));
        let inputs = [root, a, Input { flex_shrink: 0.0, ..b }, c];
        assert_eq!(intrinsic_widths(0, &inputs.map(Cell::new), &[], &[], &[], &children), Some((30.0 + 50.0 + 40.0, 30.0 + 50.0 + 40.0)));
        root.flex_wrap = true;
        let inputs = [root, a, b, c];
        assert_eq!(intrinsic_widths(0, &inputs.map(Cell::new), &[], &[], &[], &children), Some((60.0, 90.0)));
        root.flex_wrap = false;
        root.flex_main_is_x = false; // a column: the widest item
        let inputs = [root, a, b, c];
        assert_eq!(intrinsic_widths(0, &inputs.map(Cell::new), &[], &[], &[], &children), Some((60.0, 60.0)));
    }

    // A program is `[length, op, a, b, …]` in postfix (the walk's `program`, packed into its `MathTable`), and
    // `math_at` evaluates it: n-ary folds as binary ones, `clamp()` as CSS's `max(lo, min(v, hi))`, a NaN carried
    // through a fold as `Math.min` carries it, and NaN for a table the walk never writes rather than a panic.
    #[test]
    fn evaluates_a_comparison_program_as_the_walk_does() {
        let line = |px: f64, frac: f64| [MATH_LINE, px, frac];
        let fold = |op: f64| [op, 0.0, 0.0];
        let program = |parts: &[[f64; 3]]| {
            let mut t = vec![parts.len() as f64];
            parts.iter().for_each(|p| t.extend_from_slice(p));
            t
        };
        // `min(10%, calc(5% + 20px), 90px)`: 10% below 400, the other line above, capped at 90
        let min3 = program(&[line(0.0, 0.1), line(20.0, 0.05), fold(MATH_MIN), line(90.0, 0.0), fold(MATH_MIN)]);
        assert_eq!(math_at(&min3, 0, 200.0), 20.0);
        assert_eq!(math_at(&min3, 0, 600.0), 50.0);
        assert_eq!(math_at(&min3, 0, 4000.0), 90.0);
        // `clamp(100px, 10%, 50px)`: the bounds cross, and the MINIMUM wins
        let crossing = program(&[line(100.0, 0.0), line(0.0, 0.1), line(50.0, 0.0), fold(MATH_MIN), fold(MATH_MAX)]);
        assert_eq!(math_at(&crossing, 0, 300.0), 100.0);
        // `max(0px, min(10%, calc(100px - 20%)))`, nested, behind another program in the same table
        let mut table = crossing.clone();
        let at = table.len();
        table.extend(program(&[line(0.0, 0.0), line(0.0, 0.1), line(100.0, -0.2), fold(MATH_MIN), fold(MATH_MAX)]));
        assert_eq!(math_at(&table, at, 400.0), 20.0);
        assert_eq!(math_at(&table, at, 0.0), 0.0);
        // …a padding's border added back (`MATH_SUM`)
        let summed = program(&[line(0.0, 0.1), line(2.0, 0.0), [3.0, 0.0, 0.0]]);
        assert_eq!(math_at(&summed, 0, 100.0), 12.0);
        // …a `right` inset's share of a relative chain, negated
        let negated = program(&[line(0.0, 0.1), line(20.0, 0.0), fold(MATH_MAX), [MATH_NEG, 0.0, 0.0]]);
        assert_eq!(math_at(&negated, 0, 100.0), -20.0);
        assert!(math_at(&program(&[[MATH_NEG, 0.0, 0.0]]), 0, 100.0).is_nan());
        // …`calc(100% - 2 * min(10%, 30px))`: a sum, a subtracted term, a comparison a number scales
        let summed_min = program(&[line(0.0, 1.0), line(0.0, 0.1), line(30.0, 0.0), fold(MATH_MIN), [MATH_SCALE, 2.0, 0.0], [MATH_NEG, 0.0, 0.0], [3.0, 0.0, 0.0]]);
        assert_eq!(math_at(&summed_min, 0, 200.0), 160.0);
        assert_eq!(math_at(&summed_min, 0, 1000.0), 940.0);
        // …NaN through a fold, where `f64::min` would have answered the other side
        assert!(math_at(&min3, 0, f64::NAN).is_nan());
        // …and a table the walk did not write
        assert!(math_at(&min3, 99, 100.0).is_nan());
        assert!(math_at(&[5.0, MATH_LINE, 1.0, 0.0], 0, 100.0).is_nan());
        assert!(math_at(&program(&[line(1.0, 0.0), fold(MATH_MIN)]), 0, 100.0).is_nan());
        assert_eq!(bounded(7.0, NO_MATH, 100.0), 7.0);
    }
}

// A 2D context's text (HTML §4.12.5.1.4, "the text preparation algorithm"): `measureText()` and `fillText()` /
// `strokeText()` under the context's drawing state (canvas_state.rs) — its font, kerning and capitals, its alignment,
// baseline and direction, its letter and word spacing — the line shaped and drawn by text.rs `line`, through the
// rasterizer (canvas.rs `draw`). The bindings answer what only they can: the face the font's family resolves to
// (font-metrics.js, which knows the document's `@font-face`s), the canvas element's inherited direction and the root's
// font size, each a style read.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::canvas_state::{handle, CanvasStateHandle, ALIGNS, FILL, KERNINGS, STROKE};
use crate::font::{Caps, Synthesis};
use crate::canvas_path::Pen;
use crate::canvas::Op;
use crate::text::{line, Baseline, Placement, Set};

// How far off the canvas a text larger than that is drawn, at most, for a filter to bring onto it, in px: its pixels are as many
// as its ink there.
const MOST_PAST: f64 = 2048.0;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "canvasMeasureText", canvas_measure_text);
    crate::dom::register(scope, ns, "canvasDrawText", canvas_draw_text);
}

// What a line of text is drawn with: how it is set, in user space — in a face that sets its capitals (`register_caps`), -1
// for none — the fraction of its advance `textAlign` puts left of the anchor, its baseline, and the pen its glyphs' outlines
// are stroked with, None for a line filled.
pub(crate) struct Setting {
    set: Set,
    align: f64,
    baseline: Baseline,
    stroke: Option<Pen>,
}

impl Setting {
    // A line set as a page's text is painted (paint.rs): in `face` at `size` px, kerned, in its direction, from its left
    // edge on its alphabetic baseline, unspaced — its spacing is in the pen steps the flow placed it by.
    pub(crate) fn painted(face: i32, size: f64, rtl: bool, stroke: Option<f64>) -> Setting {
        let set = Set { handle: face, size, kerning: true, rtl, letter: 0.0, word: 0.0 };
        Setting { set, align: 0.0, baseline: Baseline::Alphabetic, stroke: stroke.map(Pen::lettering) }
    }
    // The state's — the canvas element's direction where `direction: inherit` takes it, the root's font size where a
    // letter or word spacing is in `rem`, and its viewport and containers where one is of theirs (canvas_state.rs
    // `inherited_rtl`, `root_font_size`, `area_units`), each a style read asked only then — drawn with `face` in the style in `slot`, setting the capitals of its `fontVariantCaps`, else of its font's `small-caps`, and
    // drawing the bold and the slant its face lacks.
    fn of(scope: &mut v8::PinScope<'_, '_>, h: &CanvasStateHandle, slot: usize, face: i32, canvas: v8::Local<'_, v8::Value>) -> Setting {
        let (inherits, rem, area) = {
            let s = h.state();
            let spaced_in = |units: &[&str]| [&s.letter_spacing, &s.word_spacing].iter().any(|v| units.iter().any(|unit| v.contains(unit)));
            (crate::canvas_state::DIRECTIONS[s.direction as usize] == "inherit", spaced_in(&["rem"]), spaced_in(&["v", "cq"]))
        };
        let inherited_rtl = inherits && crate::canvas_state::inherited_rtl(scope, h, canvas);
        let root_size = if rem { crate::canvas_state::root_font_size(scope, canvas) } else { 16.0 };
        let area = area.then(|| crate::canvas_state::area_units(scope, canvas)).flatten();
        let s = h.state();
        let rtl = match s.direction {
            0 => false,
            1 => true,
            _ => inherited_rtl,
        };
        // (…`start` and `end` the line's own edges: its right one, right-to-left, for `start`)
        let align = match (ALIGNS[s.align as usize], rtl) {
            ("center", _) => 0.5,
            ("right", _) | ("start", true) | ("end", false) => 1.0,
            _ => 0.0,
        };
        let spacing = |v: &str| if v == "0px" { 0.0 } else { crate::cssom_decl::canvas_spacing(v, s.font.px, root_size, area.as_ref()).map_or(0.0, |(_, px)| px) };
        let caps = match s.variant_caps {
            0 if s.font.small_caps => Caps::SmallCaps,
            k => Caps::ALL.get(usize::from(k)).copied().unwrap_or_default(),
        };
        // (…as a page's text draws them, by its style's own angle — a canvas `font` has no `font-synthesis`)
        let synthesis = Synthesis { bold: s.font.weight >= 600.0, skew: s.font.slant.degrees().to_radians().tan() };
        // (…its variable fonts at its size: a canvas `font` has no other of their axes, nor a `font-optical-sizing`)
        let face = crate::font::register_setting(crate::font::register_varied(face, Some(s.font.px as f32), &[], None), caps, synthesis);
        let kerning = KERNINGS[s.kerning as usize] != "none";
        Setting {
            set: Set { handle: face, size: s.font.px, kerning, rtl, letter: spacing(&s.letter_spacing), word: spacing(&s.word_spacing) },
            align,
            baseline: Baseline::from_index(i32::from(s.baseline)),
            stroke: (slot == STROKE).then(|| Pen::of(&s)),
        }
    }
}

// The canvas text preparation's white space: each tab, line feed, form feed and carriage return a space — a canvas line
// is one line.
fn prepared(text: &str) -> String {
    text.replace(['\t', '\n', '\u{c}', '\r'], " ")
}

// A line's metrics, in user-space px, from its start: `[advance, inkLeft, inkRight, inkAscent,
// inkDescent, ascent, descent, emAscent, emDescent, hangingBaseline, ideographicBaseline]` — a face native reads none of
// measured as an unknown font is (a 6px advance a character, 8 and 2 high); the baselines off the face's `BASE` table,
// else its vertical metrics, as Chrome derives them. Kept for the next measure of the same line: they depend on the face
// (its capitals with it), size, kerning, direction, spacing and text alone.
type Metrics = [f64; 11];
type MetricsKey = (i32, [u64; 3], bool, bool, String);
thread_local! {
    static MEASURED: RefCell<HashMap<MetricsKey, Metrics>> = RefCell::new(HashMap::new());
}
fn metrics(text: &str, s: &Set) -> Metrics {
    let key = (s.handle, [s.size, s.letter, s.word].map(f64::to_bits), s.kerning, s.rtl, text.to_owned());
    if let Some(m) = MEASURED.with(|c| c.borrow().get(&key).copied()) {
        return m;
    }
    let measured = std::panic::catch_unwind(|| line(text, s, None)).ok().flatten();
    let m = match measured {
        Some(l) => {
            let (hanging, ideographic) = l.baselines.unwrap_or((l.ascent * 0.8, -l.descent));
            [l.advance, l.ink[0], l.ink[1], l.ink[2], l.ink[3], l.ascent, l.descent, l.em.0, l.em.1, hanging, ideographic]
        }
        None => {
            let width = text.encode_utf16().count() as f64 * (6.0 + s.letter);
            [width, 0.0, width, 8.0, 2.0, 8.0, 2.0, s.size * 0.8, s.size * 0.2, 8.0 * 0.8, -2.0]
        }
    };
    MEASURED.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 4000 {
            c.clear();
        }
        c.insert(key, m);
    });
    m
}

// The setting of an op's arguments from `at`, for a text painted with the style in `slot`: `face`, then `canvas` (the
// context's canvas, whose style it reads).
fn setting_args(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, h: &CanvasStateHandle, slot: usize, at: i32) -> Setting {
    let face = args.get(at).int32_value(scope).unwrap_or(-1);
    Setting::of(scope, h, slot, face, args.get(at + 1))
}

// __dom.canvasMeasureText(state, text, face, canvas) -> a TextMetrics' members, a Float64Array in
// the IDL's order — `width`, the actual bounding box's left, right, ascent and descent, the font bounding box's ascent
// and descent, the em height's, the hanging, alphabetic and ideographic baselines: the line's metrics, its bounding box
// measured from the anchor `textAlign` puts it at.
fn canvas_measure_text(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = handle(scope, args.get(0)) else { return };
    let text = prepared(&args.get(1).to_rust_string_lossy(scope));
    let s = setting_args(scope, &args, h, FILL, 2);
    let [width, ink_left, ink_right, ink_ascent, ink_descent, ascent, descent, em_ascent, em_descent, hanging, ideographic] = metrics(&text, &s.set);
    let shift = width * s.align;
    let members = [
        width,
        -ink_left + shift,
        ink_right - shift,
        ink_ascent,
        ink_descent,
        ascent,
        descent,
        em_ascent,
        em_descent,
        hanging,
        0.0,
        ideographic,
    ];
    rv.set(crate::dom::f64_array(scope, &members).into());
}

// __dom.canvasDrawText(state, text, x, y, maxWidth, slot, face, canvas): `draw_text`, `slot` the style it paints with, the
// fill style's or the stroke style's (canvas_state.rs `FILL`, `STROKE`).
fn canvas_draw_text(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = handle(scope, args.get(0)) else { return };
    let text = args.get(1).to_rust_string_lossy(scope);
    let [x, y] = [2, 3].map(|i| args.get(i).number_value(scope).unwrap_or(f64::NAN));
    let max_width = (!args.get(4).is_undefined()).then(|| args.get(4).number_value(scope).unwrap_or(f64::NAN));
    let slot = args.get(5).uint32_value(scope).unwrap_or(0) as usize;
    draw_text(scope, h, slot, &text, [x, y], max_width, |scope| setting_args(scope, &args, h, slot, 6));
}
// `fillText()` / `strokeText()` on the context's bitmap with the style in `slot` — a page's, and the
// painter's text (paint.rs) — the line placed at (x, y) through the CTM by `textAlign` and `textBaseline`, condensed to
// `max_width` (one given that is not above 0 drawing nothing, None none): set as `setting` says, asked only of a text that
// draws. Nothing on a bitmap of no area.
pub(crate) fn draw_text(
    scope: &mut v8::PinScope<'_, '_>,
    h: &CanvasStateHandle,
    slot: usize,
    text: &str,
    [x, y]: [f64; 2],
    max_width: Option<f64>,
    setting: impl FnOnce(&mut v8::PinScope<'_, '_>) -> Setting,
) {
    if h.size().contains(&0) {
        return;
    }
    let text = prepared(text);
    if text.is_empty() || !x.is_finite() || !y.is_finite() || max_width.is_some_and(|m| !(m > 0.0)) {
        return;
    }
    let s = setting(scope);
    draw_line(scope, h, slot, &s, &text, [x, y], max_width);
}

// A line drawn: its anchor (x, y) through the CTM — at the CTM's scale, the larger of its two axes', so it stays sharp in
// device pixels, and turned, slanted, stretched or mirrored as the CTM has it — within the window the canvas, its shadow's
// offset and its filter's reach make; each glyph over the one before where that shows through it, as Chrome and Firefox draw them. A line with no
// ink on the canvas composites all the same: a transparent source clears what a whole-canvas operator (copy, source-in, …)
// clears outside a shape.
fn draw_line(scope: &mut v8::PinScope<'_, '_>, h: &CanvasStateHandle, slot: usize, s: &Setting, text: &str, [x, y]: [f64; 2], max_width: Option<f64>) {
    let plain = h.object(scope, slot).is_none();
    let (m, shadow, past, foreground, translucent) = {
        let st = h.state();
        // (…black in a gradient or a pattern)
        let color = if slot == FILL { &st.fill } else { &st.stroke };
        // (…through its style alone where the line is composited as one: canvas.rs `draw_text`)
        let op = st.op();
        let translucent = !plain || color.a < 1.0 || (st.shadow.a > 0.0 || !op.whole_canvas()) && (st.alpha < 1.0 || !matches!(op, Op::SourceOver));
        let shadow = (st.shadow.a > 0.0).then_some((st.shadow_x, st.shadow_y, st.shadow_blur));
        (st.m, shadow, st.filter.as_ref().map_or(0.0, |filter| filter.reach().0), if plain { color.rgb } else { [0; 3] }, translucent)
    };
    let scale = m[0].hypot(m[1]).max(m[2].hypot(m[3]));
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let past = if s.set.size * scale > MOST_PAST { past.min(MOST_PAST) } else { past };
    let (ox, oy, blur) = shadow.unwrap_or((0.0, 0.0, 0.0));
    let [w, hgt] = h.size().map(|v| v as f64);
    let place = Placement {
        anchor: (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]),
        turn: turn(&m, scale),
        align: s.align,
        baseline: s.baseline,
        max_width: max_width.map_or(0.0, |mw| mw * scale),
        window: [(-ox).min(0.0) - past, (-oy).min(0.0) - past, w.max(w - ox) + past, hgt.max(hgt - oy) + past],
        shadow_blur: blur,
        foreground,
        stroke: s.stroke.as_ref().map(|pen| pen.scaled(scale, 0.0)),
        translucent,
    };
    let set = Set { size: s.set.size * scale, letter: s.set.letter * scale, word: s.set.word * scale, ..s.set };
    let Some(l) = std::panic::catch_unwind(|| line(text, &set, Some(&place))).ok().flatten() else { return };
    if l.masks.is_empty() {
        return crate::canvas::draw_style(scope, h, slot, &crate::canvas::Shape::Mask { mask: &[0], w: 1, h: 1, x: 0, y: 0 });
    }
    crate::canvas::draw_text(scope, h, slot, &l.masks);
}

// The CTM `m` over its `scale`, less its translation, where it does more to a line than set its size — None for one that
// does not, a whole turn's rounding aside.
fn turn(m: &[f64; 6], scale: f64) -> Option<[f64; 4]> {
    let linear = [m[0], m[1], m[2], m[3]].map(|v| v / scale);
    let upright = linear.iter().zip([1.0, 0.0, 0.0, 1.0]).all(|(v, one)| (v - one).abs() < 1e-6);
    (!upright).then_some(linear)
}
